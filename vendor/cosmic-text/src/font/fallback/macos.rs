// SPDX-License-Identifier: MIT OR Apache-2.0

use unicode_script::Script;

use super::Fallback;

/// A platform-specific font fallback list, for `MacOS`.
#[derive(Debug)]
pub struct PlatformFallback;

impl Fallback for PlatformFallback {
    fn common_fallback(&self) -> &'static [&'static str] {
        common_fallback()
    }

    fn forbidden_fallback(&self) -> &'static [&'static str] {
        forbidden_fallback()
    }

    fn script_fallback(
        &self,
        script: unicode_script::Script,
        locale: &str,
    ) -> &'static [&'static str] {
        script_fallback(script, locale)
    }
}

// Fallbacks to use after any script specific fallbacks
fn common_fallback() -> &'static [&'static str] {
    &[
        ".SF NS",
        "Menlo",
        "Apple Color Emoji",
        "Geneva",
        "Arial Unicode MS",
    ]
}

// Fallbacks to never use
fn forbidden_fallback() -> &'static [&'static str] {
    &[".LastResort"]
}

fn han_unification(locale: &str) -> &'static [&'static str] {
    // zgx patch: by the tag's language and region (`han_region`), not the bare tag alone.
    match super::han_region(locale) {
        // Japan
        "ja" => &["Hiragino Sans"],
        // Korea
        "ko" => &["Apple SD Gothic Neo"],
        // zgx: Heiti after PingFang, should PingFang not load (macOS 26
        // keeps it outside the font directories: `load_pingfang`). With
        // neither, Han fell to Arial Unicode MS's forms whatever the Chinese.
        // Hong Kong
<<<<<<< HEAD
        // zgx patch: macOS 11 and later keep PingFang among FontServices'
        // reserved fonts, in outlines (`hvgl`) a font database neither
        // lists nor can draw; the Hiragino and Heiti faces after it ship
        // with the system as ordinary fonts.
||||||| d919995ea
        "zh-HK" => &["PingFang HK"],
=======
>>>>>>> v0.4.1
        "zh-HK" => &["PingFang HK", "Heiti TC"],
        // Taiwan
        "zh-TW" => &["PingFang TC", "Heiti TC"],
        // Simplified Chinese is the default (also catches "zh-CN" for China)
<<<<<<< HEAD
        _ => &["PingFang SC", "Hiragino Sans GB", "Heiti SC"],
||||||| d919995ea
        _ => &["PingFang SC"],
=======
        _ => &["PingFang SC", "Heiti SC"],
>>>>>>> v0.4.1
    }
}

// Fallbacks to use per script
fn script_fallback(script: Script, locale: &str) -> &'static [&'static str] {
    //TODO: abstract style (sans/serif/monospaced)
    //TODO: pull more data from about:config font.name-list.sans-serif in Firefox
    match script {
        Script::Adlam => &["Noto Sans Adlam"],
        // zgx patch: Urdu in its Nastaliq where the interface is Urdu; the system's Arabic UI face otherwise.
        Script::Arabic if locale.starts_with("ur") => &["Noto Nastaliq Urdu", "Geeza Pro"],
        Script::Arabic => &["SF Arabic", "Geeza Pro"],
        Script::Armenian => &["Noto Sans Armenian"],
        Script::Bengali => &["Bangla MN", "Bangla Sangam MN"],
        Script::Buhid => &["Noto Sans Buhid"],
        Script::Canadian_Aboriginal => &["Euphemia UCAS"],
        Script::Chakma => &["Noto Sans Chakma"],
        Script::Devanagari => &["Kohinoor Devanagari", "Devanagari Sangam MN"],
        Script::Ethiopic => &["Kefa"],
        Script::Gothic => &["Noto Sans Gothic"],
        Script::Grantha => &["Grantha Sangam MN"],
        Script::Gujarati => &["Gujarati Sangam MN"],
        Script::Gurmukhi => &["Gurmukhi Sangam MN"],
        Script::Han => han_unification(locale),
        Script::Hangul => han_unification("ko"),
        Script::Hanunoo => &["Noto Sans Hanunoo"],
        Script::Hebrew => &["SF Hebrew", "Arial Hebrew", "Arial"],
        Script::Hiragana => han_unification("ja"),
        Script::Javanese => &["Noto Sans Javanese"],
        Script::Kannada => &["Noto Sans Kannada"],
        Script::Katakana => han_unification("ja"),
        Script::Khmer => &["Khmer Sangam MN"],
        Script::Lao => &["Lao Sangam MN"],
        Script::Malayalam => &["Malayalam Sangam MN"],
        Script::Mongolian => &["Noto Sans Mongolian"],
        Script::Myanmar => &["Noto Sans Myanmar"],
        Script::Oriya => &["Noto Sans Oriya"],
        Script::Sinhala => &["Sinhala Sangam MN"],
        Script::Syriac => &["Noto Sans Syriac"],
        Script::Tagalog => &["Noto Sans Tagalog"],
        Script::Tagbanwa => &["Noto Sans Tagbanwa"],
        Script::Tai_Le => &["Noto Sans Tai Le"],
        Script::Tai_Tham => &["Noto Sans Tai Tham"],
        Script::Tai_Viet => &["Noto Sans Tai Viet"],
        Script::Tamil => &["InaiMathi"],
        Script::Telugu => &["Telugu Sangam MN"],
        Script::Thaana => &["Noto Sans Thaana"],
        Script::Thai => &["Thonburi", "Ayuthaya"],
        Script::Tibetan => &["Kailasa"],
        Script::Tifinagh => &["Noto Sans Tifinagh"],
        Script::Vai => &["Noto Sans Vai"],
        //TODO: Use han_unification?
        Script::Yi => &["Noto Sans Yi", "PingFang SC"],
        _ => &[],
    }
}
