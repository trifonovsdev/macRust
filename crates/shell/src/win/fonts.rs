//! Fallback fonts for the shell, the file manager and Settings. The files are
//! mapped, not read: the East Asian ones are tens of megabytes, and only the
//! pages of the glyphs drawn ever come into memory. They are opened on a
//! thread of their own when text first needs them.

use std::collections::HashSet;
use std::sync::Mutex;

use macrust_ui::text::{FontArc, Script, Text};
use windows::Win32::Foundation::{CloseHandle, GENERIC_READ, HWND, LPARAM, WPARAM};
use windows::Win32::Globalization::GetUserDefaultUILanguage;
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, GetFileSizeEx, OPEN_EXISTING,
};
use windows::Win32::System::Memory::{CreateFileMappingW, FILE_MAP_READ, MapViewOfFile, PAGE_READONLY};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};
use windows::core::{HSTRING, PCWSTR};

use super::util::{hwnd_from_isize, hwnd_to_isize, log};
use crate::fonts_logic;

/// Posted to the window given to `install` when `apply` has work to do.
pub const WM_APP_FONTS: u32 = WM_APP + 60;

/// Loaded on the worker, waiting for the UI thread.
static ARRIVED: Mutex<Vec<(FontArc, u8)>> = Mutex::new(Vec::new());
static OPENED: Mutex<Option<HashSet<&'static str>>> = Mutex::new(None);

fn font_path(file: &str) -> String {
    let windir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into());
    format!("{windir}\\Fonts\\{file}")
}

/// Maps a file for the life of the process.
fn map(path: &str) -> Option<&'static [u8]> {
    unsafe {
        let file = CreateFileW(&HSTRING::from(path), GENERIC_READ.0, FILE_SHARE_READ, None, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, None).ok()?;
        let mut size = 0i64;
        let mapping = match GetFileSizeEx(file, &mut size) {
            Ok(()) if size > 0 => CreateFileMappingW(file, None, PAGE_READONLY, 0, 0, PCWSTR::null()).ok(),
            _ => None,
        };
        let _ = CloseHandle(file);
        let mapping = mapping?;
        let view = MapViewOfFile(mapping, FILE_MAP_READ, 0, 0, 0);
        // The view keeps the mapping alive.
        let _ = CloseHandle(mapping);
        // Never unmapped, so the slice stays valid; Windows does not let
        // anyone rewrite an installed font while it is mapped.
        (!view.Value.is_null()).then(|| std::slice::from_raw_parts(view.Value as *const u8, size as usize))
    }
}

fn open(file: &str) -> Option<FontArc> {
    let data = map(&font_path(file))?;
    match ab_glyph::FontRef::try_from_slice_and_index(data, 0) {
        Ok(f) => Some(FontArc::new(f)),
        Err(_) => {
            log(format!("fonts: {file} does not parse"));
            None
        }
    }
}

fn load(script: Script) {
    let lang = unsafe { GetUserDefaultUILanguage() };
    for (rank, group) in fonts_logic::groups(script, lang).into_iter().enumerate() {
        for &file in group {
            // Han and Kana share fonts.
            if OPENED.lock().is_ok_and(|o| o.as_ref().is_some_and(|o| o.contains(file))) {
                break;
            }
            let Some(font) = open(file) else { continue };
            if let Ok(mut o) = OPENED.lock() {
                o.get_or_insert_with(HashSet::new).insert(file);
            }
            if let Ok(mut a) = ARRIVED.lock() {
                a.push((font, 1 + rank as u8));
            }
            break;
        }
    }
}

/// Adds the fonts that are always there and arranges for the rest: `notify`
/// gets `WM_APP_FONTS` once some have been loaded.
pub fn install(text: &mut Text, notify: HWND) {
    for file in fonts_logic::ALWAYS {
        if let Some(font) = open(file) {
            text.add_fallback(font);
        }
    }
    let hwnd = hwnd_to_isize(notify);
    text.on_missing(Box::new(move |script| {
        let spawned = std::thread::Builder::new().name("fonts".into()).spawn(move || {
            load(script);
            unsafe {
                let _ = PostMessageW(Some(hwnd_from_isize(hwnd)), WM_APP_FONTS, WPARAM(0), LPARAM(0));
            }
        });
        if let Err(e) = spawned {
            log(format!("fonts: no loader thread: {e}"));
        }
    }));
}

/// Hands loaded fonts to `text`; true when what is on screen should be redrawn.
pub fn apply(text: &mut Text) -> bool {
    let fonts = ARRIVED.lock().map(|mut a| std::mem::take(&mut *a)).unwrap_or_default();
    let any = !fonts.is_empty();
    for (font, rank) in fonts {
        text.add_fallback_ranked(font, rank);
    }
    any
}
