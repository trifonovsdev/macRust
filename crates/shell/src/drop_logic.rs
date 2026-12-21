//! Decisions for files dropped on the Dock.

/// What the item under the pointer does with files.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Target {
    App,
    Trash,
    Downloads,
}

/// The DROPEFFECT values.
pub const NONE: u32 = 0;
pub const COPY: u32 = 1;
pub const MOVE: u32 = 2;
pub const LINK: u32 = 4;

fn folded(p: &str) -> String {
    p.trim_end_matches('\\').to_lowercase()
}

/// A drive-letter path below the drive's root: the only kind that is recycled
/// or moved. Shares have no Recycle Bin.
fn below_a_drive(p: &str) -> bool {
    let b = p.trim_end_matches('\\').as_bytes();
    b.len() > 3 && b[0].is_ascii_alphabetic() && &b[1..3] == b":\\"
}

/// The effect to offer for `sources` over `target`; `allowed` is what the drag
/// source permits, `downloads` the Downloads folder.
pub fn effect(target: Target, sources: &[String], downloads: &str, allowed: u32) -> u32 {
    if sources.is_empty() {
        return NONE;
    }
    let pick = |wanted: &[u32]| wanted.iter().copied().find(|w| allowed & w != 0).unwrap_or(NONE);
    match target {
        Target::App => pick(&[LINK, COPY]),
        Target::Trash if sources.iter().all(|s| below_a_drive(s)) => pick(&[MOVE]),
        Target::Trash => NONE,
        Target::Downloads => {
            let into = folded(downloads);
            // Neither the folder itself nor one holding it can go inside it.
            let loops = sources.iter().any(|s| {
                let s = folded(s);
                into == s || into.starts_with(&format!("{s}\\"))
            });
            let there = sources.iter().all(|s| folded(s).rsplit_once('\\').is_some_and(|(dir, _)| dir == into));
            if into.is_empty() || loops || there { NONE } else { pick(&[MOVE, COPY]) }
        }
    }
}

/// The command line that hands `paths` to a program; `None` when it would not
/// fit into one.
pub fn command_args(paths: &[String]) -> Option<String> {
    // CreateProcess takes 32767 characters, the program's own path included.
    const MAX: usize = 32_000;
    let mut out = String::new();
    for p in paths {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push('"');
        out.push_str(p);
        // A trailing backslash would escape the closing quote.
        let slashes = p.len() - p.trim_end_matches('\\').len();
        out.extend(std::iter::repeat_n('\\', slashes));
        out.push('"');
    }
    (out.encode_utf16().count() <= MAX).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(p: &[&str]) -> Vec<String> {
        p.iter().map(|s| s.to_string()).collect()
    }

    const DL: &str = r"C:\Users\me\Downloads";

    #[test]
    fn apps_open_without_touching_the_files() {
        let f = paths(&[r"C:\a.txt"]);
        assert_eq!(effect(Target::App, &f, DL, COPY | MOVE | LINK), LINK);
        assert_eq!(effect(Target::App, &f, DL, COPY | MOVE), COPY);
        assert_eq!(effect(Target::App, &f, DL, MOVE), NONE);
        assert_eq!(effect(Target::App, &[], DL, COPY), NONE);
    }

    #[test]
    fn the_trash_takes_only_what_can_be_recycled() {
        assert_eq!(effect(Target::Trash, &paths(&[r"C:\a.txt", r"D:\dir\"]), DL, COPY | MOVE), MOVE);
        for bad in [r"C:\", r"\\server\share\a.txt", "::{645FF040}"] {
            assert_eq!(effect(Target::Trash, &paths(&[bad]), DL, MOVE), NONE, "{bad}");
        }
        assert_eq!(effect(Target::Trash, &paths(&[r"C:\a.txt"]), DL, COPY), NONE);
    }

    #[test]
    fn downloads_moves_but_never_into_itself() {
        let go = |p: &str| effect(Target::Downloads, &paths(&[p]), DL, COPY | MOVE);
        assert_eq!(go(r"C:\a.txt"), MOVE);
        assert_eq!(go(r"C:\Users\me\downloads\a.txt"), NONE);
        assert_eq!(go(r"C:\Users\me\Downloads\sub\a.txt"), MOVE);
        assert_eq!(go(DL), NONE);
        assert_eq!(go(r"C:\Users\me"), NONE);
        assert_eq!(effect(Target::Downloads, &paths(&[r"C:\a.txt"]), DL, COPY), COPY);
    }

    #[test]
    fn arguments_are_quoted() {
        assert_eq!(command_args(&paths(&[r"C:\a b.txt", r"D:\"])).as_deref(), Some(r#""C:\a b.txt" "D:\\""#));
        assert_eq!(command_args(&paths(&[&"x".repeat(40_000)])), None);
    }
}
