//! Windows' own minimize and restore animation, off while macRust runs: it
//! cannot be told apart window by window, and playing under ours it made two
//! animations of every minimize. The change is for this session only (it is
//! not written to the user's profile), a marker file records it, and it is
//! undone on exit, by the watchdog after a crash, and at the next start.

use windows::Win32::UI::WindowsAndMessaging::{
    ANIMATIONINFO, SPI_GETANIMATION, SPI_SETANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
};

use super::util::data_dir;

pub(super) fn spi_min_animate() -> Option<bool> {
    let mut ai = ANIMATIONINFO { cbSize: size_of::<ANIMATIONINFO>() as u32, iMinAnimate: 0 };
    unsafe {
        SystemParametersInfoW(
            SPI_GETANIMATION,
            ai.cbSize,
            Some(&mut ai as *mut _ as *mut _),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
        .ok()?;
    }
    Some(ai.iMinAnimate != 0)
}

fn set_min_animate(on: bool) -> bool {
    let mut ai = ANIMATIONINFO { cbSize: size_of::<ANIMATIONINFO>() as u32, iMinAnimate: on.into() };
    unsafe {
        SystemParametersInfoW(
            SPI_SETANIMATION,
            ai.cbSize,
            Some(&mut ai as *mut _ as *mut _),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
        .is_ok()
    }
}

/// Turns it off, once the marker that undoes it is on disk. True if it was on.
pub fn suspend_min_animate() -> bool {
    spi_min_animate() == Some(true) && std::fs::write(marker(), b"1").is_ok() && set_min_animate(false)
}

fn marker() -> std::path::PathBuf {
    data_dir().join("min-animation-off.txt")
}

/// Turns it back on if the marker says we turned it off. Anything else in the
/// marker's place is not ours to act on.
pub fn release_min_animate() {
    let path = marker();
    if !std::fs::symlink_metadata(&path).is_ok_and(|m| m.is_file() && m.len() == 1)
        || !std::fs::read(&path).is_ok_and(|v| v == b"1")
    {
        return;
    }
    let Some(already_on) = spi_min_animate() else { return };
    if std::fs::remove_file(path).is_ok() && !already_on {
        set_min_animate(true);
    }
}
