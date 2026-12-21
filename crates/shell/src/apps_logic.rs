//! When two program paths mean the same app.

/// Where Windows keeps copies of one program ("notepad.exe" is in all three).
fn system_copy(path: &str, windir: &str) -> Option<String> {
    let rest = path.to_lowercase().strip_prefix(&windir.trim_end_matches('\\').to_lowercase())?.strip_prefix('\\')?.to_string();
    let name = rest.strip_prefix("system32\\").or_else(|| rest.strip_prefix("syswow64\\")).unwrap_or(&rest);
    (!name.contains('\\')).then(|| name.to_string())
}

pub fn same_exe(a: &str, b: &str, windir: &str) -> bool {
    a.eq_ignore_ascii_case(b) || system_copy(a, windir).is_some_and(|n| system_copy(b, windir) == Some(n))
}

#[cfg(test)]
mod tests {
    use super::same_exe;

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
