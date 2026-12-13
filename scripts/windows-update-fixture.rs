//! A disposable Windows test process that never opens a window or changes settings.

use std::time::{Duration, Instant};

fn main() -> std::io::Result<()> {
    let exe = std::env::current_exe()?;
    let dir = exe.parent().expect("test executable directory");
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args == ["--updated-from", "0.8.1"] {
        return std::fs::write(dir.join("relaunched"), "0.8.1");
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
