//! What Windows adds to the context menu: the programs of "Open With" and
//! the commands of other programs ("More Actions"). Shell extensions load
//! slowly and some hang, so one worker thread owns them for the life of the
//! process; it pumps messages because their dialogs and property sheets do.

use std::cell::RefCell;
use std::sync::atomic::{AtomicIsize, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Instant;

use macrust_ui::files::menu::{self, APP_BASE, ShellRow};
use macrust_ui::gfx::{self, Image};
use macrust_ui::menu::MenuEntry;
use macrust_ui::tiny_skia::{IntSize, Pixmap};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{DeleteObject, HBITMAP};
use windows::Win32::System::Com::{CoTaskMemFree, IDataObject};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Ole::OleInitialize;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Shell::{
    ASSOC_FILTER_RECOMMENDED, ASSOCF_NONE, ASSOCSTR_FRIENDLYAPPNAME, AssocQueryStringW, BHID_DataObject, CMF_CANRENAME, CMF_EXTENDEDVERBS,
    CMF_NORMAL, IAssocHandler, IContextMenu, IContextMenu2, IContextMenu3, OAIF_ALLOW_REGISTRATION, OAIF_EXEC, OPENASINFO,
    SHAssocEnumHandlers, SHDefExtractIconW, SHLoadIndirectString, SHMultiFileProperties, SHOP_FILEPATH, SHObjectProperties,
    SHOpenWithDialog,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyMenu, DispatchMessageW, GetIconInfo, GetMenuItemCount,
    GetMenuItemInfoW, GetMessageW, HICON, HMENU, HWND_MESSAGE, ICONINFO, MENUITEMINFOW, MFS_CHECKED, MFS_GRAYED, MFT_SEPARATOR,
    MIIM_BITMAP, MIIM_FTYPE, MIIM_ID, MIIM_STATE, MIIM_STRING, MIIM_SUBMENU, MSG, PostMessageW, PostThreadMessageW, RegisterClassExW,
    TranslateMessage, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_INITMENUPOPUP, WM_NULL, WM_UNINITMENUPOPUP, WNDCLASSEXW,
};
use windows::core::{HSTRING, Interface, PCWSTR, PWSTR, w};

use super::super::util::{from_wide, hwnd_from_isize, hwnd_to_isize};
use super::super::{icons, icons::Rgba};
use super::popup::Supply;
use super::shellops::{self, FIRST_SHELL};
use super::trace;

/// Windows allows menus inside menus without end; nobody looks deeper.
const MAX_DEPTH: usize = 4;
const MAX_ROWS: i32 = 200;
/// Icon size to ask for: 16 pt rows on screens up to 200%.
const ICON_PX: i32 = 32;
const WM_WORK: u32 = WM_APP + 1;

enum Job {
    Load { seq: u64, owner: isize, reply: Sender<Found>, wake: u32, folder: String, paths: Vec<String>, extended: bool },
    /// A shell command or a program of the menu with this number.
    Run { seq: u64, owner: isize, pick: Pick, at: (i32, i32) },
    Properties { owner: isize, paths: Vec<String> },
    OpenAs { owner: isize, path: String },
}

pub enum Pick {
    Command(u32),
    Program(usize),
    Share { failed: &'static str },
}

struct App {
    name: String,
    icon: Option<Rgba>,
}

enum Found {
    Programs { list: Vec<App>, default: bool },
    Commands(Vec<ShellRow>),
}

static JOBS: std::sync::Mutex<Option<Sender<Job>>> = std::sync::Mutex::new(None);
static WORKER: AtomicIsize = AtomicIsize::new(0);
/// The newest menu; loading for an older one stops.
static SEQ: AtomicU64 = AtomicU64::new(0);

fn send(job: Job) {
    let mut jobs = JOBS.lock().unwrap_or_else(|e| e.into_inner());
    if jobs.is_none() {
        let (tx, rx) = channel();
        let (ready_tx, ready) = channel::<()>();
        let made = std::thread::Builder::new().name("files-menu".into()).spawn(move || worker(rx, ready_tx));
        // Without its window the worker would never hear of the job.
        if made.is_err() || ready.recv_timeout(std::time::Duration::from_secs(2)).is_err() {
            trace("menu worker: did not start");
            return;
        }
        *jobs = Some(tx);
    }
    let Some(tx) = jobs.as_ref() else { return };
    if tx.send(job).is_ok() {
        unsafe {
            let _ = PostMessageW(Some(hwnd_from_isize(WORKER.load(Ordering::Relaxed))), WM_WORK, WPARAM(0), LPARAM(0));
        }
    }
}

pub fn properties(hwnd: HWND, paths: Vec<String>) {
    send(Job::Properties { owner: hwnd_to_isize(hwnd), paths });
}

pub fn open_as(hwnd: HWND, path: String) {
    send(Job::OpenAs { owner: hwnd_to_isize(hwnd), path });
}

/// The rows of one menu, as they are found.
pub struct ShellMenu {
    seq: u64,
    owner: HWND,
    rx: Receiver<Found>,
    s: &'static macrust_ui::files::strings::FileStrings,
}

impl ShellMenu {
    /// Asks for everything at once: by the time the pointer reaches the
    /// submenus their rows are usually there.
    pub fn load(owner: HWND, folder: String, paths: Vec<String>, extended: bool, s: &'static macrust_ui::files::strings::FileStrings) -> Self {
        let seq = SEQ.fetch_add(1, Ordering::Relaxed) + 1;
        let (reply, rx) = channel();
        let wake = unsafe { GetCurrentThreadId() };
        send(Job::Load { seq, owner: hwnd_to_isize(owner), reply, wake, folder, paths, extended });
        Self { seq, owner, rx, s }
    }

    pub fn run(&self, pick: Pick, at: POINT) {
        send(Job::Run { seq: self.seq, owner: hwnd_to_isize(self.owner), pick, at: (at.x, at.y) });
    }
}

impl Supply for ShellMenu {
    fn want(&mut self, _: u32) {}

    fn arrived(&mut self) -> Vec<(u32, Vec<MenuEntry>)> {
        self.rx
            .try_iter()
            .map(|f| match f {
                Found::Programs { list, default } => (menu::OPEN_WITH, programs(list, default, self.s)),
                Found::Commands(rows) => {
                    let mut m = menu::from_shell(rows, true);
                    if m.is_empty() {
                        m.push(MenuEntry::item(self.s.no_actions, 0).enabled(false));
                    }
                    m.push(MenuEntry::sep());
                    m.push(MenuEntry::item(self.s.windows_menu, menu::WINDOWS_MENU));
                    (menu::MORE, m)
                }
            })
            .collect()
    }
}

/// The default program on top, then the rest, then a way to any other.
fn programs(list: Vec<App>, default: bool, s: &macrust_ui::files::strings::FileStrings) -> Vec<MenuEntry> {
    let n = list.len();
    let mut m = Vec::new();
    for (i, a) in list.into_iter().enumerate() {
        let first = default && i == 0;
        let label = if first { format!("{} {}", a.name, s.default_app) } else { a.name };
        let image = a.icon.and_then(|r| Image::from_rgba(r.w, r.h, r.data)).map(std::rc::Rc::new);
        m.push(MenuEntry::item(label, APP_BASE + i as u32).image(image));
        if first && n > 1 {
            m.push(MenuEntry::sep());
        }
    }
    if n > 0 {
        m.push(MenuEntry::sep());
    }
    m.push(MenuEntry::item(s.other_app, menu::OTHER_APP));
    m
}

// ---------------------------------------------------------------------------
// The worker

struct State {
    rx: Receiver<Job>,
    /// The menu the user sees now.
    seq: u64,
    cm: Option<IContextMenu>,
    hmenu: Option<HMENU>,
    share: Option<u32>,
    apps: Vec<IAssocHandler>,
    folder: String,
    paths: Vec<String>,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

fn worker(rx: Receiver<Job>, ready: Sender<()>) {
    unsafe {
        // Copying and dragging verbs need OLE, not only COM.
        let _ = OleInitialize(None);
        let hinst = GetModuleHandleW(PCWSTR::null()).unwrap_or_default();
        let class = w!("macRust.FilesMenuWorker");
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(worker_proc),
            hInstance: hinst.into(),
            lpszClassName: class,
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let Ok(hwnd) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class,
            PCWSTR::null(),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            Some(hinst.into()),
            None,
        ) else {
            return;
        };
        STATE.with(|s| {
            *s.borrow_mut() = Some(State {
                rx,
                seq: 0,
                cm: None,
                hmenu: None,
                share: None,
                apps: Vec::new(),
                folder: String::new(),
                paths: Vec::new(),
            });
        });
        WORKER.store(hwnd_to_isize(hwnd), Ordering::Relaxed);
        let _ = ready.send(());
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

unsafe extern "system" fn worker_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg != WM_WORK {
        return unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
    }
    // One job per message; a job that shows a dialog pumps messages, and the
    // next job then runs inside it, so nothing stays borrowed here.
    let job = STATE.with(|s| s.try_borrow().ok().and_then(|s| s.as_ref().and_then(|s| s.rx.try_recv().ok())));
    match job {
        Some(Job::Load { seq, owner, reply, wake, folder, paths, extended }) => {
            load(seq, hwnd_from_isize(owner), &reply, wake, folder, paths, extended);
        }
        Some(Job::Run { seq, owner, pick, at }) => {
            // The count keeps the process alive until the command returns.
            let _finish = shellops::external_done(owner);
            run(seq, hwnd_from_isize(owner), pick, POINT { x: at.0, y: at.1 });
        }
        None => {}
        Some(Job::Properties { owner, paths }) => show_properties(hwnd_from_isize(owner), &paths),
        Some(Job::OpenAs { owner, path }) => open_with_dialog(hwnd_from_isize(owner), &path),
    }
    LRESULT(0)
}

fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    STATE.with(|s| s.try_borrow_mut().ok().and_then(|mut s| s.as_mut().map(f)))
}

fn stale(seq: u64) -> bool {
    SEQ.load(Ordering::Relaxed) != seq
}

fn load(seq: u64, owner: HWND, reply: &Sender<Found>, wake: u32, folder: String, paths: Vec<String>, extended: bool) {
    let old = with_state(|s| {
        s.seq = seq;
        s.folder.clone_from(&folder);
        s.paths.clone_from(&paths);
        s.share = None;
        (s.cm.take(), s.hmenu.take(), std::mem::take(&mut s.apps))
    });
    if let Some((cm, hmenu, apps)) = old {
        if let Some(h) = hmenu {
            unsafe {
                let _ = DestroyMenu(h);
            }
        }
        drop((cm, apps));
    }
    if stale(seq) {
        return;
    }
    let send = |f: Found| {
        if reply.send(f).is_ok() {
            unsafe {
                let _ = PostThreadMessageW(wake, WM_NULL, WPARAM(0), LPARAM(0));
            }
        }
    };
    let t = Instant::now();
    if let Some(ext) = common_extension(&paths) {
        let (list, handlers, default) = find_programs(&ext);
        trace(format!("menu: {} programs in {} ms", list.len(), t.elapsed().as_millis()));
        with_state(|s| s.apps = handlers);
        send(Found::Programs { list, default });
    }
    if stale(seq) {
        return;
    }
    let t = Instant::now();
    let rows = match commands(owner, &folder, &paths, extended) {
        Some((cm, hmenu, rows, share)) => {
            with_state(|s| {
                s.cm = Some(cm);
                s.hmenu = Some(hmenu);
                s.share = share;
            });
            rows
        }
        None => Vec::new(),
    };
    trace(format!("menu: {} Windows rows in {} ms", rows.len(), t.elapsed().as_millis()));
    send(Found::Commands(rows));
}

/// ".txt" when every path is a file of that kind.
fn common_extension(paths: &[String]) -> Option<String> {
    let ext = |p: &String| {
        let m = std::fs::metadata(p).ok()?;
        if m.is_dir() { None } else { Some(std::path::Path::new(p).extension()?.to_string_lossy().to_lowercase()) }
    };
    let first = ext(paths.first()?)?;
    paths.iter().skip(1).take(64).all(|p| ext(p).as_ref() == Some(&first)).then(|| format!(".{first}"))
}

fn take_string(p: windows::core::Result<PWSTR>) -> Option<String> {
    let p = p.ok()?;
    unsafe {
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s.filter(|s| !s.is_empty())
    }
}

fn default_program(ext: &str) -> Option<String> {
    let mut buf = [0u16; 260];
    let mut n = buf.len() as u32;
    unsafe {
        AssocQueryStringW(ASSOCF_NONE, ASSOCSTR_FRIENDLYAPPNAME, &HSTRING::from(ext), w!("open"), Some(PWSTR(buf.as_mut_ptr())), &mut n)
            .ok()
            .ok()?;
    }
    Some(from_wide(&buf)).filter(|s| !s.is_empty())
}

/// Programs that open `ext`, the default one first (then the last value is true).
fn find_programs(ext: &str) -> (Vec<App>, Vec<IAssocHandler>, bool) {
    let mut found: Vec<(App, IAssocHandler)> = Vec::new();
    unsafe {
        let Ok(list) = SHAssocEnumHandlers(&HSTRING::from(ext), ASSOC_FILTER_RECOMMENDED) else { return Default::default() };
        while found.len() < 24 {
            let mut one = [None];
            let mut got = 0u32;
            if list.Next(&mut one, Some(&mut got)).is_err() || got == 0 {
                break;
            }
            let [Some(h)] = one else { break };
            let Some(name) = take_string(h.GetUIName()) else { continue };
            if found.iter().any(|f| f.0.name == name) {
                continue;
            }
            let icon = program_icon(&h);
            found.push((App { name, icon }, h));
        }
    }
    let at = default_program(ext).and_then(|d| found.iter().position(|f| f.0.name.eq_ignore_ascii_case(&d)));
    if let Some(at) = at {
        let f = found.remove(at);
        found.insert(0, f);
    }
    let (list, handlers) = found.into_iter().unzip();
    (list, handlers, at.is_some())
}

/// In the Dock's shape, so a program looks the same in both.
fn shaped(r: Rgba) -> Option<Rgba> {
    let pm = Pixmap::from_vec(r.data.clone(), IntSize::from_wh(r.w, r.h)?)?;
    Some(match gfx::mac_icon(&pm) {
        Some(m) => Rgba { w: m.pixmap.width(), h: m.pixmap.height(), data: m.pixmap.data().to_vec() },
        None => r,
    })
}

fn program_icon(h: &IAssocHandler) -> Option<Rgba> {
    unsafe {
        // The program file itself has the best picture.
        if let Some(exe) = take_string(h.GetName()).filter(|p| std::path::Path::new(p).is_file()) {
            return icons::load(&exe, ICON_PX * 2, false).and_then(shaped);
        }
        let (mut path, mut index) = (PWSTR::null(), 0i32);
        h.GetIconLocation(&mut path, &mut index).ok()?;
        let path = take_string(Ok(path))?;
        if path.starts_with('@') {
            // A Store app names a picture inside its package.
            let mut buf = [0u16; 1024];
            SHLoadIndirectString(&HSTRING::from(path.as_str()), &mut buf, None).ok()?;
            return icons::load(&from_wide(&buf), ICON_PX * 2, true).and_then(shaped);
        }
        let mut icon = HICON::default();
        SHDefExtractIconW(&HSTRING::from(path.as_str()), index, 0, Some(&mut icon), None, ICON_PX as u32).ok().ok()?;
        let r = icon_pixels(icon);
        let _ = DestroyIcon(icon);
        r.and_then(shaped)
    }
}

fn icon_pixels(icon: HICON) -> Option<Rgba> {
    unsafe {
        let mut info = ICONINFO::default();
        GetIconInfo(icon, &mut info).ok()?;
        let r = icons::read_bitmap(info.hbmColor);
        let _ = DeleteObject(info.hbmColor.into());
        let _ = DeleteObject(info.hbmMask.into());
        r
    }
}

type Commands = (IContextMenu, HMENU, Vec<ShellRow>, Option<u32>);

fn commands(owner: HWND, folder: &str, paths: &[String], extended: bool) -> Option<Commands> {
    let cm = shellops::shell_menu(owner, folder, paths).ok()?;
    unsafe {
        let menu = CreatePopupMenu().ok()?;
        let mut flags = CMF_NORMAL | CMF_CANRENAME;
        if extended {
            flags |= CMF_EXTENDEDVERBS;
        }
        let hr = cm.QueryContextMenu(menu, 0, FIRST_SHELL, 0x7FFF, flags);
        if hr.is_err() {
            trace(format!("menu: query failed 0x{:08x}", hr.0));
        }
        let mut share = None;
        let rows = read(&cm, menu, 0, &mut share);
        Some((cm, menu, rows, share))
    }
}

/// Submenus such as "Send to" get their rows only when they are shown.
fn fill(cm: &IContextMenu, menu: HMENU, at: i32) {
    unsafe {
        let (wp, lp) = (WPARAM(menu.0 as usize), LPARAM(at as isize));
        if let Ok(cm3) = cm.cast::<IContextMenu3>() {
            let mut r = LRESULT(0);
            let _ = cm3.HandleMenuMsg2(WM_INITMENUPOPUP, wp, lp, Some(&mut r));
        } else if let Ok(cm2) = cm.cast::<IContextMenu2>() {
            let _ = cm2.HandleMenuMsg(WM_INITMENUPOPUP, wp, lp);
        }
    }
}

fn read(cm: &IContextMenu, menu: HMENU, depth: usize, share: &mut Option<u32>) -> Vec<ShellRow> {
    let mut out = Vec::new();
    let n = unsafe { GetMenuItemCount(Some(menu)) }.min(MAX_ROWS);
    for i in 0..n {
        let mut text = [0u16; 512];
        let mut mi = MENUITEMINFOW {
            cbSize: size_of::<MENUITEMINFOW>() as u32,
            fMask: MIIM_FTYPE | MIIM_ID | MIIM_STATE | MIIM_STRING | MIIM_SUBMENU | MIIM_BITMAP,
            dwTypeData: PWSTR(text.as_mut_ptr()),
            cch: text.len() as u32 - 1,
            ..Default::default()
        };
        if unsafe { GetMenuItemInfoW(menu, i as u32, true, &mut mi) }.is_err() {
            continue;
        }
        if mi.fType.contains(MFT_SEPARATOR) {
            out.push(ShellRow { separator: true, ..Default::default() });
            continue;
        }
        let ours = mi.wID.checked_sub(FIRST_SHELL).filter(|_| mi.hSubMenu.is_invalid());
        let verb = ours.filter(|_| depth == 0).and_then(|id| shellops::verb(cm, id)).unwrap_or_default();
        if verb.eq_ignore_ascii_case("windows.modernshare") {
            *share = ours;
        }
        let children = if mi.hSubMenu.is_invalid() || depth + 1 >= MAX_DEPTH {
            Vec::new()
        } else {
            fill(cm, mi.hSubMenu, i);
            let rows = read(cm, mi.hSubMenu, depth + 1, share);
            unsafe {
                let _ = cm.cast::<IContextMenu3>().map(|c| c.HandleMenuMsg2(WM_UNINITMENUPOPUP, WPARAM(mi.hSubMenu.0 as usize), LPARAM(0), None));
            }
            rows
        };
        if !mi.hSubMenu.is_invalid() && children.is_empty() {
            continue;
        }
        out.push(ShellRow {
            // Rows that programs paint themselves have no text; "Show Windows
            // Menu" still has them.
            label: from_wide(&text),
            id: ours.unwrap_or_default(),
            verb,
            enabled: mi.fState.0 & MFS_GRAYED.0 == 0,
            checked: mi.fState.contains(MFS_CHECKED),
            separator: false,
            icon: row_icon(mi.hbmpItem),
            children,
        });
    }
    out
}

fn row_icon(b: HBITMAP) -> Option<(u32, u32, Vec<u8>)> {
    // Small numbers (HBMMENU_*) are system pictures or "ask me to paint".
    if !(16..).contains(&(b.0 as isize)) {
        return None;
    }
    let r = unsafe { icons::read_bitmap(b) }?;
    Some((r.w, r.h, r.data))
}

fn run(seq: u64, owner: HWND, pick: Pick, at: POINT) {
    let t = Instant::now();
    let state = with_state(|s| (s.seq == seq).then(|| (s.cm.clone(), s.share, s.apps.clone(), s.folder.clone(), s.paths.clone()))).flatten();
    let Some((cm, share, apps, folder, paths)) = state else { return };
    let (what, r) = match pick {
        Pick::Command(id) => ("command", cm.map(|cm| shellops::invoke(&cm, owner, id, &folder, at))),
        Pick::Share { failed } => {
            let r = cm.zip(share).map(|(cm, id)| shellops::invoke(&cm, owner, id, &folder, at));
            if !matches!(r, Some(Ok(()))) {
                shellops::notify(owner, failed.to_string());
            }
            ("share", r)
        }
        Pick::Program(i) => (
            "program",
            apps.get(i).map(|h| unsafe {
                let (arr, _) = shellops::item_array(&paths).map_err(|_| windows::core::Error::from_hresult(windows::Win32::Foundation::E_FAIL))?;
                let data: IDataObject = arr.BindToHandler(None, &BHID_DataObject)?;
                h.Invoke(&data)
            }),
        ),
    };
    let result = match r {
        None => "not there".into(),
        Some(Ok(())) => "ok".into(),
        Some(Err(e)) => format!("failed 0x{:08x}", e.code().0),
    };
    trace(format!("menu {what}: {result} in {} ms", t.elapsed().as_millis()));
}

fn show_properties(owner: HWND, paths: &[String]) {
    let ok = unsafe {
        if let [one] = paths {
            SHObjectProperties(Some(owner), SHOP_FILEPATH, &HSTRING::from(one.as_str()), PCWSTR::null()).as_bool()
        } else {
            shellops::item_array(paths)
                .ok()
                .and_then(|(a, _)| a.BindToHandler::<_, IDataObject>(None, &BHID_DataObject).ok())
                .is_some_and(|d| SHMultiFileProperties(&d, 0).is_ok())
        }
    };
    trace(format!("properties: {} items {}", paths.len(), if ok { "ok" } else { "failed" }));
}

fn open_with_dialog(owner: HWND, path: &str) {
    let file = HSTRING::from(path);
    let info = OPENASINFO { pcszFile: PCWSTR(file.as_ptr()), pcszClass: PCWSTR::null(), oaifInFlags: OAIF_EXEC | OAIF_ALLOW_REGISTRATION };
    let r = unsafe { SHOpenWithDialog(Some(owner), &info) };
    trace(format!("open with dialog: {}", if r.is_ok() { "ok" } else { "closed" }));
}
