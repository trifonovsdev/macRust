//! Dropping files into a file manager window (IDropTarget): copy or move
//! into the folder under the pointer, with the shell's drag images.

use std::cell::{Cell, RefCell};

use windows::Win32::Foundation::{HWND, POINT, POINTL};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IDataObject};
use windows::Win32::System::Ole::{DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_MOVE, DROPEFFECT_NONE, IDropTarget, IDropTarget_Impl};
use windows::Win32::System::SystemServices::{MK_CONTROL, MK_RBUTTON, MK_SHIFT, MODIFIERKEYS_FLAGS};

const MK_ALT: u32 = 0x20;
use windows::Win32::UI::Shell::{CLSID_DragDropHelper, IDropTargetHelper};
use windows::core::{Ref, Result, implement};

use super::super::util::{hwnd_from_isize, hwnd_to_isize};
use super::{shellops, trace, window};
use crate::files_logic::{Drop, Effect};

#[implement(IDropTarget)]
pub struct DropTarget {
    hwnd: isize,
    helper: Option<IDropTargetHelper>,
    sources: RefCell<Vec<String>>,
    target: RefCell<Option<String>>,
    /// Taken at DragEnter: at the drop the button is already up.
    right: Cell<bool>,
    preferred: Cell<Effect>,
    temp: Vec<String>,
}

impl DropTarget {
    pub fn create(hwnd: HWND) -> IDropTarget {
        let helper = unsafe { CoCreateInstance(&CLSID_DragDropHelper, None, CLSCTX_INPROC_SERVER).ok() };
        DropTarget {
            hwnd: hwnd_to_isize(hwnd),
            helper,
            sources: RefCell::new(Vec::new()),
            target: RefCell::new(None),
            right: Cell::new(false),
            preferred: Cell::new(Effect::None),
            temp: shellops::temp_dirs(),
        }
        .into()
    }

    fn hwnd(&self) -> HWND {
        hwnd_from_isize(self.hwnd)
    }

    fn with_drop<R>(&self, allowed: DROPEFFECT, f: impl FnOnce(&Drop) -> R) -> Option<R> {
        let target = self.target.borrow();
        let sources = self.sources.borrow();
        Some(f(&Drop {
            sources: &sources,
            target: target.as_deref()?,
            can_copy: allowed.0 & DROPEFFECT_COPY.0 != 0,
            can_move: allowed.0 & DROPEFFECT_MOVE.0 != 0,
            preferred: self.preferred.get(),
            temp: &self.temp,
        }))
    }

    fn effect(&self, keys: MODIFIERKEYS_FLAGS, allowed: DROPEFFECT) -> DROPEFFECT {
        let copy_key = keys.0 & MK_CONTROL.0 != 0 || keys.0 & MK_ALT != 0;
        let want = self.with_drop(allowed, |d| {
            if self.right.get() {
                // The menu decides; the cursor only shows that a drop works.
                match d.choices() {
                    (true, _) => Effect::Copy,
                    (_, true) => Effect::Move,
                    _ => Effect::None,
                }
            } else {
                d.effect(copy_key, keys.0 & MK_SHIFT.0 != 0)
            }
        });
        match want {
            Some(Effect::Copy) => DROPEFFECT_COPY,
            Some(Effect::Move) => DROPEFFECT_MOVE,
            _ => DROPEFFECT_NONE,
        }
    }

    fn client(&self, pt: &POINTL) -> (f32, f32) {
        let mut p = POINT { x: pt.x, y: pt.y };
        unsafe {
            let _ = ScreenToClient(self.hwnd(), &mut p);
        }
        (p.x as f32, p.y as f32)
    }

    fn over(&self, keys: MODIFIERKEYS_FLAGS, pt: &POINTL, allowed: DROPEFFECT) -> DROPEFFECT {
        let (x, y) = self.client(pt);
        *self.target.borrow_mut() = window::drag_over(self.hwnd(), x, y);
        self.effect(keys, allowed)
    }
}

impl IDropTarget_Impl for DropTarget_Impl {
    fn DragEnter(&self, data: Ref<IDataObject>, keys: MODIFIERKEYS_FLAGS, pt: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        let data = data.ok()?;
        *self.sources.borrow_mut() = shellops::dropped_paths(data);
        self.right.set(keys.0 & MK_RBUTTON.0 != 0);
        self.preferred.set(shellops::preferred_effect(data));
        let e = self.over(keys, pt, unsafe { *effect });
        unsafe { *effect = e };
        if let Some(h) = &self.helper {
            let p = POINT { x: pt.x, y: pt.y };
            unsafe {
                let _ = h.DragEnter(self.hwnd(), data, &p, e);
            }
        }
        Ok(())
    }

    fn DragOver(&self, keys: MODIFIERKEYS_FLAGS, pt: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        let e = self.over(keys, pt, unsafe { *effect });
        unsafe { *effect = e };
        if let Some(h) = &self.helper {
            let p = POINT { x: pt.x, y: pt.y };
            unsafe {
                let _ = h.DragOver(&p, e);
            }
        }
        Ok(())
    }

    fn DragLeave(&self) -> Result<()> {
        window::drag_leave(self.hwnd());
        self.sources.borrow_mut().clear();
        if let Some(h) = &self.helper {
            unsafe {
                let _ = h.DragLeave();
            }
        }
        Ok(())
    }

    fn Drop(&self, data: Ref<IDataObject>, keys: MODIFIERKEYS_FLAGS, pt: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        let data = data.ok()?;
        if self.sources.borrow().is_empty() {
            *self.sources.borrow_mut() = shellops::dropped_paths(data);
        }
        let allowed = unsafe { *effect };
        let e = self.over(keys, pt, allowed);
        let choices = self.with_drop(allowed, |d| d.choices()).unwrap_or_default();
        if let Some(h) = &self.helper {
            let p = POINT { x: pt.x, y: pt.y };
            unsafe {
                let _ = h.Drop(data, &p, e);
            }
        }
        window::drag_leave(self.hwnd());
        let target = self.target.borrow().clone();
        let sources = std::mem::take(&mut *self.sources.borrow_mut());
        let mv = match (&target, e) {
            (Some(_), e) if e != DROPEFFECT_NONE && self.right.get() => {
                let at = POINT { x: pt.x, y: pt.y };
                super::with_shared(|s| s.strings).and_then(|s| shellops::drop_menu(self.hwnd(), s, at, choices.0, choices.1))
            }
            (Some(_), e) if e != DROPEFFECT_NONE => Some(e == DROPEFFECT_MOVE),
            _ => None,
        };
        match (target, mv) {
            (Some(t), Some(mv)) => {
                trace(format!("drop: {} items, {}", sources.len(), if mv { "move" } else { "copy" }));
                window::transfer(self.hwnd(), sources, t, mv);
                // We move the files ourselves (an optimized move): the source
                // must not delete anything, so report no effect for moves.
                unsafe { *effect = if mv { DROPEFFECT_NONE } else { DROPEFFECT_COPY } };
            }
            _ => unsafe { *effect = DROPEFFECT_NONE },
        }
        Ok(())
    }
}
