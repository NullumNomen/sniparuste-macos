//! The two interface languages. Both texts stand side by side where they are used.

use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Language {
    /// Follows the display language of the system.
    Auto,
    Zh,
    En,
}

impl Language {
    /// Value in the config file and name in the settings, readable to everyone.
    pub const ALL: [(Language, &str, &str); 3] =
        [(Language::Auto, "auto", "自动 / Auto"), (Language::Zh, "zh", "中文"), (Language::En, "en", "English")];
}

static ENGLISH: AtomicBool = AtomicBool::new(false);

/// Whether a language tag such as "zh-Hans-CN" means any kind of Chinese.
fn is_chinese(tag: &str) -> bool {
    matches!(tag.split(['-', '_']).next(), Some("zh" | "yue"))
}

fn system_is_chinese() -> bool {
    let first = objc2_foundation::NSLocale::preferredLanguages().firstObject();
    first.is_some_and(|l| is_chinese(&l.to_string()))
}

pub fn apply(l: Language) {
    let english = match l {
        Language::Auto => !system_is_chinese(),
        Language::Zh => false,
        Language::En => true,
    };
    ENGLISH.store(english, Ordering::Relaxed);
}

pub fn english() -> bool {
    ENGLISH.load(Ordering::Relaxed)
}

/// The text for the current language. Call it when the text is shown.
pub fn tr(zh: &'static str, en: &'static str) -> &'static str {
    if english() {
        en
    } else {
        zh
    }
}

/// Like `tr`, for two format strings sharing their arguments.
macro_rules! trf {
    ($zh:literal, $en:literal, $($arg:expr),+) => {
        if $crate::lang::english() { format!($en, $($arg),+) } else { format!($zh, $($arg),+) }
    };
}
pub(crate) use trf;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::annot::Kind;
    use crate::canvas::{measure, Font};
    use crate::toolbar::{Action, Btn, Tool, TOOLS};

    #[test]
        fn auto_rule() {
        assert!(["zh-Hans-CN", "zh-Hant-TW", "zh", "yue-Hant-HK"].into_iter().all(is_chinese));
        assert!(!["en-US", "ja-JP", "ko", "de", ""].into_iter().any(is_chinese));
    }

    /// The only test that switches the language, which all threads share.
    #[test]
    fn switching_and_hint_widths() {
        let mut hints = TOOLS.map(Btn::Tool).to_vec();
        hints.extend([Action::Cancel, Action::Save, Action::Pin, Action::Copy].map(Btn::Act));
        hints.extend([Btn::Undo, Btn::Redo, Btn::Color(0)]);
        hints.extend([false, true].map(Btn::Ellipse));
        hints.extend([Kind::Smear, Kind::Mosaic, Kind::Smudge].map(Btn::Hide));
        hints.extend([0, 1, 2].map(Btn::Size));
        for (l, arrow) in [(Language::En, "Arrow  2"), (Language::Zh, "箭头  2")] {
            apply(l);
            assert_eq!(Btn::Tool(Tool::Arrow).hint(), arrow);
            assert_eq!(trf!("{} 个", "{} items", 3), if l == Language::En { "3 items" } else { "3 个" });
            for scale in [1.0f32, 1.25, 1.5, 2.0, 3.0] {
                // The sizes used by the overlay.
                let (font, room) = (Font::new((13.0 * scale).round() as i32), (116.0 * scale).round() as i32);
                for b in &hints {
                    assert!(measure(&font, b.hint()).0 <= room, "{} at {scale}", b.hint());
                }
            }
        }
    }
}
