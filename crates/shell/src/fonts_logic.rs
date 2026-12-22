//! Which system fonts stand in for the scripts the bundled faces lack.

use macrust_ui::text::Script;

/// Fonts every process loads at start: symbols, plus Arabic and Hebrew.
pub const ALWAYS: [&str; 2] = ["segoeui.ttf", "seguisym.ttf"];

const SIMPLIFIED: &[&str] = &["msyh.ttc", "simsun.ttc"];
const TRADITIONAL: &[&str] = &["msjh.ttc", "mingliu.ttc"];
const JAPANESE: &[&str] = &["YuGothM.ttc", "msgothic.ttc", "meiryo.ttc"];
const KOREAN: &[&str] = &["malgun.ttf", "gulim.ttc"];

/// Font groups for `script`, best first; of each group the first file that
/// opens is used (face 0). `lang` is the Windows UI language id.
pub fn groups(script: Script, lang: u16) -> Vec<&'static [&'static str]> {
    let primary = lang & 0x3ff;
    match script {
        // One ideograph looks different in each of these countries, and no
        // one of the fonts has every ideograph: the language's own first,
        // then Simplified Chinese for the rest.
        Script::Han => match (primary, lang >> 10) {
            (0x11, _) => vec![JAPANESE, SIMPLIFIED],
            (0x12, _) => vec![KOREAN, SIMPLIFIED],
            // Taiwan, Hong Kong, Macao (and the neutral Traditional id).
            (0x04, 1 | 3 | 5 | 31) => vec![TRADITIONAL, SIMPLIFIED],
            _ => vec![SIMPLIFIED, JAPANESE],
        },
        Script::Kana => vec![JAPANESE],
        Script::Hangul => vec![KOREAN],
        Script::Thai => vec![&["LeelawUI.ttf", "tahoma.ttf"]],
        Script::Emoji => vec![&["seguiemj.ttf"]],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn han_follows_the_system_language() {
        for (lang, first) in [(0x0804, "msyh.ttc"), (0x0404, "msjh.ttc"), (0x0C04, "msjh.ttc"), (0x0411, "YuGothM.ttc"), (0x0412, "malgun.ttf"), (0x0409, "msyh.ttc"), (0x0419, "msyh.ttc")] {
            assert_eq!(groups(Script::Han, lang)[0][0], first, "{lang:#x}");
        }
    }
}
