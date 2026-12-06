// SPDX-License-Identifier: MIT OR Apache-2.0

use alloc::borrow::ToOwned;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::{mem, ops::Range};
use fontdb::Family;
use unicode_script::Script;

use crate::{BuildHasher, Font, FontMatchKey, FontSystem, HashMap, ShapeBuffer};

#[cfg(not(any(all(unix, not(target_os = "android")), target_os = "windows")))]
#[path = "other.rs"]
mod platform;

#[cfg(target_os = "macos")]
#[path = "macos.rs"]
mod platform;

#[cfg(all(unix, not(any(target_os = "android", target_os = "macos"))))]
#[path = "unix.rs"]
mod platform;

#[cfg(target_os = "windows")]
#[path = "windows.rs"]
mod platform;

/// The `Fallback` trait allows for configurable font fallback lists to be set during construction of the [`FontSystem`].
///
/// A custom fallback list can be added via the [`FontSystem::new_with_locale_and_db_and_fallback`] constructor.
///
/// A default implementation is provided by the [`PlatformFallback`] struct, which encapsulates the target platform's pre-configured fallback lists.
///
/// ```rust
/// # use unicode_script::Script;
/// # use cosmic_text::{Fallback, FontSystem};
/// struct MyFallback;
/// impl Fallback for MyFallback {
///     fn common_fallback(&self) -> &[&'static str] {
///         &[
///             "Segoe UI",
///             "Segoe UI Emoji",
///             "Segoe UI Symbol",
///             "Segoe UI Historic",
///         ]
///     }
///
///     fn forbidden_fallback(&self) -> &[&'static str] {
///         &[]
///     }
///
///     fn script_fallback(&self, script: Script, locale: &str) -> &[&'static str] {
///         match script {
///             Script::Adlam => &["Ebrima"],
///             Script::Bengali => &["Nirmala UI"],
///             Script::Canadian_Aboriginal => &["Gadugi"],
///             // ...
///             _ => &[],
///        }
///     }
/// }
///
/// let locale = "en-US".to_string();
/// let db = fontdb::Database::new();
/// let font_system = FontSystem::new_with_locale_and_db_and_fallback(locale, db, MyFallback);
/// ```
pub trait Fallback: Send + Sync {
    /// Fallbacks to use after any script specific fallbacks
    fn common_fallback(&self) -> &[&'static str];

    /// Fallbacks to never use
    fn forbidden_fallback(&self) -> &[&'static str];

    /// Fallbacks to use per script
    fn script_fallback(&self, script: Script, locale: &str) -> &[&'static str];
}

/// zgx patch: which Han forms a locale reads ("ja", "ko", "zh-HK", "zh-TW", else "zh-CN"), from a whole tag: the
/// lists matched the bare language only, so "ja-JP", "zh-Hant" or "ko-KR" all took the Simplified Chinese font.
pub(crate) fn han_region(locale: &str) -> &'static str {
    let lower = locale.to_ascii_lowercase().replace('_', "-");
    let mut parts = lower.split('-');
    match parts.next().unwrap_or_default() {
        "ja" => "ja",
        "ko" => "ko",
        "zh" => {
            let rest: Vec<&str> = parts.collect();
            if rest.contains(&"hk") || rest.contains(&"mo") {
                "zh-HK"
            } else if rest.contains(&"hant") || rest.contains(&"tw") {
                "zh-TW"
            } else {
                "zh-CN"
            }
        }
        _ => "zh-CN",
    }
}

/// zgx patch: a CJK letter: Han, kana, Hangul or Bopomofo.
fn is_cjk_letter(c: char) -> bool {
    use unicode_script::UnicodeScript;
    matches!(
        c.script(),
        Script::Han | Script::Hiragana | Script::Katakana | Script::Hangul | Script::Bopomofo
    )
}

/// zgx patch: a character a CJK face draws in its own style: a CJK letter,
/// or CJK punctuation, sound marks, enclosed and fullwidth forms (Common in
/// Unicode's scripts, so no script's fallback took them: the kaomoji's ゜ came
/// from Arial Unicode beside kana from Hiragino Sans).
pub(crate) fn is_cjk(c: char) -> bool {
    matches!(
        c,
        '\u{2E80}'..='\u{2FDF}'
            | '\u{3000}'..='\u{33FF}'
            | '\u{FE30}'..='\u{FE4F}'
            | '\u{FF00}'..='\u{FFEF}'
    ) || (!c.is_ascii() && is_cjk_letter(c))
}

/// zgx patch: the region ("zh-CN", "zh-TW", "zh-HK", "ja", "ko") whose CJK
/// face draws a line's CJK text, as one face: each script fell back to its own
/// family, so a Chinese title with a kaomoji took its Han from Hiragino Sans GB,
/// its kana from Hiragino Sans and its ゜ from Arial Unicode, at different
/// weights. The first of these whose face has every CJK letter of the line:
/// Hangul's (Korean), the interface language's, kana's (Japanese), then
/// Chinese. A Japanese face lacks simplified forms (哔), which then came from
/// another face within the word.
pub(crate) fn cjk_region(font_system: &mut FontSystem, line: &str) -> &'static str {
    font_system.sync_locale();
    font_system.ensure_family_index();
    // Enough of a long line to judge it by; the faces' coverage is checked
    // against these.
    let mut letters = String::new();
    let (mut kana, mut hangul) = (false, false);
    for c in line.chars().filter(|c| !c.is_ascii() && is_cjk_letter(*c)).take(256) {
        use unicode_script::UnicodeScript;
        match c.script() {
            Script::Hiragana | Script::Katakana => kana = true,
            Script::Hangul => hangul = true,
            _ => (),
        }
        letters.push(c);
    }
    let locale = font_system.locale().to_ascii_lowercase();
    let cjk_locale = ["ja", "ko", "zh"]
        .iter()
        .any(|lang| locale.split(['-', '_']).next() == Some(*lang));
    let mut candidates: Vec<&'static str> = Vec::with_capacity(8);
    if hangul {
        candidates.push("ko");
    }
    if cjk_locale {
        candidates.push(han_region(&locale));
    }
    if kana {
        candidates.push("ja");
    }
    candidates.extend([han_region(&locale), "zh-CN", "zh-TW", "zh-HK", "ja", "ko"]);
    let mut first = None;
    let mut tried: Vec<&'static str> = Vec::with_capacity(8);
    for region in candidates {
        if tried.contains(&region) {
            continue;
        }
        tried.push(region);
        let Some(id) = font_system
            .dyn_fallback
            .script_fallback(Script::Han, region)
            .iter()
            .find_map(|family| font_system.faces_in_family(family).first().copied())
        else {
            continue;
        };
        first.get_or_insert(region);
        if covers(font_system, id, &letters) {
            return region;
        }
    }
    first.unwrap_or_else(|| han_region(&locale))
}

#[cfg(feature = "swash")]
fn covers(font_system: &mut FontSystem, id: fontdb::ID, letters: &str) -> bool {
    font_system.get_font(id, fontdb::Weight::NORMAL).is_some_and(|font| {
        let charmap = font.as_swash().charmap();
        letters.chars().all(|c| charmap.map(c) != 0)
    })
}

#[cfg(not(feature = "swash"))]
fn covers(_: &mut FontSystem, _: fontdb::ID, _: &str) -> bool {
    true
}

/// zgx patch: how near a face's weight is to the one wanted, as CSS matches
/// weights (lower is nearer): from 400 to 500 the heavier faces up to 500,
/// then the lighter, then the heavier; below 400 lighter first; above 500
/// heavier first. A CJK family has few weights (Hiragino Sans GB 300 and 600,
/// Heiti SC 300 and 400): 500 text took its Han at 600, bolder than the text.
fn weight_rank(face: u16, ideal: u16) -> (u8, u16) {
    let lighter = (2, ideal.saturating_sub(face));
    let heavier = (3, face.saturating_sub(ideal));
    if face == ideal {
        (0, 0)
    } else if (400..=500).contains(&ideal) {
        if face > ideal && face <= 500 {
            (1, face - ideal)
        } else if face < ideal {
            lighter
        } else {
            heavier
        }
    } else if ideal < 400 {
        if face < ideal { (1, ideal - face) } else { heavier }
    } else if face > ideal {
        (1, face - ideal)
    } else {
        lighter
    }
}

#[derive(Debug, Default)]
pub struct Fallbacks {
    lists: Vec<&'static str>,
    common_fallback_range: Range<usize>,
    forbidden_fallback_range: Range<usize>,
    // PERF: Consider using NoHashHasher since Script is just an integer
    script_fallback_ranges: HashMap<Script, Range<usize>>,
    locale: String,
}

impl Fallbacks {
    pub(crate) fn new(fallbacks: &dyn Fallback, scripts: &[Script], locale: &str) -> Self {
        let common_fallback = fallbacks.common_fallback();

        let forbidden_fallback = fallbacks.forbidden_fallback();

        let mut lists =
            Vec::with_capacity(common_fallback.len() + forbidden_fallback.len() + scripts.len());

        let mut index = lists.len();
        let mut new_range = |lists: &Vec<&str>| {
            let old_index = index;
            index = lists.len();
            old_index..index
        };

        lists.extend_from_slice(common_fallback);
        let common_fallback_range = new_range(&lists);

        lists.extend_from_slice(forbidden_fallback);
        let forbidden_fallback_range = new_range(&lists);

        let mut script_fallback_ranges =
            HashMap::with_capacity_and_hasher(scripts.len(), BuildHasher::default());
        for &script in scripts {
            let script_fallback = fallbacks.script_fallback(script, locale);
            lists.extend_from_slice(script_fallback);
            let script_fallback_range = new_range(&lists);
            script_fallback_ranges.insert(script, script_fallback_range);
        }

        let locale = locale.to_owned();
        Self {
            lists,
            common_fallback_range,
            forbidden_fallback_range,
            script_fallback_ranges,
            locale,
        }
    }

    pub(crate) fn extend(&mut self, fallbacks: &dyn Fallback, scripts: &[Script]) {
        self.lists.reserve(scripts.len());

        let mut index = self.lists.len();
        let mut new_range = |lists: &Vec<&str>| {
            let old_index = index;
            index = lists.len();
            old_index..index
        };

        for &script in scripts {
            self.script_fallback_ranges
                .entry(script)
                .or_insert_with_key(|&script| {
                    let script_fallback = fallbacks.script_fallback(script, &self.locale);
                    self.lists.extend_from_slice(script_fallback);
                    new_range(&self.lists)
                });
        }
    }

    pub(crate) fn common_fallback(&self) -> &[&'static str] {
        &self.lists[self.common_fallback_range.clone()]
    }

    pub(crate) fn forbidden_fallback(&self) -> &[&'static str] {
        &self.lists[self.forbidden_fallback_range.clone()]
    }

    pub(crate) fn script_fallback(&self, script: Script) -> &[&'static str] {
        self.script_fallback_ranges
            .get(&script)
            .map_or(&[], |range| &self.lists[range.clone()])
    }
}

pub use platform::PlatformFallback;

#[cfg(not(feature = "warn_on_missing_glyphs"))]
use log::debug as missing_warn;
#[cfg(feature = "warn_on_missing_glyphs")]
use log::warn as missing_warn;

// Match on lowest font_weight_diff, then script_non_matches, then font_weight
// Default font gets None for both `weight_offset` and `script_non_matches`, and thus, it is
// always the first to be popped from the set.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct MonospaceFallbackInfo {
    font_weight_diff: Option<u16>,
    codepoint_non_matches: Option<usize>,
    font_weight: u16,
    id: fontdb::ID,
}

#[derive(Debug)]
pub struct FontFallbackIter<'a> {
    font_system: &'a mut FontSystem,
    font_match_keys: &'a [FontMatchKey],
    default_families: &'a [&'a Family<'a>],
    default_i: usize,
    scripts: &'a [Script],
    word: &'a str,
    script_i: (usize, usize),
    common_i: usize,
    other_i: usize,
    /// zgx: the default family's own fallbacks (`set_family_fallbacks`) and
    /// how many were tried.
    family_fallbacks: Vec<&'static str>,
    family_i: usize,
    /// zgx: the line's CJK faces (`set_cjk`), nearest the weight first, and
    /// how many were tried.
    cjk_faces: Vec<fontdb::ID>,
    cjk_i: usize,
    end: bool,
    ideal_weight: fontdb::Weight,
    /// zgx: the optical size fonts are instanced at (0: their default).
    optical: u16,
}

impl<'a> FontFallbackIter<'a> {
    pub fn new(
        font_system: &'a mut FontSystem,
        font_match_keys: &'a [FontMatchKey],
        default_families: &'a [&'a Family<'a>],
        scripts: &'a [Script],
        word: &'a str,
        ideal_weight: fontdb::Weight,
        optical: u16,
    ) -> Self {
        font_system.sync_locale();
        font_system
            .fallbacks
            .extend(font_system.dyn_fallback.as_ref(), scripts);
        // zgx patch: the family index every `face_contains_family` reads.
        font_system.ensure_family_index();
        font_system.monospace_fallbacks_buffer.clear();
        let family_fallbacks = default_families
            .first()
            .map(|family| crate::font::family_fallbacks(font_system.db().family_name(*family)))
            .unwrap_or_default();
        Self {
            font_system,
            font_match_keys,
            default_families,
            default_i: 0,
            scripts,
            word,
            script_i: (0, 0),
            common_i: 0,
            other_i: 0,
            family_fallbacks,
            family_i: 0,
            cjk_faces: Vec::new(),
            cjk_i: 0,
            end: false,
            ideal_weight,
            optical,
        }
    }

    /// zgx patch: whether the font `next` gave first was its default
    /// family's face (no monospace, script or other fallback looked at).
    pub(crate) fn gave_default(&self) -> bool {
        self.default_i == 1
            && self.script_i == (0, 0)
            && self.common_i == 0
            && self.other_i == 0
            && self.family_i == 0
            && self.cjk_i == 0
            && !self.end
    }

    /// zgx patch: CJK text falls back to `region`'s faces (`cjk_region`),
    /// before any script's: one family for all of a run's Han, kana,
    /// Hangul and CJK symbols, in the face of each family nearest the
    /// text's weight, the family nearest it first.
    pub(crate) fn set_cjk(&mut self, region: &'static str) {
        let ideal = self.ideal_weight.0;
        let db = self.font_system.db();
        let mut faces: Vec<((u8, (u8, u16)), fontdb::ID)> = self
            .font_system
            .dyn_fallback
            .script_fallback(Script::Han, region)
            .iter()
            .filter_map(|family| {
                self.font_system
                    .faces_in_family(family)
                    .iter()
                    .filter_map(|id| {
                        let face = db.face(*id)?;
                        let upright = face.style == fontdb::Style::Normal;
                        Some(((u8::from(!upright), weight_rank(face.weight.0, ideal)), *id))
                    })
                    .min_by_key(|(rank, _)| *rank)
            })
            .collect();
        // Stable: of families as near, the list's order.
        faces.sort_by_key(|(rank, _)| *rank);
        self.cjk_faces = faces.into_iter().map(|(_, id)| id).collect();
        self.cjk_i = 0;
    }

    /// zgx patch: as `next` leaves it after giving its default family's
    /// face (`gave_default`), that face known already.
    pub(crate) fn pass_default(&mut self) {
        self.default_i = 1;
    }

    pub fn check_missing(&self, word: &str) {
        if self.end {
            missing_warn!(
                "Failed to find any fallback for {:?} locale '{}': '{}'",
                self.scripts,
                self.font_system.locale(),
                word
            );
        } else if self.other_i > 0 {
            missing_warn!(
                "Failed to find preset fallback for {:?} locale '{}', used '{}': '{}'",
                self.scripts,
                self.font_system.locale(),
                self.face_name(self.font_match_keys[self.other_i - 1].id),
                word
            );
        } else if !self.scripts.is_empty() && self.common_i > 0 {
            let family = self.font_system.fallbacks.common_fallback()[self.common_i - 1];
            missing_warn!(
                "Failed to find script fallback for {:?} locale '{}', used '{}': '{}'",
                self.scripts,
                self.font_system.locale(),
                family,
                word
            );
        }
    }

    pub fn face_name(&self, id: fontdb::ID) -> &str {
        self.font_system
            .db()
            .face(id)
            .map_or("invalid font id", |face| {
                if let Some((name, _)) = face.families.first() {
                    name
                } else {
                    &face.post_script_name
                }
            })
    }

    /// zgx patch: the font system it searches.
    pub(crate) fn font_system(&mut self) -> &mut FontSystem {
        self.font_system
    }

    pub fn shape_caches(&mut self) -> &mut ShapeBuffer {
        &mut self.font_system.shape_buffer
    }

    /// zgx patch: the ids of `family_name`'s faces, for the `contains` a
    /// loop over every match key makes of them (`faces_in_family` would
    /// hash the name per pair). A family's faces are a handful.
    fn family_faces(&self, family_name: &str) -> Vec<fontdb::ID> {
        self.font_system.faces_in_family(family_name).to_vec()
    }

    fn face_contains_family(&self, id: fontdb::ID, family_name: &str) -> bool {
        self.font_system
            .db()
            .face(id)
            .is_some_and(|face| face.families.iter().any(|(name, _)| name == family_name))
    }

    fn default_font_match_key(&self) -> Option<&FontMatchKey> {
        let default_family = self.default_families[self.default_i - 1];
        let default_family_name = self.font_system.db().family_name(default_family);
        let faces = self.family_faces(default_family_name);

        self.font_match_keys
            .iter()
            .filter(|m_key| m_key.font_weight_diff == 0 || m_key.variable_weight_match)
            .find(|m_key| faces.contains(&m_key.id))
    }

    fn next_item(&mut self, fallbacks: &Fallbacks) -> Option<<Self as Iterator>::Item> {
        if let Some(fallback_info) = self.font_system.monospace_fallbacks_buffer.pop_first() {
            if let Some(font) = self
                .font_system
                .get_font_at(fallback_info.id, self.ideal_weight, self.optical)
            {
                return Some(font);
            }
        }

        let font_match_keys_iter = |is_mono| {
            self.font_match_keys.iter().filter(move |m_key| {
                m_key.font_weight_diff == 0 || m_key.variable_weight_match || is_mono
            })
        };

        'DEF_FAM: while self.default_i < self.default_families.len() {
            self.default_i += 1;
            let is_mono = self.default_families[self.default_i - 1] == &Family::Monospace;
            let default_font_match_key = self.default_font_match_key().copied();
            let word_chars_count = self.word.chars().count();

            macro_rules! mk_mono_fallback_info {
                ($m_key:expr) => {{
                    let supported_cp_count_opt =
                        self.font_system.get_font_supported_codepoints_in_word(
                            $m_key.id,
                            self.ideal_weight,
                            self.word,
                        );

                    supported_cp_count_opt.map(|supported_cp_count| {
                        let codepoint_non_matches = word_chars_count - supported_cp_count;

                        MonospaceFallbackInfo {
                            font_weight_diff: Some($m_key.font_weight_diff),
                            codepoint_non_matches: Some(codepoint_non_matches),
                            font_weight: $m_key.font_weight,
                            id: $m_key.id,
                        }
                    })
                }};
            }

            match (is_mono, default_font_match_key.as_ref()) {
                (false, None) => {
                    missing_warn!(
                        "No default font match for {:?} at weight {}",
                        self.default_families[self.default_i - 1],
                        self.ideal_weight.0,
                    );
                    break 'DEF_FAM;
                }
                (false, Some(m_key)) => {
                    if let Some(font) = self.font_system.get_font_at(m_key.id, self.ideal_weight, self.optical) {
                        return Some(font);
                    }
                    break 'DEF_FAM;
                }
                (true, None) => (),
                (true, Some(m_key)) => {
                    // Default Monospace font
                    if let Some(mut fallback_info) = mk_mono_fallback_info!(m_key) {
                        fallback_info.font_weight_diff = None;

                        // Return early if default Monospace font supports all word codepoints.
                        // Otherewise, add to fallbacks set
                        if fallback_info.codepoint_non_matches == Some(0) {
                            if let Some(font) =
                                self.font_system.get_font_at(m_key.id, self.ideal_weight, self.optical)
                            {
                                return Some(font);
                            }
                        } else {
                            assert!(self
                                .font_system
                                .monospace_fallbacks_buffer
                                .insert(fallback_info));
                        }
                    }
                }
            }

            let mono_ids_for_scripts = if is_mono && !self.scripts.is_empty() {
                let scripts = self.scripts.iter().filter_map(|script| {
                    let script_as_lower = script.short_name().to_lowercase();
                    <[u8; 4]>::try_from(script_as_lower.as_bytes()).ok()
                });
                self.font_system.get_monospace_ids_for_scripts(scripts)
            } else {
                Vec::new()
            };

            for m_key in font_match_keys_iter(is_mono) {
                if Some(m_key.id) != default_font_match_key.as_ref().map(|m_key| m_key.id) {
                    let is_mono_id = if mono_ids_for_scripts.is_empty() {
                        self.font_system.is_monospace(m_key.id)
                    } else {
                        mono_ids_for_scripts.binary_search(&m_key.id).is_ok()
                    };

                    if is_mono_id {
                        let supported_cp_count_opt =
                            self.font_system.get_font_supported_codepoints_in_word(
                                m_key.id,
                                self.ideal_weight,
                                self.word,
                            );
                        if let Some(supported_cp_count) = supported_cp_count_opt {
                            let codepoint_non_matches =
                                self.word.chars().count() - supported_cp_count;

                            let fallback_info = MonospaceFallbackInfo {
                                font_weight_diff: Some(m_key.font_weight_diff),
                                codepoint_non_matches: Some(codepoint_non_matches),
                                font_weight: m_key.font_weight,
                                id: m_key.id,
                            };
                            assert!(self
                                .font_system
                                .monospace_fallbacks_buffer
                                .insert(fallback_info));
                        }
                    }
                }
            }
            // If default family is Monospace fallback to first monospaced font
            if let Some(fallback_info) = self.font_system.monospace_fallbacks_buffer.pop_first() {
                if let Some(font) = self
                    .font_system
                    .get_font_at(fallback_info.id, self.ideal_weight, self.optical)
                {
                    return Some(font);
                }
            }
        }

        // zgx patch: the default family's own fallbacks, at the nearest
        // weight they have, before the script's and the system's faces.
        while self.family_i < self.family_fallbacks.len() {
            let family = self.family_fallbacks[self.family_i];
            self.family_i += 1;
            let faces = self.family_faces(family);
            let nearest = self
                .font_match_keys
                .iter()
                .find(|m_key| faces.contains(&m_key.id))
                .map(|m_key| m_key.id);
            if let Some(id) = nearest {
                if let Some(font) = self.font_system.get_font_at(id, self.ideal_weight, self.optical) {
                    return Some(font);
                }
            }
        }

        while self.cjk_i < self.cjk_faces.len() {
            let id = self.cjk_faces[self.cjk_i];
            self.cjk_i += 1;
            if let Some(font) = self.font_system.get_font_at(id, self.ideal_weight, self.optical) {
                return Some(font);
            }
        }

        while self.script_i.0 < self.scripts.len() {
            let script = self.scripts[self.script_i.0];

            let script_families = fallbacks.script_fallback(script);

            while self.script_i.1 < script_families.len() {
                let script_family = script_families[self.script_i.1];
                self.script_i.1 += 1;
                let faces = self.family_faces(script_family);
                for m_key in font_match_keys_iter(false) {
                    if faces.contains(&m_key.id) {
                        if let Some(font) = self.font_system.get_font_at(m_key.id, self.ideal_weight, self.optical) {
                            return Some(font);
                        }
                    }
                }
                // zgx patch: a script's own family without a face at this
                // weight still draws it, at its nearest weight (the keys
                // are in order of weight difference), as CSS matches a
                // weight. Passing it over left the script to whichever face
                // of exactly this weight covers each character: Chinese at
                // 500 in Apple SD Gothic Neo and Arial Unicode within one
                // word (Hiragino Sans GB has 300 and 600), Han widths
                // varying with the faces chosen.
                let nearest = self
                    .font_match_keys
                    .iter()
                    .find(|m_key| faces.contains(&m_key.id))
                    .map(|m_key| m_key.id);
                if let Some(id) = nearest {
                    if let Some(font) = self.font_system.get_font_at(id, self.ideal_weight, self.optical) {
                        return Some(font);
                    }
                }
                log::debug!(
                    "failed to find family '{}' for script {:?} and locale '{}'",
                    script_family,
                    script,
                    self.font_system.locale(),
                );
            }

            self.script_i.0 += 1;
            self.script_i.1 = 0;
        }

        let common_families = fallbacks.common_fallback();
        while self.common_i < common_families.len() {
            let common_family = common_families[self.common_i];
            self.common_i += 1;
            let faces = self.family_faces(common_family);
            for m_key in font_match_keys_iter(false) {
                if faces.contains(&m_key.id) {
                    if let Some(font) = self.font_system.get_font_at(m_key.id, self.ideal_weight, self.optical) {
                        return Some(font);
                    }
                }
            }
            log::debug!("failed to find family '{common_family}'");
        }

        //TODO: do we need to do this?
        //TODO: do not evaluate fonts more than once!
        let forbidden_families = fallbacks.forbidden_fallback();
        while self.other_i < self.font_match_keys.len() {
            let id = self.font_match_keys[self.other_i].id;
            self.other_i += 1;
            if forbidden_families
                .iter()
                .all(|family_name| !self.face_contains_family(id, family_name))
            {
                if let Some(font) = self.font_system.get_font_at(id, self.ideal_weight, self.optical) {
                    return Some(font);
                }
            }
        }

        self.end = true;
        None
    }
}

impl Iterator for FontFallbackIter<'_> {
    type Item = Arc<Font>;
    fn next(&mut self) -> Option<Self::Item> {
        let mut fallbacks = mem::take(&mut self.font_system.fallbacks);
        let item = self.next_item(&fallbacks);
        mem::swap(&mut fallbacks, &mut self.font_system.fallbacks);
        item
    }
}
