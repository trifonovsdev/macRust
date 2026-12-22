//! How often live glass looks at the screen: fast while the screen changes,
//! slower once it has been still, since every look is a wakeup.

/// 30 Hz is smooth enough for what moves behind glass.
pub const LIVE_MS: u32 = 33;
pub const STILL_MS: u32 = 100;
/// Unchanged looks before slowing down: about half a second.
const STILL_AFTER: u32 = 12;

pub fn interval(quiet: u32) -> u32 {
    if quiet < STILL_AFTER { LIVE_MS } else { STILL_MS }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_still_screen_is_looked_at_less_often() {
        assert_eq!(interval(0), LIVE_MS);
        assert_eq!(interval(STILL_AFTER - 1), LIVE_MS);
        assert_eq!(interval(STILL_AFTER), STILL_MS);
        assert_eq!(interval(u32::MAX), STILL_MS);
    }
}
