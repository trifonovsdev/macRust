//! Which "open in Explorer" requests the file manager takes over. Pure string
//! logic, so it is tested on any platform; the Windows side checks the disk.
#![cfg_attr(not(windows), allow(dead_code))]

#[derive(Debug, PartialEq, Eq)]
pub enum Route {
    /// Explorer with no arguments: a window on the default folder.
    Home,
    /// A folder to open, if it turns out to be one on disk.
    Folder(String),
    /// Explorer's `/select,path`: open the parent and select the item.
    Select { dir: String, name: String },
}

/// A drive or UNC path (not `\\?\`, not `shell:`, not a URL).
fn pathlike(p: &str) -> bool {
    let b = p.as_bytes();
    ((b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':') || p.starts_with("\\\\")) && !p.starts_with("\\\\?\\")
}

/// `target`/`args` as given to ShellExecute; None leaves them to Windows.
pub fn route(target: &str, args: &str) -> Option<Route> {
    let t = target.trim().trim_matches('"');
    let lower = t.to_lowercase();
    let explorer = lower == "explorer" || lower == "explorer.exe" || lower.ends_with("\\explorer.exe");
    if !explorer {
        return pathlike(t).then(|| Route::Folder(t.to_string()));
    }
    let a = args.trim();
    if a.is_empty() {
        return Some(Route::Home);
    }
    if let Some(rest) = a.strip_prefix("/select,") {
        let p = rest.trim().trim_matches('"').trim_end_matches('\\');
        let (dir, name) = p.rsplit_once('\\')?;
        if !pathlike(p) || name.is_empty() {
            return None;
        }
        let dir = if dir.ends_with(':') { format!("{dir}\\") } else { dir.to_string() };
        return Some(Route::Select { dir, name: name.to_string() });
    }
    let p = a.trim_matches('"');
    pathlike(p).then(|| Route::Folder(p.to_string()))
}

// ---------------------------------------------------------------------------
// Paths the shell must not be trusted with

/// Win32 drops trailing dots and spaces from every name, so such a path can
/// resolve to a sibling ("report." opens "report").
pub fn ambiguous(path: &str) -> bool {
    pathlike(path) && path.split(['\\', '/']).any(|c| c != "." && c != ".." && c.ends_with(['.', ' ']))
}

/// Whether the file system path the shell resolved is the one asked for.
/// Only an 8.3 folder name (as in %TEMP%) may differ from its long form.
pub fn same_item(asked: &str, got: &str) -> bool {
    let trim = |p: &str| p.strip_suffix('\\').unwrap_or(p).to_lowercase();
    let (a, g) = (trim(asked), trim(got));
    let (a, g): (Vec<&str>, Vec<&str>) = (a.split('\\').collect(), g.split('\\').collect());
    let short = |c: &str| !c.ends_with(['.', ' ']) && c.split_once('~').is_some_and(|(_, r)| r.starts_with(|d: char| d.is_ascii_digit()));
    a.len() == g.len() && a.iter().zip(&g).enumerate().all(|(i, (x, y))| x == y || (i + 1 < a.len() && short(x)))
}

/// The `\\?\` form for Win32 file functions: no 260 character limit and no
/// trimming of trailing dots. Paths of other shapes are returned unchanged.
pub fn verbatim(path: &str) -> String {
    let p = path.replace('/', "\\");
    if p.starts_with("\\\\?\\") || p.starts_with("\\\\.\\") || !pathlike(&p) {
        return path.to_string();
    }
    let unc = p.strip_prefix("\\\\");
    let body = unc.unwrap_or(&p);
    // `\\?\` switches off "." and ".." handling, so do it here.
    let floor = if unc.is_some() { 2 } else { 1 };
    let mut parts: Vec<&str> = Vec::new();
    for c in body.split('\\') {
        match c {
            "" | "." => {}
            ".." => {
                if parts.len() > floor {
                    parts.pop();
                }
            }
            c => parts.push(c),
        }
    }
    let mut out = String::from(if unc.is_some() { "\\\\?\\UNC\\" } else { "\\\\?\\" });
    out.push_str(&parts.join("\\"));
    if parts.len() == 1 && unc.is_none() {
        out.push('\\');
    }
    out
}

/// Whether `path` is `dir` or inside it.
pub fn under(path: &str, dir: &str) -> bool {
    let (p, d) = (path.to_lowercase(), dir.trim_end_matches('\\').to_lowercase());
    !d.is_empty() && p.strip_prefix(&d).is_some_and(|rest| rest.is_empty() || rest.starts_with('\\'))
}

// ---------------------------------------------------------------------------
// Lifetime and operations

/// The process ends with its last window, but never under a running copy.
pub fn should_quit(windows: usize, operations: usize) -> bool {
    windows == 0 && operations == 0
}

/// HRESULTs that mean the user cancelled: not worth a message.
pub fn is_cancel(code: i32) -> bool {
    // ERROR_CANCELLED, COPYENGINE_E_USER_CANCELLED, E_ABORT.
    matches!(code as u32, 0x8007_04C7 | 0x8027_0000 | 0x8000_4004)
}

// ---------------------------------------------------------------------------
// Dropping files into a window

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Effect {
    None,
    Copy,
    Move,
}

pub struct Drop<'a> {
    pub sources: &'a [String],
    pub target: &'a str,
    pub can_copy: bool,
    pub can_move: bool,
    /// The source's "Preferred DropEffect".
    pub preferred: Effect,
    /// Spellings of the temporary folder.
    pub temp: &'a [String],
}

impl Drop<'_> {
    fn root(p: &str) -> String {
        let p = p.to_lowercase();
        if let Some(rest) = p.strip_prefix("\\\\") {
            let mut parts = rest.split('\\');
            return format!("\\\\{}\\{}", parts.next().unwrap_or(""), parts.next().unwrap_or(""));
        }
        p.chars().take(2).collect()
    }

    /// Which of (copy, move) make sense here at all.
    pub fn choices(&self) -> (bool, bool) {
        if self.sources.is_empty() || self.sources.iter().any(|s| under(self.target, s)) {
            return (false, false);
        }
        let parent = |p: &str| p.trim_end_matches('\\').rsplit_once('\\').map(|(d, _)| d.to_lowercase()).unwrap_or_default();
        let target = self.target.trim_end_matches('\\').to_lowercase();
        let in_place = self.sources.iter().all(|s| parent(s) == target);
        (self.can_copy, self.can_move && !in_place)
    }

    /// The effect Explorer would pick: Ctrl or Alt copies, Shift moves, then
    /// what the source asks for, else a move on the same volume.
    pub fn effect(&self, copy_key: bool, shift: bool) -> Effect {
        let (copy, mv) = self.choices();
        let temporary = self.sources.iter().any(|s| self.temp.iter().any(|t| under(s, t)));
        let want = if copy_key {
            Effect::Copy
        } else if shift {
            Effect::Move
        } else if temporary {
            // Archive and mail programs hand out files they still own.
            Effect::Copy
        } else if self.preferred != Effect::None {
            self.preferred
        } else if self.sources.iter().all(|s| Self::root(s) == Self::root(self.target)) {
            Effect::Move
        } else {
            Effect::Copy
        };
        match want {
            Effect::Move if mv => Effect::Move,
            Effect::Copy if copy => Effect::Copy,
            // A move the source does not allow becomes a copy, but a move
            // into the same folder stays nothing.
            Effect::Move if copy && !self.can_move => Effect::Copy,
            _ => Effect::None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explorer_requests() {
        assert_eq!(route("C:\\Windows\\explorer.exe", ""), Some(Route::Home));
        assert_eq!(route("explorer.exe", "/select,\"C:\\Users\\a\\b.txt\""), Some(Route::Select { dir: "C:\\Users\\a".into(), name: "b.txt".into() }));
        assert_eq!(route("explorer.exe", "/select,\"D:\\x\""), Some(Route::Select { dir: "D:\\".into(), name: "x".into() }));
        assert_eq!(route("explorer.exe", "\"C:\\Users\""), Some(Route::Folder("C:\\Users".into())));
        assert_eq!(route("explorer.exe", "shell:RecycleBinFolder"), None);
        assert_eq!(route("explorer.exe", "/e,::{20D04FE0-3AEA-1069-A2D8-08002B30309D}"), None);
    }

    #[test]
    fn plain_targets() {
        assert_eq!(route("C:\\Users\\a\\Downloads", ""), Some(Route::Folder("C:\\Users\\a\\Downloads".into())));
        assert_eq!(route("\\\\nas\\share", ""), Some(Route::Folder("\\\\nas\\share".into())));
        assert_eq!(route("shell:RecycleBinFolder", ""), None);
        assert_eq!(route("https://example.com", ""), None);
        assert_eq!(route("ms-settings:", ""), None);
        assert_eq!(route("\\\\?\\C:\\x", ""), None);
    }

    #[test]
    fn trailing_dots_and_spaces_are_ambiguous() {
        assert!(ambiguous("C:\\a\\report."));
        assert!(ambiguous("C:\\dir \\x.txt"));
        assert!(!ambiguous("C:\\a\\.gitignore"));
        assert!(!ambiguous("shell:RecycleBinFolder"));
        assert!(same_item("C:\\Users\\Me\\a.txt", "c:\\users\\me\\A.TXT"));
        assert!(same_item("C:\\", "C:\\"));
        assert!(!same_item("C:\\a\\report.", "C:\\a\\report"));
        assert!(!same_item("C:\\a \\x", "C:\\a\\x"));
        assert!(same_item("C:\\Users\\ANNA~1\\Temp\\f", "C:\\Users\\annabel\\Temp\\f"));
        assert!(!same_item("C:\\x\\LONGNA~1", "C:\\x\\longname"));
    }

    #[test]
    fn verbatim_paths() {
        assert_eq!(verbatim("C:\\"), "\\\\?\\C:\\");
        assert_eq!(verbatim("C:"), "\\\\?\\C:\\");
        assert_eq!(verbatim("C:/a/./b/../c."), "\\\\?\\C:\\a\\c.");
        assert_eq!(verbatim("C:\\..\\x"), "\\\\?\\C:\\x");
        assert_eq!(verbatim("\\\\nas\\share\\d\\"), "\\\\?\\UNC\\nas\\share\\d");
        assert_eq!(verbatim("\\\\?\\C:\\x"), "\\\\?\\C:\\x");
        assert_eq!(verbatim("shell:RecycleBinFolder"), "shell:RecycleBinFolder");
    }

    #[test]
    fn quits_only_when_nothing_is_running() {
        assert!(should_quit(0, 0));
        assert!(!should_quit(0, 1));
        assert!(!should_quit(1, 0));
        assert!(is_cancel(0x8007_04C7u32 as i32));
        assert!(!is_cancel(0x8007_0005u32 as i32));
    }

    fn dropped<'a>(sources: &'a [String], target: &'a str, preferred: Effect, temp: &'a [String]) -> Drop<'a> {
        Drop { sources, target, can_copy: true, can_move: true, preferred, temp }
    }

    #[test]
    fn drop_effects() {
        let temp = ["C:\\Users\\a\\AppData\\Local\\Temp\\".to_string()];
        let f = ["C:\\d\\f".to_string()];
        assert_eq!(dropped(&f, "C:\\e", Effect::None, &temp).effect(false, false), Effect::Move);
        assert_eq!(dropped(&f, "D:\\e", Effect::None, &temp).effect(false, false), Effect::Copy);
        assert_eq!(dropped(&f, "C:\\e", Effect::Copy, &temp).effect(false, false), Effect::Copy);
        assert_eq!(dropped(&f, "C:\\e", Effect::Copy, &temp).effect(false, true), Effect::Move);
        assert_eq!(dropped(&f, "C:\\d", Effect::None, &temp).effect(false, false), Effect::None);
        assert_eq!(dropped(&f, "C:\\d", Effect::None, &temp).choices(), (true, false));
        let t = ["C:\\Users\\a\\AppData\\Local\\Temp\\z\\f".to_string()];
        assert_eq!(dropped(&t, "C:\\e", Effect::None, &temp).effect(false, false), Effect::Copy);
        let dir = ["C:\\d".to_string()];
        assert_eq!(dropped(&dir, "C:\\d\\sub", Effect::None, &temp).choices(), (false, false));
        assert_eq!(dropped(&dir, "C:\\data", Effect::None, &temp).effect(false, false), Effect::Move);
        let copy_only = Drop { can_move: false, ..dropped(&f, "C:\\e", Effect::None, &temp) };
        assert_eq!(copy_only.effect(false, false), Effect::Copy);
    }
}
