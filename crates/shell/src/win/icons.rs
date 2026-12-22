//! Icons from the shell (IShellItemImageFactory), as premultiplied RGBA.

use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

use windows::Win32::Foundation::{HWND, LPARAM, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC, GetDIBits, GetObjectW, HBITMAP,
    ReleaseDC,
};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::UI::Shell::{
    IShellItem, IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_BIGGERSIZEOK, SIIGBF_ICONONLY, SIIGBF_THUMBNAILONLY,
};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
use windows::core::{Interface, PCWSTR};

use super::util::{hwnd_from_isize, hwnd_to_isize, wide};

#[derive(Clone)]
pub struct Rgba {
    pub w: u32,
    pub h: u32,
    pub data: Vec<u8>,
}

pub fn shell_item(parse_name: &str) -> Option<IShellItem> {
    let w = wide(parse_name);
    unsafe { SHCreateItemFromParsingName(PCWSTR(w.as_ptr()), None).ok() }
}

/// Loads the icon of a path, `shell:AppsFolder\…` id or other shell parsing name.
pub fn load(parse_name: &str, size: i32, thumbnail: bool) -> Option<Rgba> {
    unsafe {
        let item = shell_item(parse_name)?;
        let factory: IShellItemImageFactory = item.cast().ok()?;
        let kind = if thumbnail { SIIGBF_THUMBNAILONLY } else { SIIGBF_ICONONLY };
        let hbmp = factory.GetImage(SIZE { cx: size, cy: size }, kind | SIIGBF_BIGGERSIZEOK).ok()?;
        let out = read_bitmap(hbmp);
        let _ = DeleteObject(hbmp.into());
        if thumbnail {
            return out;
        }
        out.map(|i| match macrust_ui::gfx::unframe(i.w, i.h, &i.data) {
            Some((side, data)) => Rgba { w: side, h: side, data },
            None => i,
        })
    }
}

pub(super) unsafe fn read_bitmap(hbmp: HBITMAP) -> Option<Rgba> {
    unsafe {
        let mut bm = BITMAP::default();
        if GetObjectW(hbmp.into(), size_of::<BITMAP>() as i32, Some(&mut bm as *mut BITMAP as *mut _)) == 0 {
            return None;
        }
        let (w, h) = (bm.bmWidth, bm.bmHeight.abs());
        if w <= 0 || h <= 0 {
            return None;
        }
        let mut bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut px = vec![0u8; (w * h * 4) as usize];
        let dc = GetDC(None);
        let lines = GetDIBits(dc, hbmp, 0, h as u32, Some(px.as_mut_ptr() as *mut _), &mut bmi, DIB_RGB_COLORS);
        ReleaseDC(None, dc);
        if lines == 0 {
            return None;
        }
        // BGRA -> RGBA. The shell hands out either premultiplied or straight
        // alpha (and sometimes no alpha at all); tell them apart by the data.
        let mut any_alpha = false;
        let mut over = 0usize;
        for p in px.chunks_exact_mut(4) {
            p.swap(0, 2);
            if p[3] != 0 {
                any_alpha = true;
            }
            if p[0] > p[3] || p[1] > p[3] || p[2] > p[3] {
                over += 1;
            }
        }
        // A few stray pixels do not make a premultiplied image straight.
        let straight = over * 100 > (w * h) as usize;
        for p in px.chunks_exact_mut(4) {
            if !any_alpha {
                p[3] = 255;
            } else if straight {
                let a = p[3] as u32;
                for c in &mut p[..3] {
                    *c = ((*c as u32 * a + 127) / 255) as u8;
                }
            } else {
                let a = p[3];
                for c in &mut p[..3] {
                    *c = (*c).min(a);
                }
            }
        }
        Some(Rgba { w: w as u32, h: h as u32, data: px })
    }
}

pub struct Request {
    pub id: u64,
    pub parse_name: String,
    pub size: i32,
    /// The picture itself (a sender avatar) rather than the file type icon.
    pub thumbnail: bool,
}

/// Loads icons on background threads and wakes the UI thread with `notify_msg`.
pub struct IconWorker<T = Rgba> {
    tx: Sender<Request>,
    pub rx: Receiver<(u64, Option<T>)>,
}

impl IconWorker {
    pub fn spawn(notify: HWND, notify_msg: u32) -> Self {
        Self::spawn_with(notify, notify_msg, Some)
    }

    /// Several threads on one queue: icons arrive out of order, and one slow
    /// file on a cold disk does not hold up the rest.
    pub fn spawn_pool(notify: HWND, notify_msg: u32, threads: usize) -> Self {
        Self::spawn_threads(notify, notify_msg, threads, Some)
    }
}

impl<T: Send + 'static> IconWorker<T> {
    pub fn spawn_with(notify: HWND, notify_msg: u32, prepare: impl Fn(Rgba) -> Option<T> + Clone + Send + 'static) -> Self {
        Self::spawn_threads(notify, notify_msg, 1, prepare)
    }

    fn spawn_threads(notify: HWND, notify_msg: u32, threads: usize, prepare: impl Fn(Rgba) -> Option<T> + Clone + Send + 'static) -> Self {
        let (tx, req_rx) = channel::<Request>();
        let req_rx = Arc::new(Mutex::new(req_rx));
        let (res_tx, rx) = channel();
        let target = hwnd_to_isize(notify);
        for _ in 0..threads {
            let (req_rx, res_tx, prepare) = (req_rx.clone(), res_tx.clone(), prepare.clone());
            std::thread::spawn(move || {
                unsafe {
                    let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
                }
                // The lock is held only while waiting for the next request.
                let next = || req_rx.lock().ok()?.recv().ok();
                while let Some(r) = next() {
                    let icon = load(&r.parse_name, r.size, r.thumbnail).and_then(&prepare);
                    if res_tx.send((r.id, icon)).is_err() {
                        break;
                    }
                    unsafe {
                        let _ = PostMessageW(Some(hwnd_from_isize(target)), notify_msg, WPARAM(0), LPARAM(0));
                    }
                }
            });
        }
        Self { tx, rx }
    }

    pub fn request(&self, r: Request) {
        let _ = self.tx.send(r);
    }
}
