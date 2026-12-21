//! Shell work for the file manager: sidebar places, file operations through
//! IFileOperation (Windows' own progress, conflict and undo), the clipboard
//! in Explorer's format, the shell context menu and drag-out.

use std::cell::RefCell;
use std::collections::HashMap;
use std::os::windows::fs::MetadataExt;
use std::sync::Mutex;
use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use macrust_ui::files::art::PlaceIcon;
use macrust_ui::files::strings::FileStrings;
use macrust_ui::files::model;
use macrust_ui::files::undo::{self, Refusal, Stamp, Step, Undo, duplicate_name};
use macrust_ui::files::{Place, Section};
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, GlobalFree, HANDLE, HGLOBAL, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_DIRECTORY, GetDriveTypeW, GetLongPathNameW};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, DVASPECT_CONTENT, FORMATETC, IDataObject,
    TYMED_HGLOBAL,
};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{GHND, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::System::Ole::{CF_HDROP, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_MOVE, ReleaseStgMedium};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL, VK_SHIFT};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    BHID_DataObject, BHID_SFObject, BHID_SFUIObject, CFSTR_PREFERREDDROPEFFECT, CMF_CANRENAME, CMF_EXTENDEDVERBS, CMF_NORMAL,
    CMIC_MASK_CONTROL_DOWN, CMIC_MASK_PTINVOKE, CMIC_MASK_SHIFT_DOWN, CMINVOKECOMMANDINFO, CMINVOKECOMMANDINFOEX, DROPFILES,
    DragQueryFileW, FILEOPERATION_FLAGS, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_RENAMEONCOLLISION, FOF_WANTNUKEWARNING,
    FOFX_ADDUNDORECORD, FOFX_RECYCLEONDELETE, FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Music,
    FOLDERID_Pictures, FOLDERID_Profile, FOLDERID_Videos, FileOperation, GCS_VERBW, HDROP, IContextMenu, IContextMenu2,
    IContextMenu3, IFileOperation, IShellFolder, IShellItem, IShellItemArray, ILFree, KF_FLAG_DEFAULT,
    SHCreateItemFromParsingName, SHCreateShellItemArrayFromIDLists, SHDoDragDrop, SHGetIDListFromObject, SHGetKnownFolderItem,
    SIGDN, SIGDN_FILESYSPATH, SIGDN_NORMALDISPLAY, ShellExecuteW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreatePopupMenu, DestroyMenu, HMENU, MF_CHECKED, MF_POPUP, MF_SEPARATOR, MF_STRING, AppendMenuW, PostMessageW,
    SW_SHOWNORMAL, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenuEx, MB_ICONWARNING, MB_OK, MB_SETFOREGROUND, MessageBoxW,
    SetForegroundWindow,
};
use windows::core::{HSTRING, Interface, PCSTR, PCWSTR, PSTR, w};

use super::super::util::{from_wide, hwnd_from_isize, hwnd_to_isize, wide};
use super::{APP_NAME, trace};
use crate::files_logic;

fn display(item: &IShellItem, sigdn: SIGDN) -> Option<String> {
    unsafe {
        let p = item.GetDisplayName(sigdn).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s.filter(|s| !s.is_empty())
    }
}

/// The error for a path the shell could not resolve (HRESULT 0x80070002).
fn not_found() -> windows::core::Error {
    windows::core::Error::from_hresult(windows::core::HRESULT::from_win32(ERROR_FILE_NOT_FOUND.0))
}

pub fn item(path: &str) -> Option<IShellItem> {
    unsafe { SHCreateItemFromParsingName(&HSTRING::from(path), None).ok() }
}

/// Why a file operation could not be done.
enum Problem {
    Shell(windows::core::Error),
    /// The path resolves to some other file (a trailing dot or space).
    Ambiguous,
    Message(&'static str),
}

impl From<windows::core::Error> for Problem {
    fn from(e: windows::core::Error) -> Self {
        Self::Shell(e)
    }
}

/// The item at exactly `path`; Ok(None) when there is none.
fn resolve(path: &str) -> Result<Option<IShellItem>, Problem> {
    let Some(it) = item(path) else { return Ok(None) };
    match display(&it, SIGDN_FILESYSPATH) {
        Some(real) if !files_logic::same_item(path, &real) => Err(Problem::Ambiguous),
        None if files_logic::ambiguous(path) => Err(Problem::Ambiguous),
        _ => Ok(Some(it)),
    }
}

fn require(path: &str) -> Result<IShellItem, Problem> {
    resolve(path)?.ok_or_else(|| not_found().into())
}

/// One shell item array for several paths, and how many of them are gone.
fn item_array(paths: &[String]) -> Result<(IShellItemArray, usize), Problem> {
    let mut pidls: Vec<*mut ITEMIDLIST> = Vec::new();
    let mut missing = 0;
    let mut bad = None;
    for p in paths {
        match resolve(p) {
            Ok(Some(it)) => match unsafe { SHGetIDListFromObject(&it) } {
                Ok(pidl) => pidls.push(pidl),
                Err(_) => missing += 1,
            },
            Ok(None) => missing += 1,
            Err(e) => {
                bad = Some(e);
                break;
            }
        }
    }
    let arr = match bad {
        Some(e) => Err(e),
        None if pidls.is_empty() => Err(not_found().into()),
        None => {
            let consts: Vec<*const ITEMIDLIST> = pidls.iter().map(|p| *p as *const _).collect();
            unsafe { SHCreateShellItemArrayFromIDLists(&consts) }.map(|a| (a, missing)).map_err(Problem::from)
        }
    };
    for p in pidls {
        unsafe { ILFree(Some(p)) };
    }
    arr
}

// ---------------------------------------------------------------------------
// Places

pub fn favourites(s: &'static FileStrings) -> Section {
    let ids = [
        (&FOLDERID_Desktop, PlaceIcon::Desktop),
        (&FOLDERID_Downloads, PlaceIcon::Downloads),
        (&FOLDERID_Documents, PlaceIcon::Documents),
        (&FOLDERID_Pictures, PlaceIcon::Pictures),
        (&FOLDERID_Music, PlaceIcon::Music),
        (&FOLDERID_Videos, PlaceIcon::Videos),
        (&FOLDERID_Profile, PlaceIcon::Home),
    ];
    let mut places = Vec::new();
    for (id, icon) in ids {
        let Ok(item) = (unsafe { SHGetKnownFolderItem::<IShellItem>(id, KF_FLAG_DEFAULT, None) }) else { continue };
        let (Some(name), Some(path)) = (display(&item, SIGDN_NORMALDISPLAY), display(&item, SIGDN_FILESYSPATH)) else { continue };
        places.push(Place { name, path, icon, eject: false });
    }
    Section { title: s.favourites, places }
}

/// Drives and the Recycle Bin. Display names of network drives can take
/// seconds, so this runs on a worker thread.
pub fn locations(s: &'static FileStrings) -> (Section, Vec<(String, String)>) {
    const DRIVE_REMOVABLE: u32 = 2;
    const DRIVE_FIXED: u32 = 3;
    const DRIVE_REMOTE: u32 = 4;
    const DRIVE_CDROM: u32 = 5;
    let mask = unsafe { windows::Win32::Storage::FileSystem::GetLogicalDrives() };
    let mut places = Vec::new();
    let mut roots = Vec::new();
    for i in 0..26u32 {
        if mask & (1 << i) == 0 {
            continue;
        }
        let root = format!("{}:\\", (b'A' + i as u8) as char);
        let kind = unsafe { GetDriveTypeW(&HSTRING::from(root.as_str())) };
        let icon = match kind {
            DRIVE_FIXED => PlaceIcon::Drive,
            DRIVE_REMOVABLE | DRIVE_CDROM => PlaceIcon::Removable,
            DRIVE_REMOTE => PlaceIcon::Network,
            _ => continue,
        };
        let name = item(&root).and_then(|it| display(&it, SIGDN_NORMALDISPLAY)).unwrap_or_else(|| root.trim_end_matches('\\').to_string());
        roots.push((root.clone(), name.clone()));
        places.push(Place { name, path: root, icon, eject: matches!(kind, DRIVE_REMOVABLE | DRIVE_CDROM) });
    }
    places.push(Place { name: s.trash.into(), path: "shell:RecycleBinFolder".into(), icon: PlaceIcon::Trash, eject: false });
    (Section { title: s.locations, places }, roots)
}

// ---------------------------------------------------------------------------
// Opening

/// Opens a file with its program, or a shell location, without blocking the
/// UI thread (handlers can pump messages or stall on network paths).
pub fn shell_open(target: String) {
    let _ = std::thread::Builder::new().name("files-open".into()).spawn(move || {
        let t = wide(&target);
        let r = unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            ShellExecuteW(None, w!("open"), PCWSTR(t.as_ptr()), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL)
        };
        if r.0 as isize <= 32 {
            trace(format!("open failed: code {}", r.0 as isize));
        }
    });
}

// ---------------------------------------------------------------------------
// File operations

/// A finished operation, handed back to the UI thread.
pub struct Done {
    /// The window that started it.
    pub owner: isize,
    /// Everything asked for happened.
    pub ok: bool,
    pub undo: Vec<Step>,
}

static DONE: Mutex<Vec<Done>> = Mutex::new(Vec::new());
static HOST: (AtomicIsize, AtomicU32) = (AtomicIsize::new(0), AtomicU32::new(0));

thread_local! {
    /// Operations in flight per window (UI thread only).
    static RUNNING: RefCell<HashMap<isize, usize>> = RefCell::new(HashMap::new());
}

/// Where finished operations report to; the host window outlives all others.
pub fn set_host(hwnd: HWND, msg: u32) {
    HOST.0.store(hwnd_to_isize(hwnd), Ordering::Relaxed);
    HOST.1.store(msg, Ordering::Relaxed);
}

pub fn running() -> usize {
    RUNNING.with(|r| r.borrow().values().sum())
}

pub fn running_for(hwnd: HWND) -> usize {
    RUNNING.with(|r| r.borrow().get(&hwnd_to_isize(hwnd)).copied().unwrap_or(0))
}

pub fn take_done() -> Vec<Done> {
    let done = std::mem::take(&mut *DONE.lock().unwrap_or_else(|e| e.into_inner()));
    RUNNING.with(|r| {
        let mut r = r.borrow_mut();
        for d in &done {
            if let Some(n) = r.get_mut(&d.owner) {
                *n -= 1;
                if *n == 0 {
                    r.remove(&d.owner);
                }
            }
        }
    });
    done
}

fn post_done(done: Done) {
    DONE.lock().unwrap_or_else(|e| e.into_inner()).push(done);
    unsafe {
        let _ = PostMessageW(Some(hwnd_from_isize(HOST.0.load(Ordering::Relaxed))), HOST.1.load(Ordering::Relaxed), WPARAM(0), LPARAM(0));
    }
}

/// Reports even when the operation thread panics, so the count cannot stick.
struct Finish(Option<Done>);

impl Drop for Finish {
    fn drop(&mut self) {
        if let Some(d) = self.0.take() {
            post_done(d);
        }
    }
}

/// A message about an operation; its own thread so no caller waits for it.
pub fn notify(hwnd: HWND, text: String) {
    let owner = hwnd_to_isize(hwnd);
    let _ = std::thread::Builder::new().name("files-note".into()).spawn(move || message(owner, &text));
}

fn message(owner: isize, text: &str) {
    unsafe {
        MessageBoxW(Some(hwnd_from_isize(owner)), &HSTRING::from(text), &HSTRING::from(APP_NAME), MB_OK | MB_ICONWARNING | MB_SETFOREGROUND);
    }
}

#[derive(Default)]
struct Report {
    undo: Vec<Step>,
    missing: usize,
    aborted: bool,
}

/// Runs `body` on its own STA thread, owned by `hwnd` so Windows' progress
/// and conflict dialogs sit on our window. Counted until it reports back.
fn spawn_op(
    hwnd: HWND,
    s: &'static FileStrings,
    label: &'static str,
    count: usize,
    body: impl FnOnce(isize) -> Result<Report, Problem> + Send + 'static,
) {
    let owner = hwnd_to_isize(hwnd);
    RUNNING.with(|r| *r.borrow_mut().entry(owner).or_default() += 1);
    let spawned = std::thread::Builder::new().name("files-op".into()).spawn(move || {
        let t = Instant::now();
        let mut finish = Finish(Some(Done { owner, ok: false, undo: Vec::new() }));
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        let text = match body(owner) {
            Ok(r) => {
                trace(format!("op {label}: {count} items, {} in {} ms", if r.aborted { "aborted" } else { "done" }, t.elapsed().as_millis()));
                if let Some(d) = finish.0.as_mut() {
                    d.ok = !r.aborted && r.missing == 0;
                    d.undo = r.undo;
                }
                (r.missing > 0).then(|| format!("{} {}", s.items_missing, r.missing))
            }
            Err(Problem::Ambiguous) => {
                trace(format!("op {label}: refused, ambiguous name"));
                Some(s.ambiguous_name.to_string())
            }
            Err(Problem::Message(m)) => {
                trace(format!("op {label}: refused"));
                Some(m.to_string())
            }
            Err(Problem::Shell(e)) => {
                trace(format!("op {label}: {count} items failed 0x{:08x} after {} ms", e.code().0, t.elapsed().as_millis()));
                (!files_logic::is_cancel(e.code().0)).then(|| format!("{} (0x{:08X})", s.op_failed, e.code().0))
            }
        };
        if let Some(text) = text {
            message(owner, &text);
        }
    });
    if spawned.is_err() {
        post_done(Done { owner, ok: false, undo: Vec::new() });
    }
}

fn operation(owner: isize, flags: FILEOPERATION_FLAGS) -> Result<IFileOperation, Problem> {
    unsafe {
        let op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
        op.SetOwnerWindow(hwnd_from_isize(owner))?;
        op.SetOperationFlags(flags)?;
        Ok(op)
    }
}

/// Runs the queued work; true when the user skipped or cancelled part of it.
fn run(op: &IFileOperation) -> Result<bool, Problem> {
    unsafe {
        op.PerformOperations()?;
        Ok(op.GetAnyOperationsAborted()?.as_bool())
    }
}

fn keep_undo() -> FILEOPERATION_FLAGS {
    FOF_ALLOWUNDO | FOFX_ADDUNDORECORD
}

fn recycle_flags() -> FILEOPERATION_FLAGS {
    FOF_ALLOWUNDO | FOFX_RECYCLEONDELETE | FOF_NOCONFIRMATION | FOF_WANTNUKEWARNING | FOFX_ADDUNDORECORD
}

/// What is at `path` now.
fn stamp(path: &str) -> Option<Stamp> {
    let m = std::fs::symlink_metadata(path).ok()?;
    Some(if m.is_dir() {
        Stamp { dir: true, len: std::fs::read_dir(path).map(|d| d.count() as u64).unwrap_or(u64::MAX), modified: 0 }
    } else {
        Stamp { dir: false, len: m.len(), modified: m.last_write_time() }
    })
}

pub fn delete(hwnd: HWND, s: &'static FileStrings, paths: Vec<String>, permanent: bool) {
    // Moving to the Recycle Bin asks nothing, as on a Mac; deleting for good
    // keeps Windows' confirmation.
    let flags = if permanent { FOF_WANTNUKEWARNING } else { recycle_flags() };
    let n = paths.len();
    spawn_op(hwnd, s, if permanent { "delete" } else { "recycle" }, n, move |owner| {
        let op = operation(owner, flags)?;
        let (arr, missing) = item_array(&paths)?;
        unsafe { op.DeleteItems(&arr)? };
        Ok(Report { missing, aborted: run(&op)?, ..Report::default() })
    });
}

pub fn rename(hwnd: HWND, s: &'static FileStrings, path: String, to: String) {
    spawn_op(hwnd, s, "rename", 1, move |owner| {
        let it = require(&path)?;
        let dest = model::parent(&path).map(|d| model::join(&d, &to));
        let same = dest.as_deref().is_some_and(|d| model::same_path(d, &path));
        let taken = !same && dest.as_deref().is_some_and(|d| stamp(d).is_some());
        let op = operation(owner, keep_undo())?;
        unsafe { op.RenameItem(&it, &HSTRING::from(to.as_str()), None)? };
        let aborted = run(&op)?;
        let done = !taken && if same { !aborted } else { stamp(&path).is_none() };
        let undo = dest.filter(|_| done).and_then(|d| stamp(&d).map(|stamp| Step::Moved { from: path, to: d, stamp })).into_iter().collect();
        Ok(Report { undo, aborted, missing: 0 })
    });
}

pub fn new_folder(hwnd: HWND, s: &'static FileStrings, path: String) {
    let Some((dir, name)) = model::parent(&path).map(|d| (d, model::leaf(&path).to_string())) else { return };
    spawn_op(hwnd, s, "new-folder", 1, move |owner| {
        let folder = require(&dir)?;
        let taken = stamp(&path).is_some();
        let op = operation(owner, keep_undo())?;
        unsafe { op.NewItem(&folder, FILE_ATTRIBUTE_DIRECTORY.0, &HSTRING::from(name.as_str()), PCWSTR::null(), None)? };
        let aborted = run(&op)?;
        let undo = stamp(&path).filter(|s| !taken && s.dir).map(|stamp| Step::Created { path, stamp }).into_iter().collect();
        Ok(Report { undo, aborted, missing: 0 })
    });
}

/// Moves `sources` into `into` and returns the steps that provably happened.
fn move_into(owner: isize, sources: &[String], into: &str) -> Result<Report, Problem> {
    let dest = require(into)?;
    let (arr, missing) = item_array(sources)?;
    let plan: Vec<(&String, String)> = sources
        .iter()
        .map(|p| (p, model::join(into, model::leaf(p))))
        // A name already taken may be replaced or renamed: not ours to undo.
        .filter(|(from, to)| stamp(from).is_some() && stamp(to).is_none())
        .collect();
    let op = operation(owner, keep_undo())?;
    unsafe { op.MoveItems(&arr, &dest)? };
    let aborted = run(&op)?;
    let undo = plan
        .into_iter()
        .filter(|(from, _)| stamp(from).is_none())
        .filter_map(|(from, to)| stamp(&to).map(|stamp| Step::Moved { from: from.clone(), to, stamp }))
        .collect();
    Ok(Report { undo, aborted, missing })
}

/// Copies or moves. `cut` is the clipboard's sequence number when this pastes
/// cut files: the clipboard is emptied once they have all gone.
pub fn transfer(hwnd: HWND, s: &'static FileStrings, sources: Vec<String>, into: String, mv: bool, cut: Option<u32>) {
    if sources.is_empty() {
        return;
    }
    let in_place = sources.iter().all(|p| model::parent(p).is_some_and(|d| model::same_path(&d, &into)));
    if mv && in_place {
        return;
    }
    let n = sources.len();
    spawn_op(hwnd, s, if mv { "move" } else { "copy" }, n, move |owner| {
        if mv {
            let report = move_into(owner, &sources, &into)?;
            if let Some(seq) = cut
                && sources.iter().all(|p| std::fs::symlink_metadata(p).is_err())
            {
                empty_clipboard_if(seq);
            }
            return Ok(report);
        }
        // Pasting into the folder they came from gets "name - Copy", as in Explorer.
        let flags = if in_place { keep_undo() | FOF_RENAMEONCOLLISION } else { keep_undo() };
        let op = operation(owner, flags)?;
        let (arr, missing) = item_array(&sources)?;
        let dest = require(&into)?;
        unsafe { op.CopyItems(&arr, &dest)? };
        Ok(Report { missing, aborted: run(&op)?, ..Report::default() })
    });
}

pub fn duplicate(hwnd: HWND, s: &'static FileStrings, sources: Vec<String>) {
    let n = sources.len();
    spawn_op(hwnd, s, "duplicate", n, move |owner| {
        let op = operation(owner, keep_undo())?;
        let mut made: Vec<String> = Vec::new();
        let mut missing = 0;
        for path in &sources {
            let (Some(it), Some(dir)) = (resolve(path)?, model::parent(path)) else {
                missing += 1;
                continue;
            };
            let folder = require(&dir)?;
            let is_dir = std::fs::symlink_metadata(path).is_ok_and(|m| m.is_dir());
            let name = duplicate_name(model::leaf(path), is_dir, s.copy_word, |n| {
                let p = model::join(&dir, n);
                stamp(&p).is_some() || made.iter().any(|m| model::same_path(m, &p))
            });
            unsafe { op.CopyItem(&it, &folder, &HSTRING::from(name.as_str()), None)? };
            made.push(model::join(&dir, &name));
        }
        if made.is_empty() {
            return Err(not_found().into());
        }
        let aborted = run(&op)?;
        let undo = made.into_iter().filter_map(|path| stamp(&path).map(|stamp| Step::Created { path, stamp })).collect();
        Ok(Report { undo, aborted, missing })
    });
}

pub fn new_folder_with(hwnd: HWND, s: &'static FileStrings, dir: String, name: String, sources: Vec<String>) {
    let n = sources.len();
    spawn_op(hwnd, s, "new-folder-with", n, move |owner| {
        require(&dir)?;
        // Check the sources before creating anything.
        item_array(&sources)?;
        let folder = model::join(&dir, &name);
        // Fails when the name is taken, so nothing existing is ever reused.
        std::fs::create_dir(&folder).map_err(|_| Problem::Message(s.op_failed))?;
        let report = move_into(owner, &sources, &folder);
        // Ours and still empty when nothing went in.
        if report.as_ref().map_or(true, |r| r.undo.is_empty()) {
            let _ = std::fs::remove_dir(&folder);
        }
        let mut report = report?;
        if let Some(stamp) = stamp(&folder) {
            report.undo.insert(0, Step::Created { path: folder, stamp });
        }
        Ok(report)
    });
}

/// Whether deleting on this path's drive really goes to the Recycle Bin.
fn has_recycle_bin(path: &str) -> bool {
    const DRIVE_FIXED: u32 = 3;
    path.get(..3).is_some_and(|root| root.ends_with(":\\") && unsafe { GetDriveTypeW(&HSTRING::from(root)) } == DRIVE_FIXED)
}

pub fn undo(hwnd: HWND, s: &'static FileStrings, steps: Vec<Step>) {
    let n = steps.len();
    spawn_op(hwnd, s, "undo", n, move |owner| {
        let plan = undo::plan(&steps, stamp).map_err(|r| {
            Problem::Message(match r {
                Refusal::Missing(_) => s.undo_missing,
                Refusal::Changed(_) => s.undo_changed,
                Refusal::Occupied(_) => s.undo_occupied,
            })
        })?;
        if plan.iter().any(|u| matches!(u, Undo::Recycle(p) if !has_recycle_bin(p))) {
            return Err(Problem::Message(s.undo_no_trash));
        }
        let mut aborted = false;
        let mut moved = false;
        let op = operation(owner, keep_undo())?;
        for u in &plan {
            if let Undo::Move { from, to } = u {
                let it = require(from)?;
                let dir = model::parent(to).ok_or_else(not_found)?;
                unsafe { op.MoveItem(&it, &require(&dir)?, &HSTRING::from(model::leaf(to)), None)? };
                moved = true;
            }
        }
        if moved {
            aborted = run(&op)?;
        }
        if aborted {
            return Ok(Report { aborted, ..Report::default() });
        }
        let op = operation(owner, recycle_flags())?;
        let mut recycle = false;
        for u in &plan {
            if let Undo::Recycle(path) = u {
                // The folder made for moved items must be empty again.
                if moved && stamp(path).is_some_and(|s| s.dir && s.len > 0) {
                    return Err(Problem::Message(s.undo_changed));
                }
                unsafe { op.DeleteItem(&require(path)?, None)? };
                recycle = true;
            }
        }
        if recycle {
            aborted = run(&op)?;
        }
        Ok(Report { aborted, ..Report::default() })
    });
}

/// Invokes "eject" once our folder watchers have closed their handles, then
/// checks that the volume is really gone.
pub fn eject(hwnd: HWND, s: &'static FileStrings, root: String, watchers: Vec<JoinHandle<()>>) {
    spawn_op(hwnd, s, "eject", 1, move |owner| {
        for w in watchers {
            let _ = w.join();
        }
        invoke_verb(hwnd_from_isize(owner), &root, "eject")?;
        for _ in 0..20 {
            std::thread::sleep(Duration::from_millis(250));
            if std::fs::read_dir(&root).is_err() {
                return Ok(Report::default());
            }
        }
        Err(Problem::Message(s.eject_failed))
    });
}

// ---------------------------------------------------------------------------
// Clipboard (CF_HDROP + "Preferred DropEffect", which Explorer reads)

fn global_copy(bytes: &[u8]) -> Option<HGLOBAL> {
    unsafe {
        let h = GlobalAlloc(GHND, bytes.len()).ok()?;
        let p = GlobalLock(h) as *mut u8;
        if p.is_null() {
            let _ = GlobalFree(Some(h));
            return None;
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
        let _ = GlobalUnlock(h);
        Some(h)
    }
}

pub fn set_clipboard_files(hwnd: HWND, paths: &[String], cut: bool) -> bool {
    let mut data = vec![0u8; size_of::<DROPFILES>()];
    let header = DROPFILES { pFiles: size_of::<DROPFILES>() as u32, fWide: true.into(), ..Default::default() };
    unsafe { std::ptr::write_unaligned(data.as_mut_ptr() as *mut DROPFILES, header) };
    for p in paths {
        for u in p.encode_utf16().chain(std::iter::once(0)) {
            data.extend_from_slice(&u.to_le_bytes());
        }
    }
    data.extend_from_slice(&[0, 0]);
    let effect = if cut { DROPEFFECT_MOVE.0 } else { DROPEFFECT_COPY.0 | DROPEFFECT_LINK.0 };
    unsafe {
        if OpenClipboard(Some(hwnd)).is_err() {
            trace("clipboard: busy");
            return false;
        }
        let _ = EmptyClipboard();
        let mut ok = false;
        if let Some(h) = global_copy(&data) {
            ok = SetClipboardData(CF_HDROP.0 as u32, Some(HANDLE(h.0))).is_ok();
            if !ok {
                let _ = GlobalFree(Some(h));
            }
        }
        let fmt = RegisterClipboardFormatW(CFSTR_PREFERREDDROPEFFECT);
        if let Some(h) = global_copy(&effect.to_le_bytes())
            && SetClipboardData(fmt, Some(HANDLE(h.0))).is_err()
        {
            let _ = GlobalFree(Some(h));
        }
        let _ = CloseClipboard();
        trace(format!("clipboard: {} {} items {}", if cut { "cut" } else { "copy" }, paths.len(), if ok { "ok" } else { "failed" }));
        ok
    }
}

fn empty_clipboard_if(seq: u32) {
    unsafe {
        if OpenClipboard(None).is_err() {
            return;
        }
        // Checked with the clipboard held, so nobody can change it in between.
        if GetClipboardSequenceNumber() == seq {
            let _ = EmptyClipboard();
        }
        let _ = CloseClipboard();
    }
}

/// Files on the clipboard, whether they were cut, and the sequence number.
pub fn clipboard_files(hwnd: HWND) -> Option<(Vec<String>, bool, u32)> {
    unsafe {
        OpenClipboard(Some(hwnd)).ok()?;
        let files = (|| {
            let h = GetClipboardData(CF_HDROP.0 as u32).ok()?;
            let drop = HDROP(h.0);
            let n = DragQueryFileW(drop, u32::MAX, None);
            let mut out = Vec::new();
            for i in 0..n {
                let len = DragQueryFileW(drop, i, None) as usize;
                let mut buf = vec![0u16; len + 1];
                DragQueryFileW(drop, i, Some(&mut buf));
                out.push(from_wide(&buf));
            }
            Some(out)
        })();
        let fmt = RegisterClipboardFormatW(CFSTR_PREFERREDDROPEFFECT);
        let cut = GetClipboardData(fmt).ok().is_some_and(|h| {
            let g = HGLOBAL(h.0);
            let p = GlobalLock(g) as *const u32;
            let v = if p.is_null() { 0 } else { std::ptr::read_unaligned(p) };
            let _ = GlobalUnlock(g);
            v & DROPEFFECT_MOVE.0 != 0 && v & DROPEFFECT_COPY.0 == 0
        });
        let seq = GetClipboardSequenceNumber();
        let _ = CloseClipboard();
        files.filter(|f| !f.is_empty()).map(|f| (f, cut, seq))
    }
}

// ---------------------------------------------------------------------------
// Context menu

thread_local! {
    /// The shell menu being shown: owner-drawn submenus ("Send to", "Open
    /// with") need its window messages.
    static ACTIVE: RefCell<Option<(Option<IContextMenu2>, Option<IContextMenu3>)>> = const { RefCell::new(None) };
}

/// Hands menu messages to the shell's menu while it is open.
pub fn menu_message(msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
    use windows::Win32::UI::WindowsAndMessaging::{WM_DRAWITEM, WM_INITMENUPOPUP, WM_MEASUREITEM, WM_MENUCHAR};
    if !matches!(msg, WM_INITMENUPOPUP | WM_DRAWITEM | WM_MEASUREITEM | WM_MENUCHAR) {
        return None;
    }
    ACTIVE.with(|a| {
        let a = a.borrow();
        let (cm2, cm3) = a.as_ref()?;
        unsafe {
            if let Some(cm3) = cm3 {
                let mut r = LRESULT(0);
                if cm3.HandleMenuMsg2(msg, wp, lp, Some(&mut r)).is_ok() {
                    return Some(r);
                }
            } else if let Some(cm2) = cm2
                && cm2.HandleMenuMsg(msg, wp, lp).is_ok()
            {
                return Some(LRESULT(0));
            }
        }
        None
    })
}

/// One of our own items in the folder background menu.
pub enum Extra {
    Item { id: u32, label: String, checked: bool },
    Sub { label: String, items: Vec<Extra> },
    Separator,
}

pub enum Pick {
    Nothing,
    Rename,
    /// Ours to run: the folder watchers must let go of the volume first.
    Eject,
    Ours(u32),
    /// The shell ran the command.
    Shell,
}

const FIRST_SHELL: u32 = 0x1000;
/// Not in the windows crate: the Unicode fields of CMINVOKECOMMANDINFOEX are valid.
const CMIC_MASK_UNICODE: u32 = 0x4000;

fn append(menu: HMENU, items: &[Extra]) {
    unsafe {
        for e in items {
            match e {
                Extra::Item { id, label, checked } => {
                    let flags = if *checked { MF_STRING | MF_CHECKED } else { MF_STRING };
                    let _ = AppendMenuW(menu, flags, *id as usize, &HSTRING::from(label.as_str()));
                }
                Extra::Sub { label, items } => {
                    if let Ok(sub) = CreatePopupMenu() {
                        append(sub, items);
                        let _ = AppendMenuW(menu, MF_POPUP, sub.0 as usize, &HSTRING::from(label.as_str()));
                    }
                }
                Extra::Separator => {
                    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
                }
            }
        }
    }
}

fn shell_menu(hwnd: HWND, folder: &str, paths: &[String]) -> Result<IContextMenu, Problem> {
    unsafe {
        if paths.is_empty() {
            let it = require(folder)?;
            let sf: IShellFolder = it.BindToHandler(None, &BHID_SFObject)?;
            Ok(sf.CreateViewObject(hwnd)?)
        } else {
            let (arr, _) = item_array(paths)?;
            Ok(arr.BindToHandler(None, &BHID_SFUIObject)?)
        }
    }
}

fn verb(cm: &IContextMenu, id: u32) -> Option<String> {
    let mut buf = [0u16; 128];
    unsafe {
        cm.GetCommandString(id as usize, GCS_VERBW, None, PSTR(buf.as_mut_ptr() as *mut u8), buf.len() as u32).ok()?;
    }
    Some(from_wide(&buf))
}

fn key_down(vk: windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY) -> bool {
    unsafe { GetKeyState(vk.0 as i32) < 0 }
}

fn invoke(cm: &IContextMenu, hwnd: HWND, id: u32, dir: &str, pt: POINT) -> windows::core::Result<()> {
    let dirw = wide(dir);
    let mut mask = CMIC_MASK_UNICODE | CMIC_MASK_PTINVOKE;
    if key_down(VK_CONTROL) {
        mask |= CMIC_MASK_CONTROL_DOWN;
    }
    if key_down(VK_SHIFT) {
        mask |= CMIC_MASK_SHIFT_DOWN;
    }
    let info = CMINVOKECOMMANDINFOEX {
        cbSize: size_of::<CMINVOKECOMMANDINFOEX>() as u32,
        fMask: mask,
        hwnd,
        // MAKEINTRESOURCE: the command offset in place of a verb string.
        lpVerb: PCSTR(id as usize as *const u8),
        lpVerbW: PCWSTR(id as usize as *const u16),
        lpDirectoryW: PCWSTR(dirw.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ptInvoke: pt,
        ..Default::default()
    };
    unsafe { cm.InvokeCommand(&info as *const _ as *const CMINVOKECOMMANDINFO) }
}

/// Shows the shell's context menu for `paths` in `folder` (none: the folder
/// background, with `extras` on top) at screen point `pt`.
pub fn context_menu(hwnd: HWND, s: &'static FileStrings, folder: &str, paths: &[String], extras: &[Extra], pt: POINT, can_rename: bool) -> Pick {
    let cm = match shell_menu(hwnd, folder, paths) {
        Ok(cm) => Some(cm),
        Err(e) => {
            trace(format!("context menu: no shell menu for {} items", paths.len()));
            if matches!(e, Problem::Ambiguous) {
                notify(hwnd, s.ambiguous_name.to_string());
                return Pick::Nothing;
            }
            None
        }
    };
    let Ok(menu) = (unsafe { CreatePopupMenu() }) else { return Pick::Nothing };
    append(menu, extras);
    let at = unsafe { windows::Win32::UI::WindowsAndMessaging::GetMenuItemCount(Some(menu)) }.max(0) as u32;
    if let Some(cm) = &cm {
        let mut flags = if can_rename { CMF_NORMAL | CMF_CANRENAME } else { CMF_NORMAL };
        if key_down(VK_SHIFT) {
            flags |= CMF_EXTENDEDVERBS;
        }
        let hr = unsafe { cm.QueryContextMenu(menu, at, FIRST_SHELL, 0x7FFF, flags) };
        if hr.is_err() {
            trace(format!("context menu: query failed 0x{:08x}", hr.0));
        }
        ACTIVE.with(|a| *a.borrow_mut() = Some((cm.cast().ok(), cm.cast().ok())));
    }
    let t = Instant::now();
    let cmd = unsafe { TrackPopupMenuEx(menu, (TPM_RETURNCMD | TPM_RIGHTBUTTON).0, pt.x, pt.y, hwnd, None) }.0 as u32;
    ACTIVE.with(|a| *a.borrow_mut() = None);
    let pick = match (&cm, cmd) {
        (_, 0) => Pick::Nothing,
        (_, c) if c < FIRST_SHELL => Pick::Ours(c),
        (Some(cm), c) => {
            let id = c - FIRST_SHELL;
            let v = verb(cm, id).unwrap_or_default();
            if v.eq_ignore_ascii_case("rename") {
                Pick::Rename
            } else if v.eq_ignore_ascii_case("eject") {
                Pick::Eject
            } else {
                if let Err(e) = invoke(cm, hwnd, id, folder, pt) {
                    trace(format!("context menu: command failed 0x{:08x}", e.code().0));
                }
                Pick::Shell
            }
        }
        (None, _) => Pick::Nothing,
    };
    trace(format!(
        "context menu: {} items, {}, open {} ms",
        paths.len(),
        match pick {
            Pick::Nothing => "dismissed",
            Pick::Rename => "rename",
            Pick::Eject => "eject",
            Pick::Ours(_) => "own command",
            Pick::Shell => "shell command",
        },
        t.elapsed().as_millis()
    ));
    unsafe {
        let _ = DestroyMenu(menu);
    }
    pick
}

/// Not in the windows crate: finish before InvokeCommand returns.
const CMIC_MASK_NOASYNC: u32 = 0x100;

/// Runs a canonical verb ("eject") on one item.
fn invoke_verb(hwnd: HWND, path: &str, name: &'static str) -> Result<(), Problem> {
    let r = (|| -> Result<(), Problem> {
        let cm = shell_menu(hwnd, "", &[path.to_string()])?;
        unsafe {
            let menu = CreatePopupMenu()?;
            let _ = cm.QueryContextMenu(menu, 0, FIRST_SHELL, 0x7FFF, CMF_NORMAL);
            let verb_a = format!("{name}\0");
            let verb_w = wide(name);
            let info = CMINVOKECOMMANDINFOEX {
                cbSize: size_of::<CMINVOKECOMMANDINFOEX>() as u32,
                fMask: CMIC_MASK_UNICODE | CMIC_MASK_NOASYNC,
                hwnd,
                lpVerb: PCSTR(verb_a.as_ptr()),
                lpVerbW: PCWSTR(verb_w.as_ptr()),
                nShow: SW_SHOWNORMAL.0,
                ..Default::default()
            };
            let r = cm.InvokeCommand(&info as *const _ as *const CMINVOKECOMMANDINFO);
            let _ = DestroyMenu(menu);
            Ok(r?)
        }
    })();
    trace(format!("verb {name}: {}", if r.is_ok() { "ok" } else { "failed" }));
    r
}

// ---------------------------------------------------------------------------
// Drag out

/// Drags `paths` out of the window with the shell's data object and drag
/// image; returns when the drop is over (a modal loop).
pub fn drag_out(hwnd: HWND, paths: &[String]) {
    let t = Instant::now();
    let r = (|| -> windows::core::Result<DROPEFFECT> {
        let (arr, _) = item_array(paths).map_err(|_| not_found())?;
        unsafe {
            let data: IDataObject = arr.BindToHandler(None, &BHID_DataObject)?;
            SHDoDragDrop(Some(hwnd), &data, None, DROPEFFECT_COPY | DROPEFFECT_MOVE | DROPEFFECT_LINK)
        }
    })();
    match r {
        Ok(e) => trace(format!("drag out: {} items, effect {}, {} ms", paths.len(), e.0, t.elapsed().as_millis())),
        Err(e) => trace(format!("drag out: {} items failed 0x{:08x}", paths.len(), e.code().0)),
    }
}

/// File-system paths in a dropped data object; virtual items are left out.
pub fn dropped_paths(data: &IDataObject) -> Vec<String> {
    let Ok(arr) = (unsafe { windows::Win32::UI::Shell::SHCreateShellItemArrayFromDataObject::<_, IShellItemArray>(data) }) else {
        return Vec::new();
    };
    let n = unsafe { arr.GetCount() }.unwrap_or(0);
    let mut out = Vec::new();
    for i in 0..n {
        if let Ok(it) = unsafe { arr.GetItemAt(i) }
            && let Some(p) = display(&it, SIGDN_FILESYSPATH)
        {
            out.push(p);
        }
    }
    if out.len() < n as usize {
        trace(format!("drop: {} of {n} items have no file path", n as usize - out.len()));
    }
    out
}


// ---------------------------------------------------------------------------
// Dropping in

/// The source's "Preferred DropEffect".
pub fn preferred_effect(data: &IDataObject) -> files_logic::Effect {
    use files_logic::Effect;
    let value = unsafe {
        let format = FORMATETC {
            cfFormat: RegisterClipboardFormatW(CFSTR_PREFERREDDROPEFFECT) as u16,
            ptd: std::ptr::null_mut(),
            dwAspect: DVASPECT_CONTENT.0,
            lindex: -1,
            tymed: TYMED_HGLOBAL.0 as u32,
        };
        let Ok(mut medium) = data.GetData(&format) else { return Effect::None };
        let g = medium.u.hGlobal;
        let p = GlobalLock(g) as *const u32;
        let v = if p.is_null() || GlobalSize(g) < 4 { 0 } else { std::ptr::read_unaligned(p) };
        let _ = GlobalUnlock(g);
        ReleaseStgMedium(&mut medium);
        v
    };
    match (value & DROPEFFECT_COPY.0 != 0, value & DROPEFFECT_MOVE.0 != 0) {
        (true, false) => Effect::Copy,
        (false, true) => Effect::Move,
        _ => Effect::None,
    }
}

/// The temporary folder as %TEMP% spells it and in its long form.
pub fn temp_dirs() -> Vec<String> {
    let short = std::env::temp_dir().display().to_string();
    let mut buf = [0u16; 1024];
    let n = unsafe { GetLongPathNameW(&HSTRING::from(short.as_str()), Some(&mut buf)) } as usize;
    let long = (n > 0 && n < buf.len()).then(|| String::from_utf16_lossy(&buf[..n]));
    std::iter::once(short).chain(long).collect()
}

/// The menu after a right-button drag: Some(true) moves, Some(false) copies,
/// None does nothing. Pumps messages, so call with nothing borrowed.
pub fn drop_menu(hwnd: HWND, s: &'static FileStrings, pt: POINT, copy: bool, mv: bool) -> Option<bool> {
    const COPY: u32 = 1;
    const MOVE: u32 = 2;
    unsafe {
        let menu = CreatePopupMenu().ok()?;
        if copy {
            let _ = AppendMenuW(menu, MF_STRING, COPY as usize, &HSTRING::from(s.copy_here));
        }
        if mv {
            let _ = AppendMenuW(menu, MF_STRING, MOVE as usize, &HSTRING::from(s.move_here));
        }
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(menu, MF_STRING, 3, &HSTRING::from(s.cancel));
        // Lets a click elsewhere dismiss the menu; Windows may refuse when the
        // drag came from another process, and Cancel is still there.
        let _ = SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenuEx(menu, (TPM_RETURNCMD | TPM_RIGHTBUTTON).0, pt.x, pt.y, hwnd, None).0 as u32;
        let _ = DestroyMenu(menu);
        match cmd {
            COPY => Some(false),
            MOVE => Some(true),
            _ => None,
        }
    }
}
