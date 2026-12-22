//! When two program paths or ids mean the same app.

/// Where Windows keeps copies of one program ("notepad.exe" is in all three).
fn system_copy(path: &str, windir: &str) -> Option<String> {
    let rest = path.to_lowercase().strip_prefix(&windir.trim_end_matches('\\').to_lowercase())?.strip_prefix('\\')?.to_string();
    let name = rest.strip_prefix("system32\\").or_else(|| rest.strip_prefix("syswow64\\")).unwrap_or(&rest);
    (!name.contains('\\')).then(|| name.to_string())
}

pub fn same_exe(a: &str, b: &str, windir: &str) -> bool {
    a.eq_ignore_ascii_case(b) || system_copy(a, windir).is_some_and(|n| system_copy(b, windir) == Some(n))
}

/// Whether the Start entry `id` (the part after `shell:AppsFolder\`) named
/// `entry` is the running program. Ids are an AppUserModelID, or for many
/// desktop programs `{known folder}\path\program.exe`.
pub fn same_app(id: &str, entry: &str, aumid: Option<&str>, exe: &str, name: &str) -> bool {
    if aumid.is_some_and(|a| a.eq_ignore_ascii_case(id)) {
        return true;
    }
    if let Some((_, tail)) = id.split_once("}\\") {
        return exe.to_lowercase().ends_with(&format!("\\{}", tail.to_lowercase()));
    }
    !name.is_empty() && name.to_lowercase() == entry.to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::{same_app, same_exe};

    #[test]
    fn a_start_entry_is_matched_to_its_running_program() {
        let exe = r"C:\Windows\System32\mspaint.exe";
        assert!(same_app("Microsoft.Paint_8wekyb!App", "Paint", Some("microsoft.paint_8wekyb!app"), exe, ""));
        assert!(same_app(r"{1AC14E77-02E7}\mspaint.exe", "Paint", None, exe, "x"));
        assert!(!same_app(r"{1AC14E77-02E7}\paint.exe", "Paint", None, exe, "Paint"));
        assert!(same_app("Chrome", "Google Chrome", None, r"C:\c\chrome.exe", "google chrome"));
        assert!(!same_app("Chrome", "Google Chrome", None, r"C:\c\chrome.exe", ""));
    }

    #[test]
    fn copies_in_the_windows_folder_are_one_app() {
        let w = r"C:\Windows";
        assert!(same_exe(r"C:\Windows\notepad.exe", r"c:\windows\System32\Notepad.exe", w));
        assert!(same_exe(r"D:\a.exe", r"d:\A.EXE", w));
        assert!(!same_exe(r"C:\Windows\notepad.exe", r"C:\Tools\notepad.exe", w));
        assert!(!same_exe(r"C:\Windows\notepad.exe", r"C:\Windows\System32\mspaint.exe", w));
        assert!(!same_exe(r"C:\Windows\System32\x\a.exe", r"C:\Windows\a.exe", w));
        assert!(!same_exe(r"C:\WindowsOld\a.exe", r"C:\Windows\a.exe", w));
    }
}
