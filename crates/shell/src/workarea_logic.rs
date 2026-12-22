//! The work area macRust replaced, kept in a file so a crash can be undone.

/// left, top, right, bottom in screen pixels.
pub type Area = (i32, i32, i32, i32);

pub fn save(a: Area) -> String {
    format!("{} {} {} {}", a.0, a.1, a.2, a.3)
}

/// The monitor a line of the file belongs to: its device name follows the
/// area. The primary has none, as before other monitors were handled.
pub fn name(line: &str) -> &str {
    line.split_whitespace().nth(4).unwrap_or("")
}

/// The file with `area` of monitor `name` added. An area already saved stays:
/// only the first change sees the user's own.
pub fn add(text: &str, monitor: &str, area: Area) -> String {
    if text.lines().any(|l| name(l) == monitor) {
        return text.into();
    }
    let line = format!("{} {monitor}", save(area));
    text.lines().chain([line.trim_end()]).collect::<Vec<_>>().join("\n")
}

/// The file without the line of `monitor`.
pub fn remove(text: &str, monitor: &str) -> String {
    text.lines().filter(|l| name(l) != monitor).collect::<Vec<_>>().join("\n")
}

/// The saved area if it still belongs on `monitor`, else the whole monitor.
/// Files of older versions hold just "1".
pub fn restore(text: &str, monitor: Area) -> Area {
    let n: Vec<i32> = text.split_whitespace().take(4).filter_map(|v| v.parse().ok()).collect();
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
    fn every_monitor_has_its_own_line_and_the_primary_reads_as_before() {
        let two = r"\\.\DISPLAY2";
        let left = (-2560, -200, 0, 1240);
        let own = (-2560, -200, 0, 1200);
        let one = add("", "", (0, 0, 1920, 1032));
        assert_eq!(one, "0 0 1920 1032");
        let both = add(&one, two, own);
        assert_eq!(both.lines().map(name).collect::<Vec<_>>(), ["", two]);
        assert_eq!(restore(both.lines().nth(1).unwrap(), left), own);
        // A second change does not see the user's own area any more.
        assert_eq!(add(&both, two, (-2560, -170, 0, 1200)), both);
        assert_eq!(remove(&both, two), one);
        assert_eq!(remove(&one, ""), "");
        assert_eq!(name("1"), "");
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
