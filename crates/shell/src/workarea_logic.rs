//! The work area macRust replaced, kept in a file so a crash can be undone.

/// left, top, right, bottom in screen pixels.
pub type Area = (i32, i32, i32, i32);

pub fn save(a: Area) -> String {
    format!("{} {} {} {}", a.0, a.1, a.2, a.3)
}

/// The saved area if it still belongs on `monitor`, else the whole monitor.
/// Files of older versions hold just "1".
pub fn restore(text: &str, monitor: Area) -> Area {
    let n: Vec<i32> = text.split_whitespace().filter_map(|v| v.parse().ok()).collect();
    let [l, t, r, b] = n[..] else { return monitor };
    let inside = l >= monitor.0 && t >= monitor.1 && r <= monitor.2 && b <= monitor.3;
    // A work area under half the screen is a leftover of another display mode.
    let sane = (r - l) * 2 >= monitor.2 - monitor.0 && (b - t) * 2 >= monitor.3 - monitor.1;
    if inside && sane { (l, t, r, b) } else { monitor }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MON: Area = (0, 0, 1920, 1080);

    #[test]
    fn the_users_own_work_area_comes_back() {
        let with_taskbar = (0, 0, 1920, 1032);
        assert_eq!(restore(&save(with_taskbar), MON), with_taskbar);
    }

    #[test]
    fn old_markers_and_other_resolutions_give_the_whole_monitor() {
        assert_eq!(restore("1", MON), MON);
        assert_eq!(restore("", MON), MON);
        assert_eq!(restore("0 0 2560 1392", MON), MON);
        assert_eq!(restore("0 0 800 552", MON), MON);
        assert_eq!(restore("0 1032 1920 0", MON), MON);
    }
}
