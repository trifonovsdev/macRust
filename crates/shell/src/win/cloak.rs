//! Keeps another program's window off the screen for the length of an effect
//! while the program goes on drawing it: a DWM cloak, as on the windows of
//! another virtual desktop. Nothing is injected and no style is changed.
//!
//! DwmSetWindowAttribute(DWMWA_CLOAK) works only inside the window's own
//! process (E_ACCESSDENIED elsewhere). Explorer may cloak any window and
//! offers it to its virtual desktops through IApplicationView::SetCloak; the
//! interface is undocumented, its layout is the one komorebi and
//! AltTabAccessor use (Windows 10 1809 to 11 25H2). Where it is missing the
//! effects do without a cloak.
//!
//! The cloak type matters (tried on Windows Server 2025): Explorer lifts one
//! of type 1, its own for virtual desktops, as soon as the window is activated;
//! one of type 2 stays until it is taken off.
//!
//! A cloaked window must never be left behind. Each carries a window property,
//! which outlives this process: `recover` finds those of a shell that crashed.

use std::ffi::c_void;

use windows::Win32::Foundation::{HANDLE, HWND, LPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::System::Com::{
    CLSCTX_LOCAL_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize, IServiceProvider,
};
use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, GetPropW, IsWindow, RemovePropW, SetPropW};
use windows::core::{BOOL, GUID, HRESULT, IUnknown, IUnknown_Vtbl, Interface, PCWSTR, interface, w};

use super::util::{hwnd_from_isize, hwnd_to_isize, log, trace};

const IMMERSIVE_SHELL: GUID = GUID::from_u128(0xC2F03A33_21F5_47FA_B4BB_156362A2F239);
const TAG: PCWSTR = w!("macRust.cloak");
const TYPE: u32 = 2;
const ON: i32 = 2;
const OFF: i32 = 0;

#[interface("1841C6D7-4F9D-42C0-AF41-8747538F10E5")]
unsafe trait IApplicationViewCollection: IUnknown {
    unsafe fn get_views(&self, out: *mut *mut c_void) -> HRESULT;
    unsafe fn get_views_by_z_order(&self, out: *mut *mut c_void) -> HRESULT;
    unsafe fn get_views_by_app_user_model_id(&self, id: PCWSTR, out: *mut *mut c_void) -> HRESULT;
    unsafe fn get_view_for_hwnd(&self, window: HWND, out: *mut *mut c_void) -> HRESULT;
}

/// Its first methods; the ones before `SetCloak` are never called and only
/// hold their places.
#[interface("372E1D3B-38D3-42E4-A15B-8AB2B178F513")]
unsafe trait IApplicationView: IUnknown {
    unsafe fn get_iids(&self) -> HRESULT;
    unsafe fn get_runtime_class_name(&self) -> HRESULT;
    unsafe fn get_trust_level(&self) -> HRESULT;
    unsafe fn set_focus(&self) -> HRESULT;
    unsafe fn switch_to(&self) -> HRESULT;
    unsafe fn try_invoke_back(&self) -> HRESULT;
    unsafe fn get_thumbnail_window(&self) -> HRESULT;
    unsafe fn get_monitor(&self) -> HRESULT;
    unsafe fn get_visibility(&self) -> HRESULT;
    unsafe fn set_cloak(&self, kind: u32, flags: i32) -> HRESULT;
}

fn cloaked(h: HWND) -> bool {
    let mut c = 0u32;
    unsafe { DwmGetWindowAttribute(h, DWMWA_CLOAKED, (&raw mut c).cast(), 4) }.is_ok() && c != 0
}

/// `h` is off the screen because of an effect of ours: for the window list it
/// is there.
pub(super) fn ours(h: HWND) -> bool {
    !unsafe { GetPropW(h, TAG) }.is_invalid()
}

/// Lives on one thread, which it puts in the multithreaded apartment.
pub(super) struct Cloaks {
    com: bool,
    views: Option<IApplicationViewCollection>,
    hidden: Vec<isize>,
    /// It did not work here: not tried again.
    off: bool,
}

impl Cloaks {
    pub fn new() -> Cloaks {
        let com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
        Cloaks { com, views: None, hidden: Vec::new(), off: false }
    }

    fn connect(&mut self) -> windows::core::Result<IApplicationViewCollection> {
        if let Some(v) = &self.views {
            return Ok(v.clone());
        }
        let v: IApplicationViewCollection = unsafe {
            let shell: IServiceProvider = CoCreateInstance(&IMMERSIVE_SHELL, None, CLSCTX_LOCAL_SERVER)?;
            shell.QueryService(&IApplicationViewCollection::IID)?
        };
        self.views = Some(v.clone());
        Ok(v)
    }

    fn set(&mut self, h: HWND, flags: i32) -> windows::core::Result<()> {
        let views = self.connect()?;
        let mut raw = std::ptr::null_mut();
        unsafe {
            views.get_view_for_hwnd(h, &mut raw).ok()?;
            if raw.is_null() {
                return Err(windows::Win32::Foundation::E_POINTER.into());
            }
            // Asked for by its id: another layout has another one.
            IUnknown::from_raw(raw).cast::<IApplicationView>()?.set_cloak(TYPE, flags).ok()
        }
    }

    /// Explorer may have been restarted since the last call.
    fn set_again(&mut self, h: HWND, flags: i32) -> windows::core::Result<()> {
        self.set(h, flags).or_else(|_| {
            self.views = None;
            self.set(h, flags)
        })
    }

    /// Takes `h` off the screen; false where that cannot be done, and nothing
    /// has changed then.
    pub fn hide(&mut self, h: HWND) -> bool {
        let raw = hwnd_to_isize(h);
        if self.hidden.contains(&raw) {
            return true;
        }
        // One that is cloaked already is not ours to bring back.
        if self.off || cloaked(h) || unsafe { SetPropW(h, TAG, Some(HANDLE(1 as _))) }.is_err() {
            return false;
        }
        let why = match self.set_again(h, ON) {
            Ok(()) if cloaked(h) => {
                self.hidden.push(raw);
                return true;
            }
            Ok(()) => {
                self.off = true;
                "no effect".to_string()
            }
            Err(e) => {
                self.off = self.views.is_none();
                format!("{:#010x}", e.code().0)
            }
        };
        let _ = self.set(h, OFF);
        unsafe {
            let _ = RemovePropW(h, TAG);
        }
        let say = format!("cloak: refused ({why}){}", if self.off { ", not tried again" } else { "" });
        if self.off { log(say) } else { trace(say) }
        false
    }

    /// Puts `h` back on the screen.
    pub fn show(&mut self, h: HWND) {
        let raw = hwnd_to_isize(h);
        if !self.hidden.contains(&raw) {
            return;
        }
        self.hidden.retain(|&w| w != raw);
        self.lift(h);
    }

    fn lift(&mut self, h: HWND) {
        if let Err(e) = self.set_again(h, OFF)
            && cloaked(h)
        {
            // The property stays: `recover` tries again.
            log(format!("cloak: a window could not be shown again ({:#010x})", e.code().0));
            return;
        }
        unsafe {
            let _ = RemovePropW(h, TAG);
        }
    }

    pub fn any(&self) -> bool {
        !self.hidden.is_empty()
    }

    /// Shows again every window `keep` does not name.
    pub fn sweep(&mut self, keep: impl Fn(isize) -> bool) {
        for raw in self.hidden.clone().into_iter().filter(|&w| !keep(w)) {
            let h = hwnd_from_isize(raw);
            if unsafe { IsWindow(Some(h)) }.as_bool() {
                self.show(h);
            } else {
                self.hidden.retain(|&w| w != raw);
            }
        }
    }
}

impl Drop for Cloaks {
    fn drop(&mut self) {
        self.sweep(|_| false);
        self.views = None;
        if self.com {
            unsafe { CoUninitialize() };
        }
    }
}

unsafe extern "system" fn tagged(h: HWND, lp: LPARAM) -> BOOL {
    if ours(h) {
        unsafe { &mut *(lp.0 as *mut Vec<isize>) }.push(hwnd_to_isize(h));
    }
    BOOL(1)
}

/// Shows the windows a shell that is gone left cloaked. Only from a process
/// that plays no effects now.
pub(super) fn recover() {
    let mut left: Vec<isize> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(tagged), LPARAM((&raw mut left) as isize));
    }
    if left.is_empty() {
        return;
    }
    log(format!("cloak: {} windows left hidden by the last session, shown again", left.len()));
    // Its own thread: the caller's apartment may be another one.
    let _ = std::thread::spawn(move || {
        let mut c = Cloaks::new();
        left.iter().for_each(|&w| c.lift(hwnd_from_isize(w)));
    })
    .join();
}
