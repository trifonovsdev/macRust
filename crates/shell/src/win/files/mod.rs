//! The file manager process: `macrust.exe --files [folder] [--select name]`.
//! It runs apart from the shell so a crash while browsing cannot take the
//! Dock down. One process per user serves every window; a second launch
//! hands its folder to the running one over WM_COPYDATA.

mod dragdrop;
mod fsenum;
mod motion;
mod pacer;
mod popup;
mod shellmenu;
mod shellops;
mod window;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::path::Path;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use macrust_ui::files::art::Art;
use macrust_ui::files::cache::Bounded;
use macrust_ui::files::layout::View;
use macrust_ui::files::model::{Column, Sort};
use macrust_ui::files::strings::FileStrings;
use macrust_ui::files::Section;
use macrust_ui::gfx::Image;
use macrust_ui::strings::Strings;
use macrust_ui::text::Text;
use macrust_ui::theme::Theme;
use macrust_ui::Ctx;
use macrust_ui::genie::Dir;
use macrust_ui::launch::Anchor;
use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Ole::OleInitialize;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext};
use windows::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID;
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, CreateWindowExW, DefWindowProcW, DispatchMessageW, FindWindowExW, GetMessageW,
    HWND_MESSAGE, MB_ICONWARNING, MB_OK, MSG, MessageBoxW, RegisterClassExW, SMTO_ABORTIFHUNG, SendMessageTimeoutW,
    TranslateMessage, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_COPYDATA, WNDCLASSEXW,
};
use windows::core::{HSTRING, PCWSTR, w};

use super::config;
use super::icons::{IconWorker, Request};
use super::system;
use super::util::{data_dir, log, redact};

/// Memory held by the icons and thumbnails shared between windows.
const ICON_BUDGET: usize = 96 << 20;

/// AppUserModelID of the file manager's windows; the Dock maps it to the
/// Finder tile and the menu bar names it.
pub const AUMID: &str = "macRust.Files";
/// The menu bar and Dock name; macOS keeps "Finder" in every language.
pub const APP_NAME: &str = "Finder";

const HOST_CLASS: PCWSTR = w!("macRust.FilesHost");
/// WM_COPYDATA tag of an "open a window" request.
const OPEN_TAG: usize = 0x4D46_0001;
const MOVE_TAG: usize = 0x4D46_0002;

const WM_APP_ICON: u32 = WM_APP + 1;
const WM_APP_DRIVES: u32 = WM_APP + 2;
const WM_APP_OPEN: u32 = WM_APP + 3;
const WM_APP_MOVE: u32 = WM_APP + 4;
const WM_APP_OPDONE: u32 = WM_APP + 5;

// ---------------------------------------------------------------------------
// Diagnostics: counts and timings only, never names or paths.

pub fn trace(msg: impl AsRef<str>) {
    super::util::trace(format!("files: {}", msg.as_ref()));
}

/// The process's trace, saved where the shell's report picks it up.
pub fn trace_path() -> std::path::PathBuf {
    data_dir().join("files-events.txt")
}

fn save_trace() {
    let _ = std::fs::write(trace_path(), redact(&super::util::trace_dump()));
}

// ---------------------------------------------------------------------------
// Options shared by all windows (view, sort, toggles, last window size)

#[derive(Clone, Copy, Debug)]
pub struct Options {
    pub view: View,
    pub sort: Sort,
    pub hidden: bool,
    pub pathbar: bool,
    pub preview: bool,
    /// Last window size, in points.
    pub w: i32,
    pub h: i32,
}

impl Default for Options {
    fn default() -> Self {
        Self { view: View::Icons, sort: Sort::default(), hidden: false, pathbar: true, preview: false, w: 920, h: 560 }
    }
}

fn options_path() -> std::path::PathBuf {
    data_dir().join("files.txt")
}

fn load_options() -> Options {
    let mut o = Options::default();
    let Ok(text) = std::fs::read_to_string(options_path()) else { return o };
    for line in text.lines() {
        let Some((k, v)) = line.split_once('=') else { continue };
        let (k, v) = (k.trim(), v.trim());
        let b = matches!(v, "1" | "true" | "on" | "yes");
        match k {
            "view" => {
                o.view = match v {
                    "list" => View::List,
                    "columns" => View::Columns,
                    _ => View::Icons,
                }
            }
            "sort" => {
                o.sort.column = match v {
                    "modified" => Column::Modified,
                    "size" => Column::Size,
                    "kind" => Column::Kind,
                    _ => Column::Name,
                }
            }
            "ascending" => o.sort.ascending = b,
            "folders_first" => o.sort.folders_first = b,
            "show_hidden" => o.hidden = b,
            "path_bar" => o.pathbar = b,
            "preview" => o.preview = b,
            "width" => o.w = v.parse().unwrap_or(o.w).clamp(480, 4000),
            "height" => o.h = v.parse().unwrap_or(o.h).clamp(320, 3000),
            _ => {}
        }
    }
    o
}

fn write_options(path: &Path, o: &Options) {
    let col = match o.sort.column {
        Column::Name => "name",
        Column::Modified => "modified",
        Column::Size => "size",
        Column::Kind => "kind",
    };
    let text = format!(
        "# macRust file manager. Ctrl+Shift+. shows hidden files.\nview = {}\nsort = {col}\nascending = {}\nfolders_first = {}\nshow_hidden = {}\npath_bar = {}\npreview = {}\nwidth = {}\nheight = {}\n",
        match o.view {
            View::Icons => "icons",
            View::List => "list",
            View::Columns => "columns",
        },
        o.sort.ascending,
        o.sort.folders_first,
        o.hidden,
        o.pathbar,
        o.preview,
        o.w,
        o.h
    );
    let _ = std::fs::write(path, text);
}

/// Keep filesystem/roaming-profile writes off the input and paint thread.
/// The last copy wins; closing Finder briefly waits for its last preferences.
enum WriteJob {
    Options(Options),
    Trace(String),
}

struct FileWriter {
    tx: Sender<WriteJob>,
    done: Receiver<()>,
}

impl FileWriter {
    fn start() -> Option<Self> {
        let opts_path = options_path();
        let log_path = trace_path();
        let (tx, rx) = channel();
        let (done_tx, done) = channel();
        std::thread::Builder::new().name("files-save".into()).spawn(move || {
            while let Ok(first) = rx.recv() {
                let (mut opts, mut log) = (None, None);
                for job in std::iter::once(first).chain(rx.try_iter()).take(64) {
                    match job {
                        WriteJob::Options(o) => opts = Some(o),
                        WriteJob::Trace(s) => log = Some(s),
                    }
                }
                if let Some(o) = opts { write_options(&opts_path, &o); }
                if let Some(s) = log { let _ = std::fs::write(&log_path, redact(&s)); }
            }
            let _ = done_tx.send(());
        }).ok()?;
        Some(Self { tx, done })
    }

    fn finish(self) {
        drop(self.tx);
        let _ = self.done.recv_timeout(Duration::from_millis(250));
    }
}

// ---------------------------------------------------------------------------
// Per-process state on the UI thread

/// The Locations section and (root, display name) of each drive.
type Drives = (Section, Vec<(String, String)>);

pub(super) struct Shared {
    pub ctx: Ctx,
    pub art: Rc<Art>,
    pub strings: &'static FileStrings,
    pub host: HWND,
    pub opts: Options,
    pub sections: Vec<Section>,
    pub roots: Vec<(String, String)>,
    /// Kind names per extension, learned from every listing.
    pub kinds: HashMap<String, String>,
    /// Folders listed before in this process (hashes), for cold/warm timings.
    pub seen: HashSet<u64>,
    icons: Vec<IconWorker<Image>>,
    writer: Option<FileWriter>,
    icon_next: u64,
    /// Request id -> cache key.
    icon_ids: HashMap<u64, String>,
    /// Cache key -> windows waiting for it.
    icon_waiting: HashMap<String, Vec<isize>>,
    icon_cache: Bounded<Option<Rc<Image>>>,
    pub icon_hits: u64,
    pub icon_misses: u64,
    drives: Option<Receiver<Drives>>,
}

thread_local! {
    static SHARED: RefCell<Option<Shared>> = const { RefCell::new(None) };
}

pub(super) fn with_shared<R>(f: impl FnOnce(&mut Shared) -> R) -> Option<R> {
    SHARED.with(|s| s.try_borrow_mut().ok().and_then(|mut g| g.as_mut().map(f)))
}

fn dark_wanted() -> bool {
    match config::load_settings().appearance.as_str() {
        "dark" => true,
        "light" => false,
        _ => system::system_dark(),
    }
}

impl Shared {
    /// Hands out icons: from the cache at once, else queued on a worker.
    pub fn request_icons(&mut self, hwnd: HWND, reqs: Vec<macrust_ui::files::IconRequest>) -> Vec<(String, Option<Rc<Image>>)> {
        let mut ready = Vec::new();
        for r in reqs {
            if let Some(img) = self.icon_cache.get(&r.key) {
                self.icon_hits += 1;
                ready.push((r.key, img.clone()));
                continue;
            }
            let waiting = self.icon_waiting.entry(r.key.clone()).or_default();
            let first = waiting.is_empty();
            let id = super::util::hwnd_to_isize(hwnd);
            if !waiting.contains(&id) {
                waiting.push(id);
            }
            if !first {
                continue;
            }
            self.icon_misses += 1;
            let id = self.icon_next;
            self.icon_next += 1;
            self.icon_ids.insert(id, r.key.clone());
            let worker = &self.icons[(id as usize) % self.icons.len()];
            worker.request(Request { id, parse_name: r.path, size: r.size as i32, thumbnail: r.thumbnail });
        }
        ready
    }

    fn icons_arrived(&mut self) -> Vec<(isize, String, Option<Rc<Image>>)> {
        let mut out = Vec::new();
        // Drain in small batches when a directory's images complete all
        // at once. Color conversion and mip construction already ran on
        // each worker, so these deliveries only move prepared pixels.
        for wk in &self.icons {
            let mut used = 0;
            while used < 12 && let Ok((id, ready)) = wk.rx.try_recv() {
                used += 1;
                let Some(key) = self.icon_ids.remove(&id) else { continue };
                let img = ready.map(Rc::new);
                // A large preview is owned by its window, not by the global
                // extension cache (thousands of these would retain >1 GiB).
                if !key.starts_with("q:") {
                    // Per-file icons and thumbnails are many; bound their memory.
                    let cost = img.as_ref().map_or(0, |i| (i.base().width() * i.base().height()) as usize * 16 / 3) + 1024;
                    self.icon_cache.insert(key.clone(), img.clone(), cost, |_| false);
                }
                for h in self.icon_waiting.remove(&key).unwrap_or_default() {
                    out.push((h, key.clone(), img.clone()));
                }
            }
            if used == 12 {
                unsafe {
                    let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(
                        Some(self.host), WM_APP_ICON, WPARAM(0), LPARAM(0)
                    );
                }
            }
        }
        out
    }

    pub fn save_options(&self) {
        if let Some(writer) = &self.writer { let _ = writer.tx.send(WriteJob::Options(self.opts)); }
    }

    pub fn save_trace_later(&self) {
        if let Some(writer) = &self.writer {
            let _ = writer.tx.send(WriteJob::Trace(super::util::trace_dump()));
        }
    }

    /// Re-reads drives on a worker thread (startup, device changes).
    pub fn refresh_drives(&mut self) {
        let (tx, rx) = channel();
        let host = super::util::hwnd_to_isize(self.host);
        let strings = self.strings;
        self.drives = Some(rx);
        let _ = std::thread::Builder::new().name("files-drives".into()).spawn(move || {
            unsafe {
                let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
            }
            let t = std::time::Instant::now();
            let r = shellops::locations(strings);
            trace(format!("drives: {} in {} ms", r.0.places.len().saturating_sub(1), t.elapsed().as_millis()));
            if tx.send(r).is_ok() {
                unsafe {
                    let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(
                        Some(super::util::hwnd_from_isize(host)),
                        WM_APP_DRIVES,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
            }
        });
    }

    /// The theme follows Windows (or the shell's appearance setting).
    pub fn update_theme(&mut self) -> bool {
        let dark = dark_wanted();
        let changed = self.ctx.theme.dark != dark;
        self.ctx.theme = Theme { dark };
        changed
    }
}

fn load_fonts(text: &mut Text) {
    let windir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into());
    for f in ["segoeui.ttf", "seguisym.ttf"] {
        if let Ok(bytes) = std::fs::read(format!("{windir}\\Fonts\\{f}"))
            && let Ok(font) = macrust_ui::text::FontArc::try_from_vec(bytes)
        {
            text.add_fallback(font);
        }
    }
}

// ---------------------------------------------------------------------------
// The hidden host window: open requests, icon and drive results

unsafe extern "system" fn host_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_COPYDATA => {
            if lp.0 == 0 {
                return LRESULT(0);
            }
            let cds = unsafe { &*(lp.0 as *const COPYDATASTRUCT) };
            let max = match cds.dwData {
                OPEN_TAG => 160 << 10,
                MOVE_TAG => 256,
                _ => return LRESULT(0),
            };
            if cds.lpData.is_null() || cds.cbData == 0 || cds.cbData > max || !cds.cbData.is_multiple_of(2)
            {
                return LRESULT(0);
            }
            let units = unsafe { std::slice::from_raw_parts(cds.lpData as *const u16, cds.cbData as usize / 2) };
            let text = String::from_utf16_lossy(units);
            let mut parts = text.split('\0');
            if cds.dwData == MOVE_TAG {
                let Some((id, dir, anchor, below)) = parts.next().and_then(|p| {
                    let id = p.parse::<isize>().ok()?;
                    let dir = match parts.next()? {
                        "min" => Dir::Minimize,
                        "show" => Dir::Restore,
                        _ => return None,
                    };
                    let raw = parts.next()?;
                    let anchor = if raw.is_empty() { None } else {
                        Some(Anchor::parse(raw).filter(|a| a.width != 0)?)
                    };
                    let below = if let Some(raw) = parts.next() {
                        Some(super::util::hwnd_from_isize(raw.parse::<isize>().ok()?))
                    } else {
                        None
                    };
                    parts.next().is_none().then_some((id, dir, anchor, below))
                }) else { return LRESULT(0) };
                // Never act on a handle outside this process's Finder map.
                let target = super::util::hwnd_from_isize(id);
                if !window::owns(target) {
                    return LRESULT(0);
                }
                let accepted = MOVES.with(|p| {
                    let mut p = p.borrow_mut();
                    if p.len() >= 16 { return false }
                    p.push(MoveRequest { target, dir, anchor, below });
                    true
                });
                if !accepted {
                    return LRESULT(0);
                }
                unsafe {
                    let result = windows::Win32::UI::WindowsAndMessaging::PostMessageW(Some(hwnd), WM_APP_MOVE, WPARAM(0), LPARAM(0));
                    if result.is_err() {
                        MOVES.with(|p| p.borrow_mut().pop());
                        return LRESULT(0);
                    }
                }
                return LRESULT(1);
            }
            let path = parts.next().filter(|p| !p.is_empty()).map(str::to_string);
            let select = parts.next().filter(|p| !p.is_empty()).map(str::to_string);
            let origin = parts.next().and_then(Origin::parse);
            trace("open request from another process");
            // Opening may show a window (and so send messages back to us):
            // do it after this SendMessage has returned.
            PENDING.with(|p| p.borrow_mut().push(OpenRequest { path, select, origin }));
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(Some(hwnd), WM_APP_OPEN, WPARAM(0), LPARAM(0));
            }
            LRESULT(1)
        }
        WM_APP_OPEN => {
            let pending = PENDING.with(|p| std::mem::take(&mut *p.borrow_mut()));
            for OpenRequest { path, select, origin } in pending {
                window::open_at(path, select, origin);
            }
            LRESULT(0)
        }
        WM_APP_MOVE => {
            let pending = MOVES.with(|p| std::mem::take(&mut *p.borrow_mut()));
            for MoveRequest { target, dir, anchor, below } in pending {
                window::dock_move(target, dir, anchor, below);
            }
            LRESULT(0)
        }
        WM_APP_OPDONE => {
            window::operations_done();
            LRESULT(0)
        }
        WM_APP_ICON => {
            if let Some(arrived) = with_shared(|s| s.icons_arrived()) {
                window::icons_arrived(arrived);
            }
            LRESULT(0)
        }
        WM_APP_DRIVES => {
            let got = with_shared(|s| {
                let r = s.drives.as_ref().and_then(|rx| rx.try_recv().ok());
                if let Some((sec, roots)) = r {
                    s.sections.truncate(1);
                    s.sections.push(sec);
                    s.roots = roots;
                    true
                } else {
                    false
                }
            });
            if got == Some(true) {
                window::places_changed();
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

#[derive(Default)]
struct OpenRequest {
    path: Option<String>,
    select: Option<String>,
    origin: Option<Origin>,
}

#[derive(Clone, Copy)]
enum Origin {
    Dock(Anchor),
    Sample,
}

impl Origin {
    fn parse(s: &str) -> Option<Self> {
        if s == "sample" { Some(Self::Sample) } else { Anchor::parse(s).map(Self::Dock) }
    }

    fn arg(self) -> String {
        match self {
            Self::Dock(a) => a.arg(),
            Self::Sample => "sample".into(),
        }
    }
}

struct MoveRequest {
    target: HWND,
    dir: Dir,
    anchor: Option<Anchor>,
    below: Option<HWND>,
}

thread_local! {
    static PENDING: RefCell<Vec<OpenRequest>> = const { RefCell::new(Vec::new()) };
    static MOVES: RefCell<Vec<MoveRequest>> = const { RefCell::new(Vec::new()) };
}

fn find_host() -> Option<HWND> {
    unsafe { FindWindowExW(Some(HWND_MESSAGE), None, HOST_CLASS, PCWSTR::null()).ok().filter(|h| !h.is_invalid()) }
}

/// Asks the running file manager to open a window. False when none runs.
fn forward(path: Option<&str>, select: Option<&str>, origin: Option<Origin>) -> bool {
    let Some(host) = find_host() else { return false };
    let origin = origin.map(Origin::arg).unwrap_or_default();
    let payload = format!("{}\0{}\0{origin}", path.unwrap_or(""), select.unwrap_or(""));
    send(host, OPEN_TAG, &payload, 3000, true)
}

fn send(host: HWND, tag: usize, text: &str, timeout: u32, activate: bool) -> bool {
    send_reply(host, tag, text, timeout, activate).unwrap_or(false)
}

fn send_reply(host: HWND, tag: usize, text: &str, timeout: u32, activate: bool) -> Option<bool> {
    let payload: Vec<u16> = text.encode_utf16().collect();
    let cds = COPYDATASTRUCT { dwData: tag, cbData: (payload.len() * 2) as u32, lpData: payload.as_ptr() as *mut _ };
    unsafe {
        if activate {
            let _ = AllowSetForegroundWindow(super::tracker::window_pid(host));
        }
        let mut result = 0usize;
        let r = SendMessageTimeoutW(host, WM_COPYDATA, WPARAM(0), LPARAM(&cds as *const _ as isize), SMTO_ABORTIFHUNG, timeout, Some(&mut result));
        (r.0 != 0).then_some(result == 1)
    }
}

// ---------------------------------------------------------------------------
// Entry points

fn parse_args(args: &[String]) -> OpenRequest {
    let mut r = OpenRequest::default();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--select" => {
                r.select = args.get(i + 1).cloned();
                i += 1;
            }
            "--from-dock" => {
                r.origin = args.get(i + 1).and_then(|a| Origin::parse(a));
                i += 1;
            }
            a if !a.starts_with("--") && r.path.is_none() => r.path = Some(a.trim_matches('"').to_string()),
            _ => {}
        }
        i += 1;
    }
    r
}

/// Runs the file manager process; `args` follow `--files`.
pub fn run(args: &[String]) {
    let isolated = args.iter().any(|a| a == "--isolated-preview");
    if isolated && super::util::init_preview_data().is_err() {
        unsafe {
            MessageBoxW(None, w!("The standalone Finder preview could not create its private data directory."), w!("macRust preview"), MB_OK | MB_ICONWARNING);
        }
        return;
    }
    let host_class = if isolated { w!("macRust.FilesPreviewHost") } else { HOST_CLASS };
    std::panic::set_hook(Box::new(|info| {
        let thread = std::thread::current().name().unwrap_or("?").to_string();
        log(format!("files: panic in {thread}: {info}"));
        trace(format!("panic in {thread}"));
        save_trace();
        if thread == "main" {
            let text = HSTRING::from(format!(
                "The file manager stopped because of an error. The Dock and menu bar keep running.\n\nDetails: {}",
                data_dir().join("log.txt").display()
            ));
            unsafe {
                MessageBoxW(None, &text, w!("macRust"), MB_OK | MB_ICONWARNING);
            }
        }
    }));
    let OpenRequest { path, select, origin } = parse_args(args);
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        if !isolated {
            let mutex = CreateMutexW(None, false, w!("Local\\macRust.files"));
            if GetLastError() == ERROR_ALREADY_EXISTS {
                if let Ok(m) = mutex {
                    let _ = CloseHandle(m);
                }
                // The running one may still be starting: give its host window time to appear.
                for _ in 0..25 {
                    if forward(path.as_deref(), select.as_deref(), origin) {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(80));
                }
                log("files: the running file manager did not answer");
                return;
            }
        }
        // Drag and drop and the clipboard need OLE on the UI thread.
        if let Err(e) = OleInitialize(None) {
            log(format!("files: OleInitialize failed 0x{:08x}", e.code().0));
        }
        let _ = SetCurrentProcessExplicitAppUserModelID(&HSTRING::from(AUMID));
    }
    let t0 = std::time::Instant::now();
    let hinst = unsafe { GetModuleHandleW(PCWSTR::null()).unwrap_or_default() };
    let wc = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(host_proc),
        hInstance: hinst.into(),
        lpszClassName: host_class,
        ..Default::default()
    };
    unsafe { RegisterClassExW(&wc) };
    let Ok(host) = (unsafe {
        CreateWindowExW(WINDOW_EX_STYLE(0), host_class, PCWSTR::null(), WINDOW_STYLE(0), 0, 0, 0, 0, Some(HWND_MESSAGE), None, Some(hinst.into()), None)
    }) else {
        log("files: could not create the host window");
        return;
    };
    shellops::set_host(host, WM_APP_OPDONE);
    let ru = system::russian_ui();
    let strings: &'static FileStrings = if ru { &FileStrings::RU } else { &FileStrings::EN };
    let mut text = Text::bundled();
    load_fonts(&mut text);
    let ctx = Ctx::new(text, Theme { dark: dark_wanted() }, if ru { &Strings::RU } else { &Strings::EN });
    let icons = (0..3).map(|_| IconWorker::spawn_with(host, WM_APP_ICON, |r| {
        Image::from_rgba(r.w, r.h, r.data)
    })).collect();
    let mut shared = Shared {
        ctx,
        art: Rc::new(Art::new()),
        strings,
        host,
        opts: load_options(),
        sections: vec![shellops::favourites(strings)],
        roots: Vec::new(),
        kinds: HashMap::new(),
        seen: HashSet::new(),
        icons,
        writer: FileWriter::start(),
        icon_next: 1,
        icon_ids: HashMap::new(),
        icon_waiting: HashMap::new(),
        icon_cache: Bounded::new(ICON_BUDGET),
        icon_hits: 0,
        icon_misses: 0,
        drives: None,
    };
    shared.refresh_drives();
    SHARED.with(|s| *s.borrow_mut() = Some(shared));
    window::register_class();
    popup::register_class();
    trace(format!("started in {} ms", t0.elapsed().as_millis()));
    window::open_at(path, select, origin);

    let mut msg = MSG::default();
    loop {
        let r = unsafe { GetMessageW(&mut msg, None, 0, 0) };
        if r.0 <= 0 {
            break;
        }
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    if let Some((hits, misses)) = with_shared(|s| (s.icon_hits, s.icon_misses)) {
        trace(format!("exit: icon cache {hits} hits, {misses} loads"));
    }
    if let Some(Some(writer)) = with_shared(|s| {
        s.save_options();
        s.save_trace_later();
        s.writer.take()
    }) {
        writer.finish();
    } else {
        with_shared(|s| write_options(&options_path(), &s.opts));
        save_trace();
    }
}

// ---------------------------------------------------------------------------
// Used by the shell process: open folders here instead of in Explorer

/// Whether folders open in our file manager (settings: file_manager).
pub fn enabled() -> bool {
    config::load_settings().file_manager
}

/// Opens a file manager window: in the running process, else a new one.
/// False when neither worked, so the caller can fall back to Explorer.
pub fn open_window(path: Option<&str>, select: Option<&str>, origin: Option<Anchor>) -> bool {
    if forward(path, select, origin.map(Origin::Dock)) {
        return true;
    }
    let Ok(exe) = std::env::current_exe() else { return false };
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("--files");
    if let Some(p) = path {
        cmd.arg(p);
    }
    if let Some(s) = select {
        cmd.arg("--select").arg(s);
    }
    if let Some(p) = origin {
        cmd.arg("--from-dock").arg(p.arg());
    }
    unsafe {
        let _ = AllowSetForegroundWindow(windows::Win32::UI::WindowsAndMessaging::ASFW_ANY);
    }
    match cmd.spawn() {
        Ok(_) => true,
        Err(e) => {
            log(format!("files: could not start the file manager: {}, Explorer opens it", e.kind()));
            false
        }
    }
}

fn owned_host(target: HWND) -> Option<HWND> {
    if super::tracker::class_name(target) != "macRust.Files" {
        return None;
    }
    let host = find_host()?;
    let pid = super::tracker::window_pid(target);
    (pid != 0 && pid == super::tracker::window_pid(host)).then_some(host)
}

pub fn owns_window(target: HWND) -> bool {
    owned_host(target).is_some()
}

/// A direct Dock action for one of our own windows, not a command to an
/// arbitrary HWND. The Finder checks the target in its local window map again.
pub fn dock_move(target: HWND, dir: Dir, anchor: Option<Anchor>, below: Option<HWND>) -> bool {
    let Some(host) = owned_host(target) else { return false };
    let verb = if dir == Dir::Minimize { "min" } else { "show" };
    let payload = format!("{}\0{verb}\0{}", super::util::hwnd_to_isize(target), anchor.map(Anchor::arg).unwrap_or_default());
    let activate = dir == Dir::Restore;
    if let Some(dock) = below {
        let with_dock = format!("{payload}\0{}", super::util::hwnd_to_isize(dock));
        match send_reply(host, MOVE_TAG, &with_dock, 60, activate) {
            Some(true) => return true,
            // After a shell update, an already running older Finder can
            // reject the extra spatial hint. Keep its old control path, but
            // never enqueue another command merely because it timed out.
            Some(false) if anchor.is_some() => {}
            _ => return false,
        }
    }
    send(host, MOVE_TAG, &payload, 60, activate)
}

#[cfg(test)]
pub(super) fn sample_dock_anchor(target: HWND) -> Option<Anchor> {
    owned_host(target)?;
    let geo = motion::Geometry::measure(target)?;
    Some(motion::sample_anchor(geo.monitor, window::scale_of(target)))
}

#[cfg(test)]
pub(super) fn sample_dock_cover(target: HWND, anchor: Anchor, below: HWND) -> bool {
    owned_host(target).is_some()
        && motion::Geometry::measure(target)
            .is_some_and(|g| g.cover(anchor, Some(below), window::scale_of(target)).is_some())
}

/// What the shell would hand to Explorer, as (folder, item to select) when
/// we can show it; None leaves it to Explorer.
pub fn route(target: &str, args: &str) -> Option<(Option<String>, Option<String>)> {
    use crate::files_logic::Route;
    match crate::files_logic::route(target, args)? {
        Route::Home => Some((None, None)),
        Route::Select { dir, name } => Some((Some(dir), Some(name))),
        // A file path goes to its program: only folders are ours.
        Route::Folder(p) => is_folder(&p).then_some((Some(p), None)),
    }
}

fn is_folder(p: &str) -> bool {
    std::path::Path::new(p).is_dir()
}

