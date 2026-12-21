//! Changing one key of settings.txt without rewriting what the user wrote.

/// `text` with `key = value`: every line that sets the key is updated, else one
/// is appended. Other keys, comments and line endings stay as they are.
pub fn set_key(text: &str, key: &str, value: &str) -> String {
    let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let line = format!("{key} = {value}");
    let mut found = false;
    let mut out = String::with_capacity(text.len() + line.len() + 2);
    for part in text.split_inclusive('\n') {
        let body = part.trim_end_matches(['\r', '\n']);
        if body.split_once('=').is_some_and(|(k, _)| k.trim() == key) {
            out.push_str(&line);
            out.push_str(&part[body.len()..]);
            found = true;
        } else {
            out.push_str(part);
        }
    }
    if !found {
        if !out.is_empty() && !out.ends_with('\n') {
            out.push_str(eol);
        }
        out.push_str(&line);
        out.push_str(eol);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::set_key;

    #[test]
    fn only_the_key_changes() {
        let t = "# mine\r\nversion = 7\r\nmagnification=true\r\nfuture_key = 3\r\n# magnification = note\r\n";
        assert_eq!(
            set_key(t, "magnification", "false"),
            "# mine\r\nversion = 7\r\nmagnification = false\r\nfuture_key = 3\r\n# magnification = note\r\n"
        );
    }

    #[test]
    fn a_missing_key_is_appended() {
        assert_eq!(set_key("a = 1", "dock_autohide", "true"), "a = 1\ndock_autohide = true\n");
        assert_eq!(set_key("", "dock_autohide", "true"), "dock_autohide = true\n");
    }

    #[test]
    fn repeated_keys_all_change() {
        assert_eq!(set_key("k = 1\nk = 2\n", "k", "3"), "k = 3\nk = 3\n");
    }
}
