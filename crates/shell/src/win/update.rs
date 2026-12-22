//! Self-update from GitHub releases.
//!
//! A background thread asks the GitHub API for releases (after 60 s, then every
//! 6 h), downloads `macrust.exe` of a newer one into
//! `%LOCALAPPDATA%\macRust\update` and checks it against the published SHA-256.
//! The swap itself (`swap`) runs from the logo menu or, with `auto_update`, at
//! the next start before any UI exists. Windows lets a running exe be renamed,
//! so the current file becomes `macrust.old.exe`, the new one takes its path,
//! and the new process is started once this one has left.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use windows::Win32::Foundation::HWND;
use windows::Win32::Security::Cryptography::{
    BCRYPT_ALG_HANDLE, BCRYPT_HASH_HANDLE, BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS, BCRYPT_SHA256_ALGORITHM, BCryptCloseAlgorithmProvider,
    BCryptCreateHash, BCryptDestroyHash, BCryptFinishHash, BCryptHashData, BCryptOpenAlgorithmProvider,
};
use windows::Win32::UI::Shell::FOLDERID_LocalAppData;
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
use windows::core::PCWSTR;

use super::net;
use super::util::{data_dir, hwnd_from_isize, hwnd_to_isize, known_folder, log};
use crate::update_logic::{self as logic, Probation, Release, StartAction, Version, allowed_url};

const RELEASES_URL: &str = "https://api.github.com/repos/trifonovsdev/macRust/releases?per_page=10";
const USER_AGENT: &str = "macRust-updater";
const FIRST_CHECK: Duration = Duration::from_secs(60);
const CHECK_EVERY: Duration = Duration::from_secs(6 * 3600);
const RETRY_AFTER_FAILURE: Duration = Duration::from_secs(30 * 60);
const MAX_JSON: u64 = 2 << 20;
const MAX_EXE: u64 = 256 << 20;
const MAX_SHA: u64 = 4 << 10;
const DOWNLOAD_DEADLINE: Duration = Duration::from_secs(15 * 60);

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    Idle,
    Checking,
    Downloading(String),
    UpToDate,
    Failed,
}

#[derive(Clone, Debug)]
pub struct Ready {
    pub version: Version,
    pub path: PathBuf,
}

struct Shared {
    status: Status,
    ready: Option<Ready>,
}

static SHARED: Mutex<Shared> = Mutex::new(Shared { status: Status::Idle, ready: None });
static CHECK_NOW: OnceLock<mpsc::Sender<()>> = OnceLock::new();
/// Exe to start once this process has finished its normal shutdown.
static RELAUNCH: Mutex<Option<(PathBuf, String)>> = Mutex::new(None);

pub fn current_version() -> Version {
    Version::parse(env!("CARGO_PKG_VERSION")).unwrap_or(Version { core: [0, 0, 0], pre: None })
}

pub fn status() -> Status {
    SHARED.lock().map(|s| s.status.clone()).unwrap_or(Status::Idle)
}

/// Version string of a downloaded, not yet installed update.
pub fn ready_version() -> Option<String> {
    SHARED.lock().ok().and_then(|s| s.ready.as_ref().map(|r| r.version.to_string()))
}

fn set_status(s: Status) {
    if let Ok(mut g) = SHARED.lock() {
        g.status = s;
    }
}

fn update_dir() -> Option<PathBuf> {
    let dir = known_folder(&FOLDERID_LocalAppData)?.join("macRust").join("update");
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir)
}

// ---------------------------------------------------------------------------
// Background thread

pub fn start(notify: HWND, msg: u32) {
    if let Some(r) = find_ready(&current_version()) {
        log(format!("update: {} was already downloaded", logic::update_file_name(&r.version)));
        if let Ok(mut g) = SHARED.lock() {
            g.ready = Some(r);
        }
    }
    let (tx, rx) = mpsc::channel();
    let _ = CHECK_NOW.set(tx);
    let h = hwnd_to_isize(notify);
    let spawned = std::thread::Builder::new().name("updater".into()).spawn(move || {
        // A panic ends update checks only; the shell carries on.
        if std::panic::catch_unwind(|| run(rx, h, msg)).is_err() {
            log("update: thread panicked");
        }
    });
    if let Err(e) = spawned {
        log(format!("update: cannot start thread: {e}"));
    }
}

/// Asks the updater thread for a check right now.
pub fn check_now() {
    if let Some(tx) = CHECK_NOW.get() {
        let _ = tx.send(());
    }
}

fn run(rx: mpsc::Receiver<()>, hwnd: isize, msg: u32) {
    let post = || unsafe {
        let _ = PostMessageW(Some(hwnd_from_isize(hwnd)), msg, Default::default(), Default::default());
    };
    let mut wait = FIRST_CHECK;
    loop {
        match rx.recv_timeout(wait) {
            Ok(()) => log("update: manual check"),
            Err(RecvTimeoutError::Timeout) => log("update: scheduled check"),
            Err(RecvTimeoutError::Disconnected) => return,
        }
        while rx.try_recv().is_ok() {}
        set_status(Status::Checking);
        post();
        wait = match check_once(&post) {
            Ok(()) => CHECK_EVERY,
            Err(e) => {
                log(format!("update: check failed: {e}"));
                set_status(Status::Failed);
                RETRY_AFTER_FAILURE
            }
        };
        post();
    }
}

fn check_once(post: &dyn Fn()) -> Result<(), String> {
    let url = allowed_url(RELEASES_URL).ok_or("releases url not allowed")?;
    let mut body = Vec::new();
    http_get(&url, MAX_JSON, &mut |c| {
        body.extend_from_slice(c);
        Ok(())
    })?;
    let text = String::from_utf8(body).map_err(|_| "releases: invalid utf-8")?;
    let current = current_version();
    let Some(release) = logic::select_release(&text, &current, &skipped())? else {
        log("update: no usable release found");
        withdraw(None);
        set_status(Status::UpToDate);
        return Ok(());
    };
    withdraw(Some(&release.version));
    if release.version <= current {
        log(format!("update: latest is {}, running {current}", release.version));
        set_status(Status::UpToDate);
        return Ok(());
    }
    log(format!("update: {} is available, running {current}", release.version));
    if let Some(r) = find_ready(&current)
        && r.version == release.version
    {
        log(format!("update: {} is already downloaded", logic::update_file_name(&r.version)));
        if let Ok(mut g) = SHARED.lock() {
            g.ready = Some(r);
        }
        set_status(Status::Idle);
        return Ok(());
    }
    set_status(Status::Downloading(release.version.to_string()));
    post();
    let ready = download(&release)?;
    log(format!("update: {} downloaded and verified", logic::update_file_name(&ready.version)));
    if let Ok(mut g) = SHARED.lock() {
        g.ready = Some(ready);
    }
    set_status(Status::Idle);
    Ok(())
}

/// Deletes downloaded updates the feed no longer offers.
fn withdraw(offered: Option<&Version>) {
    let current = current_version();
    while let Some(r) = find_ready(&current).filter(|r| Some(&r.version) != offered) {
        remove_ready(&r);
        if r.path.exists() {
            log("update: cannot remove a withdrawn update");
            return;
        }
        log(format!("update: {} is no longer offered, removed", r.version));
        if let Ok(mut g) = SHARED.lock()
            && g.ready.as_ref().is_some_and(|x| x.version == r.version)
        {
            g.ready = None;
        }
    }
}

// Both files sit next to the settings, out of `tidy_update_dir`'s way.
fn probation_file() -> PathBuf {
    data_dir().join("update-probation.txt")
}

fn skipped_file() -> PathBuf {
    data_dir().join("update-skipped.txt")
}

/// Versions that did not start here, or whose file reports another version.
fn skipped() -> Vec<Version> {
    std::fs::read_to_string(skipped_file()).unwrap_or_default().lines().filter_map(Version::parse).collect()
}

fn skip(v: &Version) {
    let mut all = skipped();
    if !all.contains(v) {
        all.push(v.clone());
        let _ = std::fs::write(skipped_file(), all.iter().map(|v| format!("{v}\n")).collect::<String>());
    }
}

fn probation() -> Option<Probation> {
    Probation::parse(&std::fs::read_to_string(probation_file()).ok()?)
}

/// Mutex held, nothing shown yet. `true` when the previous version was put
/// back and started, so this process should exit.
pub fn check_probation() -> bool {
    match logic::at_start(probation(), &current_version()) {
        StartAction::Run => {}
        StartAction::Count(p) => {
            let _ = std::fs::write(probation_file(), p.to_string());
        }
        StartAction::WrongTag => {
            if let Some(p) = probation() {
                log(format!("update: the file of release {} is version {}, not offered again", p.version, current_version()));
                skip(&p.version);
            }
            let _ = std::fs::remove_file(probation_file());
        }
        StartAction::RollBack => {
            // Whatever happens next, never try twice.
            let _ = std::fs::remove_file(probation_file());
            skip(&current_version());
            match roll_back() {
                Ok(exe) => {
                    log(format!("update: {} did not start {} times, the previous version is back", current_version(), logic::MAX_STARTS));
                    return spawn_new(&exe, &current_version().to_string());
                }
                Err(e) => log(format!("update: cannot bring the previous version back: {e}")),
            }
        }
    }
    false
}

fn roll_back() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let (dir, stem) = (exe.parent().ok_or("exe has no folder")?, exe.file_stem().and_then(|s| s.to_str()).ok_or("exe has no name")?);
    let old = dir.join(format!("{stem}.old.exe"));
    if !old.is_file() {
        return Err("it is no longer there".into());
    }
    // `clean_old_files` recognises the numbered name.
    let bad = dir.join(format!("{stem}.old.{}.exe", std::process::id()));
    std::fs::rename(&exe, &bad).map_err(|e| format!("rename current exe: {e}"))?;
    if let Err(e) = std::fs::rename(&old, &exe) {
        let _ = std::fs::rename(&bad, &exe);
        return Err(format!("rename previous exe: {e}"));
    }
    Ok(exe)
}

/// This version works: a minute has passed or the user quit it normally.
pub fn confirm_healthy() {
    let _ = std::fs::remove_file(probation_file());
}

/// Downloads the exe and its checksum; the final file name appears only after
/// the hash matched, and the `.sha256` sidecar only after that.
fn download(r: &Release) -> Result<Ready, String> {
    let dir = update_dir().ok_or("no update folder")?;
    let name = logic::update_file_name(&r.version);
    let mut sha_text = Vec::new();
    http_get(&r.sha, MAX_SHA, &mut |c| {
        sha_text.extend_from_slice(c);
        Ok(())
    })?;
    let expected = logic::parse_sha256_file(&String::from_utf8_lossy(&sha_text)).ok_or("checksum file is malformed")?;
    log("update: downloading macrust.exe");

    let part = dir.join(format!("{name}.part"));
    let result = (|| -> Result<(), String> {
        let mut f = std::fs::File::create(&part).map_err(|e| format!("create {name}.part: {e}"))?;
        http_get(&r.exe, MAX_EXE, &mut |c| f.write_all(c).map_err(|e| format!("write {name}.part: {e}")))?;
        f.sync_all().map_err(|e| format!("flush {name}.part: {e}"))?;
        Ok(())
    })();
    if let Err(e) = result {
        let _ = std::fs::remove_file(&part);
        return Err(e);
    }
    let actual = sha256_file(&part);
    let header_ok = std::fs::File::open(&part).and_then(|mut f| {
        let mut mz = [0u8; 2];
        f.read_exact(&mut mz).map(|_| mz == *b"MZ")
    });
    match (actual, header_ok) {
        (Ok(a), Ok(true)) if a == expected => {}
        (Ok(a), _) if a != expected => {
            let _ = std::fs::remove_file(&part);
            return Err("checksum mismatch, download discarded".into());
        }
        _ => {
            let _ = std::fs::remove_file(&part);
            return Err("downloaded file is not a valid executable".into());
        }
    }
    let final_path = dir.join(&name);
    std::fs::rename(&part, &final_path).map_err(|e| format!("rename {name}.part: {e}"))?;
    std::fs::write(sidecar(&final_path), format!("{expected}  {}\n", logic::EXE_ASSET)).map_err(|e| format!("write {name}.sha256: {e}"))?;
    Ok(Ready { version: r.version.clone(), path: final_path })
}

fn sidecar(exe: &Path) -> PathBuf {
    let mut s = exe.as_os_str().to_os_string();
    s.push(".sha256");
    PathBuf::from(s)
}

/// The newest downloaded update that is newer than `current` and has its checksum file.
fn find_ready(current: &Version) -> Option<Ready> {
    let dir = update_dir()?;
    let mut best: Option<Ready> = None;
    let skip = skipped();
    for e in std::fs::read_dir(&dir).ok()?.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let Some(version) = logic::parse_update_file_name(&name) else { continue };
        let path = e.path();
        if version <= *current || skip.contains(&version) || !logic::on_channel(current, &version) || !sidecar(&path).is_file() || best.as_ref().is_some_and(|b| b.version >= version) {
            continue;
        }
        best = Some(Ready { version, path });
    }
    best
}

/// Deletes everything in the update folder except a pending newer update.
fn tidy_update_dir() {
    let (Some(dir), keep) = (update_dir(), find_ready(&current_version())) else { return };
    let keep_name = keep.map(|r| logic::update_file_name(&r.version));
    let Ok(rd) = std::fs::read_dir(&dir) else { return };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let kept = keep_name.as_deref().is_some_and(|k| name == k || name == format!("{k}.sha256"));
        if !kept && e.path().is_file() && std::fs::remove_file(e.path()).is_ok() {
            log(format!("update: removed {name}"));
        }
    }
}

// ---------------------------------------------------------------------------
// Swap and restart

fn remove_ready(r: &Ready) {
    let _ = std::fs::remove_file(&r.path);
    let _ = std::fs::remove_file(sidecar(&r.path));
}

/// Replaces the running exe by the downloaded one. On success the exe path to
/// start is returned; on failure the installed files are as they were.
fn swap(exe: &Path, ready: &Ready) -> Result<(), String> {
    let dir = exe.parent().ok_or("exe has no folder")?;
    let stem = exe.file_stem().and_then(|s| s.to_str()).ok_or("exe has no name")?;
    // Program Files and similar: renaming there needs rights we do not have.
    let probe = dir.join(format!("{stem}.write-test"));
    std::fs::write(&probe, b"").map_err(|e| format!("folder is not writable: {e}"))?;
    let _ = std::fs::remove_file(&probe);

    let expected = std::fs::read_to_string(sidecar(&ready.path))
        .ok()
        .and_then(|t| logic::parse_sha256_file(&t))
        .ok_or("checksum file is missing or malformed")?;
    // Same volume as the target, so the final step is an atomic rename.
    let staged = dir.join(format!("{stem}.new.exe"));
    let _ = std::fs::remove_file(&staged);
    std::fs::copy(&ready.path, &staged).map_err(|e| format!("copy update: {e}"))?;
    let result = (|| {
        if sha256_file(&staged)? != expected {
            remove_ready(ready);
            return Err("update file does not match its checksum, discarded".to_string());
        }
        let old = free_old_path(dir, stem);
        std::fs::rename(exe, &old).map_err(|e| format!("rename current exe: {e}"))?;
        log("update: current exe renamed to the old name");
        if let Err(e) = std::fs::rename(&staged, exe) {
            let back = std::fs::rename(&old, exe);
            return Err(format!("move new exe into place: {e}; rollback {}", if back.is_ok() { "ok" } else { "FAILED" }));
        }
        let _ = std::fs::write(probation_file(), Probation { version: ready.version.clone(), starts: 0 }.to_string());
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&staged);
    }
    result
}

/// `<stem>.old.exe`, or a numbered name when a locked leftover blocks it.
fn free_old_path(dir: &Path, stem: &str) -> PathBuf {
    let plain = dir.join(format!("{stem}.old.exe"));
    if !plain.exists() || std::fs::remove_file(&plain).is_ok() {
        return plain;
    }
    dir.join(format!("{stem}.old.{}.exe", std::process::id()))
}

/// Menu action: swaps in the downloaded update and queues the restart. The
/// caller then quits through the normal path; `relaunch_if_pending` starts
/// the new exe afterwards.
pub fn install_ready() -> Result<(), String> {
    let ready = SHARED.lock().ok().and_then(|s| s.ready.clone()).ok_or("no update is ready")?;
    let exe = std::env::current_exe().map_err(|e| format!("current exe: {e}"))?;
    log(format!("update: installing {}", logic::update_file_name(&ready.version)));
    swap(&exe, &ready)?;
    remove_ready(&ready);
    let from = current_version().to_string();
    if let Ok(mut g) = RELAUNCH.lock() {
        *g = Some((exe, from));
    }
    if let Ok(mut g) = SHARED.lock() {
        g.ready = None;
    }
    Ok(())
}

/// Start of the process, mutex held, nothing shown yet: installs a downloaded
/// update and starts it. `true` when this process should exit.
pub fn apply_at_startup() -> bool {
    let Some(ready) = find_ready(&current_version()) else { return false };
    let Ok(exe) = std::env::current_exe() else { return false };
    log(format!("update: applying {} at start", logic::update_file_name(&ready.version)));
    if let Err(e) = swap(&exe, &ready) {
        log(format!("update: not applied: {e}"));
        return false;
    }
    remove_ready(&ready);
    spawn_new(&exe, &current_version().to_string())
}

/// Called after the shell shut down cleanly (taskbar restored).
pub fn relaunch_if_pending() {
    let pending = RELAUNCH.lock().ok().and_then(|mut g| g.take());
    if let Some((exe, from)) = pending {
        spawn_new(&exe, &from);
    }
}

fn spawn_new(exe: &Path, from: &str) -> bool {
    // The new process waits for the single-instance mutex, which this one
    // releases by exiting.
    match std::process::Command::new(exe).arg("--updated-from").arg(from).spawn() {
        Ok(_) => {
            log("update: new version started");
            true
        }
        Err(e) => {
            log(format!("update: cannot start the new version: {e}"));
            false
        }
    }
}

/// Removes leftovers of earlier updates once this version has run for a
/// minute: until then the old exe is what `check_probation` falls back to. It
/// can also stay locked for a moment (the watchdog copy of it exits only
/// after its parent), so retry.
pub fn cleanup_later() {
    let _ = std::thread::Builder::new().name("update-cleanup".into()).spawn(|| {
        for delay in [60u64, 5, 30, 300] {
            std::thread::sleep(Duration::from_secs(delay));
            confirm_healthy();
            if clean_old_files() {
                break;
            }
        }
        tidy_update_dir();
    });
}

/// `true` when nothing is left.
fn clean_old_files() -> bool {
    let Ok(exe) = std::env::current_exe() else { return true };
    let (Some(dir), Some(stem)) = (exe.parent(), exe.file_stem().and_then(|s| s.to_str())) else { return true };
    let Ok(rd) = std::fs::read_dir(dir) else { return true };
    let mut left = false;
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let stale = name == format!("{stem}.new.exe")
            || name == format!("{stem}.old.exe")
            || name
                .strip_prefix(&format!("{stem}.old."))
                .and_then(|r| r.strip_suffix(".exe"))
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
        if !stale || e.path() == exe {
            continue;
        }
        match std::fs::remove_file(e.path()) {
            Ok(()) => log(format!("update: removed {name}")),
            Err(err) => {
                log(format!("update: cannot remove {name} yet: {err}"));
                left = true;
            }
        }
    }
    !left
}

// ---------------------------------------------------------------------------
// SHA-256 through CNG

fn sha256_file(path: &Path) -> Result<String, String> {
    let mut f = std::fs::File::open(path).map_err(|e| format!("open for hashing: {e}"))?;
    unsafe {
        let mut alg = BCRYPT_ALG_HANDLE::default();
        BCryptOpenAlgorithmProvider(&mut alg, BCRYPT_SHA256_ALGORITHM, PCWSTR::null(), BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS(0))
            .ok()
            .map_err(|e| format!("sha256 provider: {e}"))?;
        let mut hash = BCRYPT_HASH_HANDLE::default();
        let r = (|| {
            BCryptCreateHash(alg, &mut hash, None, None, 0).ok().map_err(|e| format!("sha256 create: {e}"))?;
            let mut buf = vec![0u8; 64 * 1024];
            let step = (|| loop {
                let n = f.read(&mut buf).map_err(|e| format!("read for hashing: {e}"))?;
                if n == 0 {
                    return Ok(());
                }
                BCryptHashData(hash, &buf[..n], 0).ok().map_err(|e| format!("sha256 update: {e}"))?;
            })();
            let mut out = [0u8; 32];
            let fin = step.and_then(|()| BCryptFinishHash(hash, &mut out, 0).ok().map_err(|e| format!("sha256 finish: {e}")));
            let _ = BCryptDestroyHash(hash);
            fin.map(|()| logic::hex(&out))
        })();
        let _ = BCryptCloseAlgorithmProvider(alg, 0);
        r
    }
}

// ---------------------------------------------------------------------------
// HTTPS

const FETCH: net::Fetch = net::Fetch {
    hosts: &logic::ALLOWED_HOSTS,
    agent: USER_AGENT,
    headers: "Accept: application/vnd.github+json, application/octet-stream\r\nX-GitHub-Api-Version: 2022-11-28",
    deadline: DOWNLOAD_DEADLINE,
    tag: "update",
};

fn http_get(url: &logic::Url, max: u64, sink: &mut dyn FnMut(&[u8]) -> Result<(), String>) -> Result<(), String> {
    net::get(&FETCH, url, max, sink)
}

#[cfg(test)]
#[path = "../../tests/windows_search.rs"]
mod release_search;

#[cfg(test)]
mod windows_release_check {
    use super::*;
    use std::process::{Child, Command, ExitStatus, Stdio};
    use std::time::Instant;
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, GetWindowThreadProcessId, IsWindowVisible, WM_CLOSE};
    use windows::core::{HSTRING, w};

    struct Process(Child);

    impl Process {
        fn wait_for_exit(&mut self) -> ExitStatus {
            wait_until(|| self.0.try_wait().expect("test process status"))
        }
    }

    impl Drop for Process {
        fn drop(&mut self) {
            // Only a process we created in the disposable CI directory.
            if self.0.try_wait().ok().flatten().is_none() {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
    }

    #[track_caller]
    fn wait_until<T>(mut probe: impl FnMut() -> Option<T>) -> T {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            if let Some(result) = probe() {
                return result;
            }
            assert!(Instant::now() < deadline, "timed out waiting for release smoke");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn wait_for_stable<T: PartialEq>(mut probe: impl FnMut() -> Option<T>) -> Option<T> {
        let deadline = Instant::now() + Duration::from_secs(8);
        let mut previous = None;
        let mut since = Instant::now();
        while Instant::now() < deadline {
            let current = probe();
            if current != previous {
                previous = current;
                since = Instant::now();
            } else if previous.is_some() && since.elapsed() >= Duration::from_millis(325) {
                return previous;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        None
    }

    /// The caller already checked that this is a fresh CI runner. Send
    /// documented UI messages to the fixture we spawned, never to the
    /// actual shell, a desktop overlay or any unrelated process.
    fn exercise_finder_client(hwnd: windows::Win32::Foundation::HWND, pid: u32) {
        use macrust_ui::files::layout::{View, ROW_H, frame, row_y};
        use macrust_ui::files::view::vk;
        use windows::Win32::Foundation::RECT;
        use windows::Win32::UI::HiDpi::GetDpiForWindow;
        use windows::Win32::UI::WindowsAndMessaging::{
            GetClientRect, WM_KEYDOWN, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
        };

        let send = |msg: u32, wp: WPARAM, lp: LPARAM| {
            let mut actual_pid = 0;
            unsafe { GetWindowThreadProcessId(hwnd, Some(&mut actual_pid)); }
            assert_eq!(actual_pid, pid, "Finder fixture window changed owners");
            unsafe { PostMessageW(Some(hwnd), msg, wp, lp).unwrap(); }
        };
        let pause = || std::thread::sleep(Duration::from_millis(390));
        let click = |x: f32, y: f32, double: bool| {
            let pt = LPARAM((x.round() as u16 as usize | ((y.round() as u16 as usize) << 16)) as isize);
            send(WM_MOUSEMOVE, WPARAM(0), pt);
            send(WM_LBUTTONDOWN, WPARAM(1), pt);
            send(WM_LBUTTONUP, WPARAM(0), pt);
            if double {
                send(WM_LBUTTONDBLCLK, WPARAM(1), pt);
                send(WM_LBUTTONUP, WPARAM(0), pt);
            }
        };
        let mut r = RECT::default();
        unsafe { GetClientRect(hwnd, &mut r).unwrap(); }
        let s = (unsafe { GetDpiForWindow(hwnd) }.max(96) as f32) / 96.0;
        let f = frame(r.right as f32, r.bottom as f32, s, View::List, true);
        let view = f.view_seg;
        // Icons, list, columns.
        click(view.x + view.w * 0.5, view.y + view.h * 0.5, false);
        pause();
        let preview = f.preview_button;
        assert!(preview.w > 0.0, "test window too narrow for the inspector");
        click(preview.x + preview.w * 0.5, preview.y + preview.h * 0.5, false);
        pause();
        let f = f.with_preview(true);
        // Folders-first, then example.txt: use the real list selection
        // before opening Quick Look and close it using Escape.
        let row = |i| f.content.y + row_y(i, s) + ROW_H * s * 0.5;
        let x = f.content.x + 42.0 * s;
        click(x, row(1), false);
        send(WM_KEYDOWN, WPARAM(vk::SPACE as usize), LPARAM(0));
        pause();
        send(WM_KEYDOWN, WPARAM(vk::ESCAPE as usize), LPARAM(0));
        pause();
        click(x, row(0), true);
        wait_until(|| {
            let title = HSTRING::from("Finder motion subfolder");
            (unsafe { FindWindowW(w!("macRust.Files"), &title) }.ok() == Some(hwnd)).then_some(())
        });
        pause();
    }

    /// Runs on the same disposable hosted runner as the real Finder smoke.
    /// No Windows preference is changed to force an animation.
    fn exercise_maximized_finder(hwnd: windows::Win32::Foundation::HWND, pid: u32) -> bool {
        use super::super::{files, winops};
        use macrust_ui::genie::Dir;
        use windows::Win32::Foundation::{COLORREF, HWND, LRESULT, RECT};
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, GetWindowPlacement, GetWindowRect,
            LWA_ALPHA, RegisterClassExW, SC_MAXIMIZE, SC_RESTORE, SWP_NOACTIVATE,
            SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SetLayeredWindowAttributes,
            SetWindowPos, WINDOWPLACEMENT, WM_SYSCOMMAND, WNDCLASSEXW,
            WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
        };

        // A transparent, no-activate Dock surface *owned by this test*
        // verifies the below-Dock carrier route without running a shell.
        struct Dock(HWND);
        impl Drop for Dock {
            fn drop(&mut self) { unsafe { let _ = DestroyWindow(self.0); } }
        }
        let placement = || {
            let mut out = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
            unsafe { GetWindowPlacement(hwnd, &mut out).unwrap(); }
            out.rcNormalPosition
        };
        let rect = || {
            let mut r = RECT::default();
            unsafe { GetWindowRect(hwnd, &mut r).unwrap(); }
            r
        };
        let command = |cmd: u32| unsafe {
            let mut actual_pid = 0;
            GetWindowThreadProcessId(hwnd, Some(&mut actual_pid));
            assert_eq!(actual_pid, pid, "never interact with unrelated window");
            PostMessageW(Some(hwnd), WM_SYSCOMMAND, WPARAM(cmd as usize), LPARAM(0)).unwrap();
        };
        unsafe extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
            unsafe { DefWindowProcW(h, m, w, l) }
        }
        let normal = placement();
        command(SC_MAXIMIZE);
        wait_until(|| winops::is_maximized(hwnd).then_some(()));
        let max = rect();
        assert_eq!(placement(), normal, "maximizing changed the normal placement");
        let anchor = files::sample_dock_anchor(hwnd).expect("maximized sample anchor");
        let w = 3 * anchor.width;
        let h = 2 * anchor.width;
        let dock = Dock(unsafe {
            let instance = GetModuleHandleW(PCWSTR::null()).unwrap();
            let cls = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(proc),
                hInstance: instance.into(),
                lpszClassName: w!("macRustSurface"),
                ..Default::default()
            };
            assert_ne!(RegisterClassExW(&cls), 0);
            let d = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_TRANSPARENT,
                w!("macRustSurface"), w!("macRust dock"), WS_POPUP,
                anchor.center.x - w / 2, anchor.clip, w, h,
                None, None, Some(instance.into()), None,
            ).unwrap();
            SetLayeredWindowAttributes(d, COLORREF(0), 0, LWA_ALPHA).unwrap();
            SetWindowPos(d, None, 0, 0, 0, 0,
                SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_SHOWWINDOW).unwrap();
            d
        });
        let eligible = files::sample_dock_cover(hwnd, anchor, dock.0);
        assert!(files::dock_move(hwnd, Dir::Minimize, Some(anchor), Some(dock.0)));
        wait_until(|| winops::is_minimized(hwnd).then_some(()));
        // Let the minimize complete to exercise a new restore, not only
        // the faster retargeting branch.
        std::thread::sleep(Duration::from_millis(570));
        assert!(files::dock_move(hwnd, Dir::Restore, Some(anchor), Some(dock.0)));
        wait_until(|| (!winops::is_minimized(hwnd)
            && winops::is_maximized(hwnd)
            && unsafe { IsWindowVisible(hwnd) }.as_bool()).then_some(()));
        assert_eq!(rect(), max, "maximized Finder frame changed during its Dock round trip");
        assert_eq!(placement(), normal, "Dock restore lost the original normal placement");
        command(SC_RESTORE);
        wait_until(|| (!winops::is_maximized(hwnd)).then_some(()));
        assert_eq!(placement(), normal);
        println!("Verified Finder maximized -> Dock minimize -> maximized -> normal, unchanged placement, nominal warp geometry eligible={eligible}.");
        eligible
    }

    fn hosted_runner() -> PathBuf {
        let env_is = |k, v: &str| std::env::var(k).is_ok_and(|s| s == v);
        assert!(env_is("GITHUB_ACTIONS", "true") && env_is("RUNNER_ENVIRONMENT", "github-hosted")
            && env_is("RUNNER_OS", "Windows") && env_is("RUNNER_ARCH", "X64"),
            "release smoke must use a disposable GitHub-hosted Windows x64 runner");
        std::fs::canonicalize(std::env::var_os("RUNNER_TEMP").expect("runner temp")).unwrap()
    }

    fn from_runner(runner: &Path, name: &str) -> PathBuf {
        let path = std::fs::canonicalize(std::env::var_os(name).expect("release test input")).unwrap();
        assert!(path.starts_with(runner));
        path
    }

    fn exercise_media_edge(fixture: &Path, bar: HWND, dock: HWND, shell_pid: u32) {
        use super::super::{tracker, winops};
        use macrust_ui::WinRect;
        use windows::Win32::Foundation::{POINT, RECT};
        use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONULL, MONITORINFO, MonitorFromRect};
        use windows::Win32::UI::HiDpi::{
            DPI_AWARENESS_CONTEXT, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow,
            SetThreadDpiAwarenessContext,
        };
        use windows::Win32::UI::WindowsAndMessaging::{
            GA_ROOT, GWL_EXSTYLE, GWL_STYLE, GetAncestor, GetCursorPos, GetForegroundWindow, GetSystemMetrics,
            GetWindowLongPtrW, GetWindowRect, SMTO_ABORTIFHUNG, SMTO_BLOCK, SM_CXSCREEN, SM_CYSCREEN,
            SendMessageTimeoutW, SetCursorPos, SetForegroundWindow, WM_NULL, WindowFromPoint,
        };

        // DWM frame bounds are in physical pixels; GetWindowRect can be
        // virtualized. Match our shell for this test thread only.
        struct Dpi(DPI_AWARENESS_CONTEXT);
        impl Drop for Dpi {
            fn drop(&mut self) { unsafe { let _ = SetThreadDpiAwarenessContext(self.0); } }
        }
        let previous_dpi = unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        // DPI_AWARENESS_CONTEXT_UNAWARE is the valid pseudo-handle -1.
        assert!(!previous_dpi.0.is_null(), "cannot enter the runner's physical DPI context");
        let _restore_dpi = Dpi(previous_dpi);
        assert_eq!(fixture.file_name().unwrap(), "Telegram.exe");
        let pid_of = tracker::window_pid;
        let (w, h) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
        assert!(w >= 800 && h >= 600);
        assert_eq!(pid_of(dock), shell_pid);
        assert_eq!(pid_of(bar), shell_pid);
        let bounds = |hwnd| {
            let mut r = RECT::default();
            unsafe { GetWindowRect(hwnd, &mut r).ok() }.map(|_| r)
        };
        let dock_monitor = bounds(dock).and_then(|r| {
            let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            let mon = unsafe { MonitorFromRect(&r, MONITOR_DEFAULTTONULL) };
            unsafe { GetMonitorInfoW(mon, &mut info) }.as_bool().then(|| {
                let r = info.rcMonitor;
                WinRect { x: r.left, y: r.top, w: r.right - r.left, h: r.bottom - r.top }
            })
        });
        let mut before = POINT::default();
        unsafe { GetCursorPos(&mut before).unwrap(); }
        let visible = || unsafe { IsWindowVisible(dock) }.as_bool();
        let launch = |variant, title| {
            let process = Process(Command::new(fixture).arg(variant)
                .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap());
            let pid = process.0.id();
            println!("Synthetic media fixture spawned: {variant}; pid={pid}");
            let known = wait_until(|| unsafe { FindWindowW(w!("Qt683QWindowOwnDCIcon"), title).ok() }
                .filter(|&x| pid_of(x) == pid));
            let fg = || unsafe { GetForegroundWindow() == known };
            let snapshot = || {
                assert_eq!(pid_of(known), pid, "fixture owned HWND disappeared");
                let (cursor, fixture_visible, bar_visible, style, ex, dpi) = unsafe {
                    let mut pos = POINT::default();
                    let cursor = GetCursorPos(&mut pos).ok().map(|_| (pos.x, pos.y));
                    (cursor, IsWindowVisible(known).as_bool(), IsWindowVisible(bar).as_bool(),
                     GetWindowLongPtrW(known, GWL_STYLE) as u32, GetWindowLongPtrW(known, GWL_EXSTYLE) as u32,
                     GetDpiForWindow(known))
                };
                let native = dock_monitor.map(|m| winops::probe_media_fixture(known, m, shell_pid));
                let foreground = unsafe { GetForegroundWindow() };
                let own_foreground = foreground == known;
                let shell_foreground = pid_of(foreground) == shell_pid;
                format!("fixture={known:?} pid={pid} own_foreground={own_foreground} shell_foreground={shell_foreground} \
                    fixture_visible={fixture_visible} hwnd_rect={:?} dwm_frame={:?} style={style:#x} ex={ex:#x} \
                    dpi={dpi} primary_metrics={w}x{h} dock_monitor={dock_monitor:?} dock_rect={:?} \
                    native_cover_and_viewer={native:?} cursor={cursor:?} dock_visible={} bar_visible={bar_visible}",
                    bounds(known), winops::frame_rect(known), bounds(dock), visible())
            };
            // Only request activation of our own synthetic HWND. Retain the
            // same hide assertion, and require it under confirmed foreground
            // instead of after an unrelated window might have taken focus.
            let activate_requested = unsafe { SetForegroundWindow(known) }.as_bool();
            let at_launch = snapshot();
            println!("Synthetic media immediately after activation: requested={activate_requested} {at_launch}");
            assert!(wait_for_stable(|| fg().then_some(())).is_some(),
                "Synthetic media never retained foreground: begin: {at_launch}; end: {}", snapshot());
            let at_stable = snapshot();
            println!("Synthetic media after sustained foreground: {at_stable}");
            let deadline = Instant::now() + Duration::from_secs(15);
            let (mut foreground_samples, mut total_samples) = (0, 0);
            loop {
                total_samples += 1;
                if fg() {
                    foreground_samples += 1;
                    if !visible() && fg() { break; }
                }
                if Instant::now() >= deadline {
                    assert_eq!(pid_of(bar), shell_pid, "shell bar HWND disappeared");
                    let responsive = unsafe {
                        SendMessageTimeoutW(bar, WM_NULL, WPARAM(0), LPARAM(0), SMTO_BLOCK | SMTO_ABORTIFHUNG, 350, None).0 != 0
                    };
                    panic!("Synthetic media Dock never hid under foreground: foreground_samples={foreground_samples}/{total_samples} \
                        bar_responsive={responsive}; stable: {at_stable}; end: {}", snapshot());
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            println!("Synthetic fixture has foreground and ordinary fullscreen suppression: {variant}; {}", snapshot());
            (process, known)
        };
        let move_pointer = |fg, x, y| {
            assert_eq!(unsafe { GetForegroundWindow() }, fg, "lost fixture foreground");
            unsafe { SetCursorPos(x, y).unwrap(); }
        };
        let end = |mut process: Process, fg| {
            assert_eq!(pid_of(fg), process.0.id());
            unsafe { PostMessageW(Some(fg), WM_CLOSE, WPARAM(0), LPARAM(0)).unwrap(); }
            assert!(process.wait_for_exit().success());
            wait_until(|| visible().then_some(()));
        };

        let (process, fg) = launch("viewer", w!("Media viewer"));
        move_pointer(fg, w / 2, h / 2);
        // No reveal in ordinary playback/control movement.
        std::thread::sleep(Duration::from_millis(400));
        assert!(!visible());
        move_pointer(fg, w / 2, h - 1);
        let dock_rect = wait_until(|| {
            if !visible() { return None; }
            let mut r = RECT::default();
            unsafe { GetWindowRect(dock, &mut r).unwrap(); }
            (r.top > 32 && r.bottom <= h - 240).then_some(r)
        });
        println!("The Dock surface became visible and lifted: {dock_rect:?}");
        let hit = |x, y| unsafe { GetAncestor(WindowFromPoint(POINT { x, y }), GA_ROOT) };
        let dock_point = (dock_rect.left + (dock_rect.right - dock_rect.left) / 2, dock_rect.bottom - 20);
        move_pointer(fg, dock_point.0, dock_point.1);
        wait_until(|| (hit(dock_point.0, dock_point.1) == dock).then_some(()));
        assert_eq!(hit(w / 2, h - 65), fg, "lifted Dock blocks the lower controller band");
        assert_eq!(unsafe { GetForegroundWindow() }, fg);
        move_pointer(fg, 5, h / 2);
        wait_until(|| (!visible()).then_some(()));
        end(process, fg);

        let (process, fg) = launch("plain", w!("Other fullscreen fixture"));
        move_pointer(fg, w / 2, h / 2);
        std::thread::sleep(Duration::from_millis(160));
        move_pointer(fg, w / 2, h - 1);
        for _ in 0..15 {
            std::thread::sleep(Duration::from_millis(40));
            assert!(!visible(), "real fullscreen must not gain the Telegram affordance");
        }
        move_pointer(fg, before.x, before.y);
        end(process, fg);
        println!("Synthetic hosted media-edge interaction: hidden at rest, deliberately revealed above controls without focus loss, closed on leave, other fullscreen unchanged.");
    }

    #[test]
    #[ignore = "a pinned public macRust binary starting and updating on a disposable GitHub-hosted Windows VM"]
    fn windows_legacy_entry_point() {
        windows_legacy_smoke(false);
    }

    #[test]
    #[ignore = "strict synthetic media-edge exercise, separately reported on a disposable GitHub-hosted Windows VM"]
    fn windows_legacy_media_edge() {
        windows_legacy_smoke(true);
    }

    fn windows_legacy_smoke(media_edge: bool) {
        use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, RECT, WAIT_OBJECT_0};
        use windows::Win32::System::Threading::{
            GetExitCodeProcess, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
            PROCESS_SYNCHRONIZE, QueryFullProcessImageNameW, WaitForSingleObject,
        };
        use windows::Win32::UI::HiDpi::GetDpiForWindow;
        use windows::Win32::UI::WindowsAndMessaging::{
            GetClientRect, GetForegroundWindow, GetWindowRect, SMTO_ABORTIFHUNG, SMTO_BLOCK,
            SendMessageTimeoutW, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_NULL,
        };
        use windows::core::PWSTR;

        struct Handle(HANDLE);
        impl Drop for Handle {
            fn drop(&mut self) { unsafe { let _ = CloseHandle(self.0); } }
        }

        let runner = hosted_runner();
        let candidate = from_runner(&runner, "MACRUST_CI_CANDIDATE");
        let old_release = from_runner(&runner, "MACRUST_CI_LEGACY_RELEASE");
        let version = current_version();
        let old_text = std::env::var("MACRUST_CI_LEGACY_VERSION").unwrap_or_else(|_| "0.8.2".into());
        if media_edge {
            assert_eq!(old_text, "0.8.3-test.4", "use the pinned test.4 release for the media-edge exercise");
        }
        let hash = match old_text.as_str() {
            "0.8.2" => "b6550ecdcf0ab869336bb536414018ad87731118e20ee209509617229c61e1e5",
            "0.8.3-test.2" => "af404e76d00328c4b4a416a09263910909202be669b78805ee52a66252a15bfa",
            "0.8.3-test.3" => "3b353cd0743b6961ab708ec879e5a2f0e1f0486e40e1af72673f2f5195524bb5",
            "0.8.3-test.4" => "54d9b1574811e8d61e99c8bdb591cca6cfc7e0ebe8c3cf86c34b17d1e0d953f6",
            "0.8.3-test.5" => "a885950eed2b5d747d55f2da79aeae381c8d6ce5aeb40b477a7fbad4975c0bbe",
            "0.9.0" => "d1b1244a2f9237db9add7b1306f526242d450cc94387b600fbfa1f25413bf1af",
            _ => panic!("unexpected source release: {old_text}"),
        };
        let old = Version::parse(&old_text).unwrap();
        assert!(old < version);
        assert_eq!(sha256_file(&old_release).unwrap(), hash);
        let checksum = logic::parse_sha256_file(&std::fs::read_to_string(sidecar(&candidate)).unwrap()).unwrap();
        assert_eq!(sha256_file(&candidate).unwrap(), checksum);
        assert_eq!(candidate.file_name().unwrap(), logic::EXE_ASSET);

        // These files belong only to the clean CI VM; never overwrite a
        // pre-existing profile. Keep the runner's taskbar, tray and motion
        // settings alone. The real shell still creates its own menu and Dock.
        let data = super::super::util::data_dir();
        assert!(!data.join("workarea-forced.txt").exists()
            && !data.join("taskbar-state.txt").exists() && !data.join("min-animation-off.txt").exists());
        let opts = b"version = 7\nhide_taskbar = false\nreserve_dock_space = false\ntray_icons = false\nbanners = false\nauto_update = true\nwindow_opening = true\nfile_manager = macrust\n";
        let settings_path = data.join("settings.txt");
        std::fs::OpenOptions::new().create_new(true).write(true).open(&settings_path).unwrap()
            .write_all(opts).unwrap();
        let motion = (
            super::super::native_anim::spi_min_animate(),
            super::super::system::animation_effects_enabled(),
        );
        let taskbar = || unsafe { FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()).ok() }
            .map(|w| unsafe { IsWindowVisible(w) }.as_bool());
        let taskbar_before = taskbar();
        let stage = update_dir().unwrap();
        assert!(std::fs::read_dir(&stage).unwrap().next().is_none(), "expected a clean runner, not an installed profile");
        let ready = stage.join(logic::update_file_name(&version));
        std::fs::copy(&candidate, &ready).unwrap();
        std::fs::write(sidecar(&ready), format!("{checksum}  macrust.exe\n")).unwrap();

        let dir = runner.join(format!("legacy-entry-point-{}", std::process::id()));
        std::fs::create_dir(&dir).expect("fresh CI installation directory");
        let installed = dir.join(logic::EXE_ASSET);
        std::fs::copy(old_release, &installed).unwrap();
        let installed = std::fs::canonicalize(installed).unwrap();

        // Run the unmodified, pinned public binary as the user normally
        // does. Its legitimate startup updater uses our verified test
        // payload and restarts the just-installed candidate. No alternate
        // update server, interception or change to verification rules.
        // A relaunched GUI process may inherit these handles. In the failure
        // path it must not keep the Actions log pipe open after a failed test.
        let mut legacy = Process(Command::new(&installed)
            .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap());
        let prior_pid = legacy.0.id();
        wait_until(|| {
            if sha256_file(&installed).is_ok_and(|s| s == checksum) {
                Some(())
            } else {
                assert!(legacy.0.try_wait().unwrap().is_none(), "v{old_text} exited without replacing its installed file");
                None
            }
        });
        assert!(legacy.wait_for_exit().success());
        let log_path = data.join("log.txt");
        let updated = format!("updated from {old_text} to {version}");
        let starting = format!("starting {version}");
        let logs = wait_until(|| std::fs::read_to_string(&log_path).ok().filter(|s| {
            s.contains(&updated) && s.contains(&starting) && s.lines().any(|l| l.ends_with(" started"))
        }));
        assert!(logs.contains(&format!("update: applying macrust-{version}.exe at start")));

        let visible = |title| unsafe { FindWindowW(w!("macRustSurface"), title).ok() }
            .filter(|&w| unsafe { IsWindowVisible(w) }.as_bool());
        let pid_of = |hwnd| {
            let mut pid = 0;
            unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)); }
            pid
        };
        let (bar, pid, h) = wait_until(|| {
            let bar = visible(w!("macRust menu bar"))?;
            let dock = visible(w!("macRust dock"))?;
            let pid = pid_of(bar);
            if pid == 0 || pid == prior_pid || pid_of(dock) != pid { return None; }
            let h = Handle(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE, false, pid).ok()? });
            let mut name = vec![0u16; 32768];
            let mut n = name.len() as u32;
            unsafe { QueryFullProcessImageNameW(h.0, PROCESS_NAME_WIN32, PWSTR(name.as_mut_ptr()), &mut n).ok()?; }
            let identity = std::path::PathBuf::from(String::from_utf16_lossy(&name[..n as usize]));
            (std::fs::canonicalize(identity).ok()? == installed).then_some((bar, pid, h))
        });
        assert_eq!(sha256_file(&installed).unwrap(), checksum);
        assert_eq!(taskbar(), taskbar_before, "shell must not hide this test VM's taskbar");
        println!("Official {old_text} performed its actual startup update and relaunched {version}; visible menu bar and Dock belong to the exact installed candidate.");
        super::release_search::exercise_search(pid);
        println!("The relaunched candidate from {old_text} handled the Search hotkey, query, repeated toggles, Escape, and focus.");
        // The separate media leg must report every original assertion. On
        // failure, first close our exact shell through real Quit to avoid
        // leaving an orphan holding the runner open, then rethrow the failure.
        let media_result = media_edge.then(|| std::panic::catch_unwind(|| {
            // Search's HWND can become hidden before Windows completes the
            // resulting foreground hand-off. Don't measure that transition
            // as part of the independent viewer test.
            let search = unsafe { FindWindowW(w!("macRustSurface"), w!("macRust search")).unwrap() };
            assert_eq!(pid_of(search), pid);
            assert!(wait_for_stable(|| {
                let fg = unsafe { GetForegroundWindow() };
                (!unsafe { IsWindowVisible(search) }.as_bool() && fg != search).then_some(fg)
            }).is_some(), "Search did not relinquish focus before the independent media fixture");
            let fixture = from_runner(&runner, "MACRUST_CI_MEDIA_EDGE_FIXTURE");
            let dock = visible(w!("macRust dock")).expect("candidate Dock visible before the media fixture");
            exercise_media_edge(&fixture, bar, dock, pid);
        }));

        let click = |hwnd: HWND, x: i32, y: i32| {
            assert_eq!(pid_of(hwnd), pid, "never interact with unrelated window");
            let pt = LPARAM((x as u16 as usize | ((y as u16 as usize) << 16)) as isize);
            unsafe {
                PostMessageW(Some(hwnd), WM_MOUSEMOVE, WPARAM(0), pt).unwrap();
                PostMessageW(Some(hwnd), WM_LBUTTONDOWN, WPARAM(1), pt).unwrap();
                PostMessageW(Some(hwnd), WM_LBUTTONUP, WPARAM(0), pt).unwrap();
            }
        };
        let find = |title| unsafe { FindWindowW(w!("macRustSurface"), title).ok() }
            .filter(|&hwnd| pid_of(hwnd) == pid);
        let search = find(w!("macRust search")).expect("candidate Search HWND");
        let popup = find(w!("macRust menu")).expect("candidate menu HWND");
        let shown = |hwnd| unsafe { IsWindowVisible(hwnd).as_bool() };
        let latest_log = || std::fs::read_to_string(&log_path).unwrap_or_default();
        let state = || {
            let fg = unsafe { GetForegroundWindow() };
            // A ping to this verified fixture only, with a bounded wait. A
            // responsive shell with a lost menu is distinct from a hung Quit.
            let responsive = pid_of(bar) == pid && unsafe {
                SendMessageTimeoutW(bar, WM_NULL, WPARAM(0), LPARAM(0), SMTO_BLOCK | SMTO_ABORTIFHUNG, 350, None).0 != 0
            };
            let mut exit_code = u32::MAX;
            let _ = unsafe { GetExitCodeProcess(h.0, &mut exit_code) };
            let log = latest_log();
            let stopped = log.rsplit_once(updated.as_str())
                .is_some_and(|(_, section)| section.lines().any(|line| line.ends_with(" stopped")));
            format!("pid={pid}, foreground={fg:?} owner={}, bar_visible={}, menu_visible={}, Search_visible={}, bar_responsive={responsive}, exit_code={exit_code}, this_run_stopped={stopped}",
                pid_of(fg), shown(bar), shown(popup), shown(search))
        };

        // ShowWindow can make Search invisible before the asynchronous
        // foreground notification reaches the shell. Do not start the next
        // gesture until the Search HWND is closed and foreground is stable.
        let foreground = wait_for_stable(|| {
            let fg = unsafe { GetForegroundWindow() };
            (!shown(search) && !shown(popup) && fg != search && shown(bar)).then_some(fg)
        }).unwrap_or_else(|| panic!("Search-to-menu fixture did not settle: {}", state()));

        let mut r = RECT::default();
        unsafe { GetClientRect(bar, &mut r).unwrap(); }
        let scale = (unsafe { GetDpiForWindow(bar) }.max(96) as f32) / 96.0;
        click(bar, (10.0 * scale).round() as i32, r.bottom / 2);
        // A popup can still be WS_VISIBLE while fading out and no longer
        // accepting clicks. Require an unchanged, visible menu for longer
        // than its fade, at the same foreground and on the owned HWND.
        let (_, client) = wait_for_stable(|| {
            if pid_of(popup) != pid || !shown(popup) || unsafe { GetForegroundWindow() } != foreground {
                return None;
            }
            let mut frame = RECT::default();
            let mut client = RECT::default();
            unsafe { GetWindowRect(popup, &mut frame).ok()?; GetClientRect(popup, &mut client).ok()?; }
            (client.right > 0 && client.bottom > 0).then_some((frame, client))
        }).unwrap_or_else(|| panic!("logo menu did not stay ready for Quit: {}", state()));

        // Last row center: 34pt shadow margin, 5pt padding, 11pt half row.
        let scale = (unsafe { GetDpiForWindow(popup) }.max(96) as f32) / 96.0;
        let delta = (macrust_ui::menu::MARGIN_BOTTOM + 16.0) * scale;
        let (x, y) = (client.right / 2, client.bottom - delta.round() as i32);
        assert!(y > 0 && y < client.bottom);
        println!("Clicking the actual Quit menu row on the settled popup at ({x}, {y}), dpi-scale={scale}: {}", state());
        click(popup, x, y);
        let exited = unsafe { WaitForSingleObject(h.0, 15_000) };
        assert_eq!(exited, WAIT_OBJECT_0, "shell did not quit through its own menu: {}", state());
        let mut code = u32::MAX;
        unsafe { GetExitCodeProcess(h.0, &mut code).unwrap(); }
        assert_eq!(code, 0);
        assert_eq!(taskbar(), taskbar_before);
        assert_eq!(motion, (super::super::native_anim::spi_min_animate(), super::super::system::animation_effects_enabled()));
        // A newer settings version rewrites the file with the new keys; every
        // value that was set must survive.
        let kept = std::fs::read_to_string(&settings_path).unwrap();
        for line in std::str::from_utf8(opts).unwrap().lines().filter(|l| !l.starts_with("version")) {
            assert!(kept.lines().any(|l| l == line), "the upgrade lost the preference {line:?}: {kept}");
        }
        assert!(!ready.exists() && !sidecar(&ready).exists());
        assert_eq!(sha256_file(&candidate).unwrap(), checksum);
        assert!(latest_log().rsplit_once(updated.as_str())
            .is_some_and(|(_, section)| section.lines().any(|line| line.ends_with(" stopped"))));
        println!("Quit through macRust's real menu after upgrade from {old_text}. Taskbar visibility, Windows motion options and macRust preferences kept.");
        // The workflow exercises more than one upgrade on this disposable
        // runner. Remove only the byte-checked settings file created here.
        std::fs::remove_file(settings_path).unwrap();
        if let Some(Err(failure)) = media_result {
            std::panic::resume_unwind(failure);
        }
    }

    #[test]
    #[ignore = "needs the release binary and safe fixture on a disposable Windows CI runner"]
    fn windows_release_candidate() {
        let runner = hosted_runner();
        let candidate = from_runner(&runner, "MACRUST_CI_CANDIDATE");
        let fixture = from_runner(&runner, "MACRUST_CI_FIXTURE");
        let candidate_version = current_version();
        let legacy_version = Version::parse("0.8.2").unwrap();
        assert!(candidate_version > legacy_version);
        assert_eq!(candidate.file_name().unwrap(), logic::EXE_ASSET);
        let checksum = logic::parse_sha256_file(&std::fs::read_to_string(sidecar(&candidate)).unwrap()).unwrap();
        assert_eq!(sha256_file(&candidate).unwrap(), checksum);
        let release = format!(r#"[{{"tag_name":"v{candidate_version}","draft":false,"prerelease":true,"assets":[
            {{"name":"macrust.exe","browser_download_url":"https://github.com/trifonovsdev/macRust/releases/download/v{candidate_version}/macrust.exe"}},
            {{"name":"macrust.exe.sha256","browser_download_url":"https://github.com/trifonovsdev/macRust/releases/download/v{candidate_version}/macrust.exe.sha256"}}
        ]}}]"#);
        assert_eq!(logic::select_release(&release, &candidate_version, &[]).unwrap().unwrap().version, candidate_version);

        let dir = runner.join(format!("macrust-upgrade-smoke-{}", std::process::id()));
        std::fs::create_dir(&dir).expect("fresh, disposable test directory");
        let installed = dir.join(logic::EXE_ASSET);
        let backup = dir.join("macrust.old.exe");
        std::fs::copy(&fixture, &installed).unwrap();
        let fixture_checksum = sha256_file(&fixture).unwrap();
        let ready = Ready { path: dir.join(logic::update_file_name(&candidate_version)), version: candidate_version };
        let stage = |sha: &str| {
            std::fs::copy(&candidate, &ready.path).unwrap();
            std::fs::write(sidecar(&ready.path), format!("{sha}  macrust.exe\r\n")).unwrap();
        };
        let mut old = Process(Command::new(&installed).arg("--hold-test-image").spawn().unwrap());
        wait_until(|| dir.join("old-running").is_file().then_some(()));

        // Exercise the existing Windows file replacement and CNG checksum,
        // while the test executable actually has its old image open.
        stage(&"0".repeat(64));
        assert!(swap(&installed, &ready).is_err());
        assert_eq!(sha256_file(&installed).unwrap(), fixture_checksum);
        assert!(!backup.exists() && !dir.join("macrust.new.exe").exists());
        stage(&checksum);
        swap(&installed, &ready).expect("real Windows file swap under running process");
        assert_eq!(sha256_file(&installed).unwrap(), checksum);
        assert_eq!(sha256_file(&backup).unwrap(), fixture_checksum);
        assert!(old.0.try_wait().unwrap().is_none());
        std::fs::write(dir.join("release-old"), b"stop").unwrap();
        assert!(old.wait_for_exit().success());
        // Drive the existing relaunch helper against the harmless fixture;
        // never run a desktop-replacement shell in this CI smoke script.
        let legacy_text = legacy_version.to_string();
        assert!(spawn_new(&backup, &legacy_text));
        wait_until(|| std::fs::read_to_string(dir.join("relaunched")).ok().filter(|s| s == &legacy_text));
        println!("Verified Windows SHA-256, rejected mismatched payload, renamed running image, and relaunched fixture.");

        let fixture_folder = dir.join("Finder release smoke");
        std::fs::create_dir(&fixture_folder).unwrap();
        std::fs::write(fixture_folder.join("example.txt"), b"synthetic Finder entry\n").unwrap();
        let subfolder = fixture_folder.join("Finder motion subfolder");
        std::fs::create_dir(&subfolder).unwrap();
        std::fs::write(subfolder.join("inside.txt"), b"second synthetic listing").unwrap();
        let mut finder = Process(Command::new(&installed)
            .arg("--files").arg("--from-dock").arg("sample").arg(&fixture_folder).spawn().unwrap());
        let title = HSTRING::from("Finder release smoke");
        let hwnd = wait_until(|| {
            assert!(finder.0.try_wait().unwrap().is_none(), "candidate Finder exited before opening");
            let hwnd = unsafe { FindWindowW(w!("macRust.Files"), &title).ok()? };
            let mut pid = 0;
            unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)); }
            (pid == finder.0.id() && unsafe { IsWindowVisible(hwnd) }.as_bool()).then_some(hwnd)
        });
        // A visible HWND can appear before its worker supplies the listing.
        wait_until(|| std::fs::read_to_string(super::super::files::trace_path()).ok()
            .filter(|s| s.contains("2 items, first batch")));
        exercise_finder_client(hwnd, finder.0.id());
        let before = super::super::native_anim::spi_min_animate();
        let policy = super::super::scale::dock_animation_allowed();
        match super::super::scale::probe_thumbnail(hwnd) {
            Ok((w, h)) if w > 0 && h > 0 => println!("DWM thumbnail registered in an owned test surface for separate Finder process ({w}x{h}); Dock policy currently eligible={policy}."),
            result => println!("Runner did not provide a usable DWM thumbnail ({result:?}); native fallback is required."),
        }
        use macrust_ui::genie::Dir;
        use super::super::{files, winops};
        let general_motion = super::super::system::animation_effects_enabled();
        let anchor = files::sample_dock_anchor(hwnd).expect("known owned Finder and sample monitor");
        // Use the real Dock IPC route only against the known disposable child.
        assert!(files::dock_move(hwnd, Dir::Minimize, Some(anchor), None));
        wait_until(|| winops::is_minimized(hwnd).then_some(()));
        assert!(files::dock_move(hwnd, Dir::Restore, Some(anchor), None));
        wait_until(|| (!winops::is_minimized(hwnd) && unsafe { IsWindowVisible(hwnd) }.as_bool()).then_some(()));
        assert_eq!(super::super::native_anim::spi_min_animate(), before, "fixture must not change Windows minimize animation");
        assert_eq!(super::super::system::animation_effects_enabled(), general_motion, "fixture must not change Windows general motion");
        let max_eligible = exercise_maximized_finder(hwnd, finder.0.id());
        assert_eq!(super::super::native_anim::spi_min_animate(), before);
        assert_eq!(super::super::system::animation_effects_enabled(), general_motion);
        println!("Verified Dock IPC against the real Finder process, minimize/restore, unchanged Windows motion options.");
        unsafe { PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)).unwrap() };
        assert!(finder.wait_for_exit().success(), "candidate Finder did not close cleanly");
        assert_eq!(sha256_file(&candidate).unwrap(), checksum);
        let diagnostics = std::fs::read_to_string(super::super::files::trace_path()).unwrap_or_default();
        assert!(diagnostics.contains("Finder first client paint"), "real Finder window never reported a successful client blit");
        if general_motion {
            if max_eligible {
                assert!(diagnostics.lines().any(|l| l.contains("finder genie preparation:") && l.contains("maximized=true, started=true")),
                    "eligible maximized Finder did not start a warp");
            }
            for name in ["view", "inspector", "quick-look", "navigation"] {
                let prefix = format!("finder client pacing [{name}]:");
                assert!(diagnostics.contains(&prefix), "no submitted Finder client paints for {name}");
            }
        } else {
            println!("The runner has reduced motion; the input paths were exercised without the cosmetic transitions.");
        }
        for line in diagnostics.lines().filter(|l| l.contains("finder client pacing")) {
            println!("{line}");
        }
        let handoffs: Vec<_> = diagnostics.lines().filter(|l| l.contains("finder genie handoff:")).collect();
        if !handoffs.is_empty() {
            assert!(handoffs.iter().all(|l| l.contains("real paint acknowledged=true")), "unpainted window at Genie handoff");
            for l in diagnostics.lines().filter(|l| l.contains("finder genie ") || l.contains("finder genie handoff:")) {
                println!("{l}");
            }
        } else {
            println!("The runner only observed the native Finder startup fallback; no animated DWM handoff was recorded.");
        }
        println!("The exact staged EXE opened a visible Finder HWND at its new path and closed normally: {checksum}");
    }
}
