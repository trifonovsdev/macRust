//! A disposable Windows test process that never opens a window or changes settings.

use std::time::{Duration, Instant};

fn main() -> std::io::Result<()> {
    let exe = std::env::current_exe()?;
    let dir = exe.parent().expect("test executable directory");
    let args: Vec<_> = std::env::args().skip(1).collect();
    // Keep the 0.8.2 release's original old-version case and also
    // verify the 0.8.3 release check's real predecessor.
    if let [flag, from] = args.as_slice()
        && flag == "--updated-from"
        && matches!(from.as_str(), "0.8.1" | "0.8.2")
    {
        return std::fs::write(dir.join("relaunched"), from);
    } else if args != ["--hold-test-image"] {
        return Err(std::io::Error::other("unknown fixture invocation"));
    }
    std::fs::write(dir.join("old-running"), b"ready")?;
    let end = Instant::now() + Duration::from_secs(20);
    while Instant::now() < end {
        if dir.join("release-old").is_file() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    Err(std::io::Error::other("fixture was not released"))
}
