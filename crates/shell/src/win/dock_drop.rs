//! Files dragged onto the Dock: an app opens them, the Trash recycles them,
//! Downloads takes them. The OLE callbacks arrive outside any `App` borrow and
//! all shell work runs on threads of its own.

use std::cell::{Cell, RefCell};

use windows::Win32::Foundation::{E_ABORT, HWND, LPARAM, POINT, POINTL, WPARAM};
use windows::Win32::Storage::FileSystem::GetDriveTypeW;
use windows::Win32::System::Com::{
    CLSCTX_ALL, CLSCTX_INPROC_SERVER, CLSCTX_LOCAL_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoTaskMemFree, IDataObject,
};
use windows::Win32::System::Ole::{DROPEFFECT, DROPEFFECT_NONE, IDropTarget, IDropTarget_Impl};
use windows::Win32::System::SystemServices::{MK_LBUTTON, MODIFIERKEYS_FLAGS};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    ApplicationActivationManager, BHID_DataObject, BHID_SFUIObject, CLSID_DragDropHelper, FOF_ALLOWUNDO, FOF_NOCONFIRMATION,
    FOF_WANTNUKEWARNING, FOFX_ADDUNDORECORD, FOFX_RECYCLEONDELETE, FileOperation, IApplicationActivationManager,
    IDropTargetHelper, IFileOperation, IFileOperationProgressSink, IFileOperationProgressSink_Impl, ILFree, IShellItem,
    IShellItemArray, SHCreateItemFromParsingName, SHCreateShellItemArrayFromDataObject, SHCreateShellItemArrayFromIDLists,
    SHParseDisplayName, SIGDN_FILESYSPATH, TSF_DELETE_RECYCLE_IF_POSSIBLE,
};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_NULL};
use windows::core::{HRESULT, HSTRING, PCWSTR, Ref, Result, implement, w};

use crate::win::util::{hwnd_from_isize, hwnd_to_isize, log};

/// What a drop set in motion, decided while `App` was borrowed.
pub enum Job {
    /// `exe`: the program, or for a packaged id the one found running.
    Open { exe: Option<String>, aumid: Option<String> },
    Recycle,
    Move(String),
}

/// The paths a drag carries; items without one (virtual files) are left out.
fn dropped_paths(data: &IDataObject) -> Vec<String> {
    let Ok(arr) = (unsafe { SHCreateShellItemArrayFromDataObject::<_, IShellItemArray>(data) }) else { return Vec::new() };
    let mut out = Vec::new();
    for i in 0..unsafe { arr.GetCount() }.unwrap_or(0) {
        let Ok(item) = (unsafe { arr.GetItemAt(i) }) else { continue };
        let Ok(p) = (unsafe { item.GetDisplayName(SIGDN_FILESYSPATH) }) else { continue };
        if let Ok(s) = unsafe { p.to_string() } {
            out.push(s);
        }
        unsafe { CoTaskMemFree(Some(p.0 as *const _)) };
    }
    out
}

#[implement(IDropTarget)]
pub struct DropTarget {
    /// The Dock window or the edge strip.
    hwnd: isize,
    /// Woken after each callback so the Dock redraws.
    wake: isize,
    helper: Option<IDropTargetHelper>,
    sources: RefCell<Vec<String>>,
    /// The last effect offered.
    offered: Cell<u32>,
}

impl DropTarget {
    pub fn create(hwnd: HWND, wake: HWND) -> IDropTarget {
        let helper = unsafe { CoCreateInstance(&CLSID_DragDropHelper, None, CLSCTX_INPROC_SERVER).ok() };
        DropTarget {
            hwnd: hwnd_to_isize(hwnd),
            wake: hwnd_to_isize(wake),
            helper,
            sources: RefCell::new(Vec::new()),
            offered: Cell::new(0),
        }
        .into()
    }

    fn wake(&self) {
        let _ = unsafe { PostMessageW(Some(hwnd_from_isize(self.wake)), WM_NULL, WPARAM(0), LPARAM(0)) };
    }

    fn over(&self, pt: &POINTL, allowed: DROPEFFECT) -> DROPEFFECT {
        let (hwnd, sources) = (hwnd_from_isize(self.hwnd), self.sources.borrow());
        let e = crate::win::with_app(|a| a.files_over(hwnd, (pt.x, pt.y), &sources, allowed.0)).unwrap_or(0);
        self.offered.set(e);
        self.wake();
        DROPEFFECT(e)
    }

    fn leave(&self) {
        crate::win::with_app(|a| a.files_left());
        self.wake();
    }
}

impl IDropTarget_Impl for DropTarget_Impl {
    fn DragEnter(&self, data: Ref<IDataObject>, _: MODIFIERKEYS_FLAGS, pt: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        let data = data.ok()?;
        // Read before `App` is borrowed: this calls into the source process.
        *self.sources.borrow_mut() = dropped_paths(data);
        let e = self.over(pt, unsafe { *effect });
        unsafe { *effect = e };
        if let Some(h) = &self.helper {
            let p = POINT { x: pt.x, y: pt.y };
            let _ = unsafe { h.DragEnter(hwnd_from_isize(self.hwnd), data, &p, e) };
        }
        Ok(())
    }

    fn DragOver(&self, _: MODIFIERKEYS_FLAGS, pt: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        let e = self.over(pt, unsafe { *effect });
        unsafe { *effect = e };
        if let Some(h) = &self.helper {
            let p = POINT { x: pt.x, y: pt.y };
            let _ = unsafe { h.DragOver(&p, e) };
        }
        Ok(())
    }

    fn DragLeave(&self) -> Result<()> {
        self.sources.borrow_mut().clear();
        self.leave();
        if let Some(h) = &self.helper {
            let _ = unsafe { h.DragLeave() };
        }
        Ok(())
    }

    fn Drop(&self, data: Ref<IDataObject>, _: MODIFIERKEYS_FLAGS, pt: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        let data = data.ok()?;
        let allowed = unsafe { *effect };
        let e = self.over(pt, allowed);
        if let Some(h) = &self.helper {
            let p = POINT { x: pt.x, y: pt.y };
            let _ = unsafe { h.Drop(data, &p, e) };
        }
        let sources = std::mem::take(&mut *self.sources.borrow_mut());
        let hwnd = hwnd_from_isize(self.hwnd);
        let job = (self.offered.get() != 0)
            .then(|| crate::win::with_app(|a| a.files_job(hwnd, (pt.x, pt.y))).flatten())
            .flatten();
        self.leave();
        unsafe {
            *effect = match &job {
                // Moved by us (an optimized move): the source must delete nothing.
                Some(Job::Recycle | Job::Move(_)) | None => DROPEFFECT_NONE,
                Some(Job::Open { .. }) => e,
            };
        }
        if let Some(job) = job {
            run(job, sources);
        }
        Ok(())
    }
}

fn run(job: Job, paths: Vec<String>) {
    std::thread::spawn(move || {
        let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        let n = paths.len();
        let done = match job {
            Job::Open { exe, aumid } => open(exe, aumid, &paths),
            Job::Recycle => recycle(&paths),
            Job::Move(into) => move_into(&paths, &into),
        };
        if let Err(e) = done {
            log(format!("dock drop of {n} items failed 0x{:08x}", e.code().0));
        }
    });
}

/// One shell item array for all of `paths`, which must all exist.
fn item_array(paths: &[String]) -> Result<IShellItemArray> {
    let mut pidls: Vec<*const ITEMIDLIST> = Vec::new();
    let mut failed = None;
    for p in paths {
        let mut pidl: *mut ITEMIDLIST = std::ptr::null_mut();
        match unsafe { SHParseDisplayName(&HSTRING::from(p.as_str()), None, &mut pidl, 0, None) } {
            Ok(()) => pidls.push(pidl),
            Err(e) => failed = Some(e),
        }
    }
    let array = match failed {
        Some(e) => Err(e),
        None => unsafe { SHCreateShellItemArrayFromIDLists(&pidls) },
    };
    for p in pidls {
        unsafe { ILFree(Some(p)) };
    }
    array
}

fn open(exe: Option<String>, aumid: Option<String>, paths: &[String]) -> Result<()> {
    if let Some(id) = &aumid {
        let array = item_array(paths)?;
        let activated = unsafe {
            CoCreateInstance::<_, IApplicationActivationManager>(&ApplicationActivationManager, None, CLSCTX_LOCAL_SERVER)
                .and_then(|m| m.ActivateForFile(&HSTRING::from(id.as_str()), &array, w!("open")))
        };
        // Desktop programs have an id but no activation: fall through.
        if activated.is_ok() {
            return Ok(());
        }
    }
    if let Some(exe) = exe {
        match crate::drop_logic::command_args(paths) {
            Some(args) => crate::win::system::open_with(&exe, &args),
            None => log("dock drop: too many files for one command line"),
        }
        return Ok(());
    }
    // Not running and not packaged: its Start menu entry takes the drop.
    let Some(id) = aumid else { return Ok(()) };
    let array = item_array(paths)?;
    unsafe {
        let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(format!("shell:AppsFolder\\{id}")), None)?;
        let target: IDropTarget = item.BindToHandler(None, &BHID_SFUIObject)?;
        let data: IDataObject = array.BindToHandler(None, &BHID_DataObject)?;
        let pt = POINTL::default();
        let mut effect = DROPEFFECT(crate::drop_logic::LINK | crate::drop_logic::COPY);
        target.DragEnter(&data, MK_LBUTTON, pt, &mut effect)?;
        if effect == DROPEFFECT_NONE {
            return target.DragLeave();
        }
        target.Drop(&data, MK_LBUTTON, pt, &mut effect)
    }
}

/// Fails unless every path is on a fixed disk, which has a Recycle Bin.
fn on_fixed_disks(paths: &[String]) -> bool {
    const DRIVE_FIXED: u32 = 3;
    paths.iter().all(|p| {
        p.get(..3).is_some_and(|root| unsafe { GetDriveTypeW(&HSTRING::from(root)) } == DRIVE_FIXED)
    })
}

fn recycle(paths: &[String]) -> Result<()> {
    if !on_fixed_disks(paths) {
        log("dock drop: not on a fixed disk, nothing was deleted");
        return Ok(());
    }
    let array = item_array(paths)?;
    unsafe {
        let op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
        // The warning stays on: an item too big for the Bin must ask, not vanish.
        op.SetOperationFlags(FOF_ALLOWUNDO | FOFX_RECYCLEONDELETE | FOFX_ADDUNDORECORD | FOF_NOCONFIRMATION | FOF_WANTNUKEWARNING)?;
        let sink: IFileOperationProgressSink = RecycleOnly.into();
        let cookie = op.Advise(&sink)?;
        op.DeleteItems(&array)?;
        let done = op.PerformOperations();
        let _ = op.Unadvise(cookie);
        done
    }
}

fn move_into(paths: &[String], into: &str) -> Result<()> {
    let array = item_array(paths)?;
    unsafe {
        let op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
        op.SetOperationFlags(FOF_ALLOWUNDO | FOFX_ADDUNDORECORD)?;
        let folder: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(into), None)?;
        op.MoveItems(&array, &folder)?;
        op.PerformOperations()
    }
}

/// Stops any delete the shell is about to make permanent.
#[implement(IFileOperationProgressSink)]
struct RecycleOnly;

impl IFileOperationProgressSink_Impl for RecycleOnly_Impl {
    fn PreDeleteItem(&self, flags: u32, _: Ref<IShellItem>) -> Result<()> {
        if flags & TSF_DELETE_RECYCLE_IF_POSSIBLE.0 as u32 == 0 {
            return Err(E_ABORT.into());
        }
        Ok(())
    }
    fn StartOperations(&self) -> Result<()> {
        Ok(())
    }
    fn FinishOperations(&self, _: HRESULT) -> Result<()> {
        Ok(())
    }
    fn PreRenameItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn PostRenameItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR, _: HRESULT, _: Ref<IShellItem>) -> Result<()> {
        Ok(())
    }
    fn PreMoveItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn PostMoveItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR, _: HRESULT, _: Ref<IShellItem>) -> Result<()> {
        Ok(())
    }
    fn PreCopyItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn PostCopyItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR, _: HRESULT, _: Ref<IShellItem>) -> Result<()> {
        Ok(())
    }
    fn PostDeleteItem(&self, _: u32, _: Ref<IShellItem>, _: HRESULT, _: Ref<IShellItem>) -> Result<()> {
        Ok(())
    }
    fn PreNewItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn PostNewItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR, _: &PCWSTR, _: u32, _: HRESULT, _: Ref<IShellItem>) -> Result<()> {
        Ok(())
    }
    fn UpdateProgress(&self, _: u32, _: u32) -> Result<()> {
        Ok(())
    }
    fn ResetTimer(&self) -> Result<()> {
        Ok(())
    }
    fn PauseTimer(&self) -> Result<()> {
        Ok(())
    }
    fn ResumeTimer(&self) -> Result<()> {
        Ok(())
    }
}
