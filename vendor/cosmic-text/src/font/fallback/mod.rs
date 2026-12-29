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

    /// zgx patch: whether a common fallback family is taken at its nearest
    /// weight when it lacks the weight asked for, before the next family is
    /// looked at: family before weight, as fontconfig sorts faces (and CSS
    /// matches them). By default only a face of the weight asked for is.
    fn common_at_any_weight(&self) -> bool {
        false
    }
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

/// zgx patch: `locale` as a fallback list is asked for `script`'s faces with
/// it: for Han by the name of the forms it reads (`han_region`), which is all
/// the lists compare; for any other script whole (Urdu's Arabic is Nastaliq).
fn list_locale(script: Script, locale: &str) -> &str {
    match script {
        Script::Han | Script::Bopomofo => han_region(locale),
        _ => locale,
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

/// zgx patch: the faces a line's CJK text falls back to (`cjk_region`).
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct LineCjk {
    /// Whose forms: "zh-CN", "zh-TW", "zh-HK", "ja" or "ko".
    region: &'static str,
    /// Which of the region's families have every CJK letter of the line, a
    /// bit each in their list's order: those go first. macOS 26's PingFang
    /// has no kana, which Heiti beside it has.
    whole: u8,
}

impl LineCjk {
    /// `region`'s faces, for text whose letters weren't looked at.
    pub(crate) fn said(region: &'static str) -> Self {
        Self { region, whole: 0 }
    }
}

/// zgx patch: the region ("zh-CN", "zh-TW", "zh-HK", "ja", "ko") whose CJK
/// face draws a line's CJK text, as one face: each script fell back to its own
/// family, so a Chinese title with a kaomoji took its Han from Hiragino Sans GB,
/// its kana from Hiragino Sans and its ゜ from Arial Unicode, at different
/// weights. The first of these with a face that has every CJK letter of the line:
/// Hangul's (Korean), the interface language's, kana's (Japanese), then
/// Chinese. A Japanese face lacks simplified forms (哔), which then came from
/// another face within the word.
pub(crate) fn cjk_region(font_system: &mut FontSystem, line: &str) -> LineCjk {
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
        let faces: Vec<Option<fontdb::ID>> = font_system
            .dyn_fallback
            .script_fallback(Script::Han, region)
            .iter()
            .map(|family| font_system.faces_in_family(family).first().copied())
            .collect();
        // Each of its families that is installed and can be drawn (without
        // Core Text macOS's PingFang may have no outlines to read).
        let (mut drawn, mut whole) = (false, 0);
        for (i, id) in faces.into_iter().enumerate().take(8) {
            let covered = id.and_then(|id| covers(font_system, id, &letters));
            drawn |= covered.is_some();
            whole |= u8::from(covered == Some(true)) << i;
        }
        if whole != 0 {
            return LineCjk { region, whole };
        }
        if drawn {
            first.get_or_insert(region);
        }
    }
    LineCjk::said(first.unwrap_or_else(|| han_region(&locale)))
}

/// zgx patch: whether face `id` has every one of `letters`; `None` if it can't
/// be drawn at all.
#[cfg(feature = "swash")]
fn covers(font_system: &mut FontSystem, id: fontdb::ID, letters: &str) -> Option<bool> {
    let font = font_system.get_font(id, fontdb::Weight::NORMAL)?;
    let charmap = font.as_swash().charmap();
    Some(letters.chars().all(|c| charmap.map(c) != 0))
}

#[cfg(not(feature = "swash"))]
fn covers(font_system: &mut FontSystem, id: fontdb::ID, _: &str) -> Option<bool> {
    font_system.get_font(id, fontdb::Weight::NORMAL).map(|_| true)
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
    /// zgx: Han's fallbacks in simplified, traditional and Hong Kong
    /// Chinese (`FontFeatures::HAN` 4 to 6), whatever the locale.
    chinese: [Range<usize>; 3],
    locale: String,
    /// zgx: `Fallback::common_at_any_weight`.
    common_at_any_weight: bool,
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

        let chinese = ["zh-CN", "zh-TW", "zh-HK"].map(|chinese| {
            lists.extend_from_slice(fallbacks.script_fallback(Script::Han, chinese));
            new_range(&lists)
        });

        let mut script_fallback_ranges =
            HashMap::with_capacity_and_hasher(scripts.len(), BuildHasher::default());
        for &script in scripts {
            let script_fallback = fallbacks.script_fallback(script, list_locale(script, locale));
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
            chinese,
            locale,
            common_at_any_weight: fallbacks.common_at_any_weight(),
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
                    let script_fallback =
                        fallbacks.script_fallback(script, list_locale(script, &self.locale));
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

    /// zgx: the fallbacks for Han characters said to be in Chinese
    /// (`FontFeatures::HAN` 4 to 6, `han`): that Chinese's.
    fn chinese_fallback(&self, han: u32) -> Option<&[&'static str]> {
        let range = self.chinese.get(han.checked_sub(4)? as usize)?;
        Some(&self.lists[range.clone()])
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

/// zgx patch: where a fallback search stopped (`FontFallbackIter::place`).
#[derive(Clone, Copy, Debug)]
pub(crate) struct SearchPlace {
    script_i: (usize, usize),
    common_i: usize,
    other_i: usize,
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
    /// zgx: the size the platform's fallback is asked for faces at
    /// (`Attrs::platform_size`; `optical` unless set).
    #[cfg(target_os = "macos")]
    platform_size: u16,
    /// zgx: where the last stage stands for this word: 0 not looked at,
    /// 1 looking at every face, 2 or more giving the faces it found before
    /// for the word's characters (`FontSystem::scanned`), the next being
    /// the `last - 2`th. One word, not a list: every word's search is made
    /// and moved, and few reach the last stage.
    last: u32,
    /// zgx: whether the search has a first font for the word, given or
    /// known (`pass_default`, `pass_to`): only then does a word of Latin and
    /// common characters ask the platform (`platform_waits`).
    given: bool,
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
        // zgx: the platform's stage starts again (`next_platform`); its
        // place is kept with it, so a search without one (every platform
        // but macOS) is the iterator it was.
        #[cfg(feature = "std")]
        if let Some(platform) = &mut font_system.platform {
            platform.next = 0;
        }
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
            #[cfg(target_os = "macos")]
            platform_size: optical,
            last: 0,
            given: false,
        }
    }

    /// zgx: the platform's fallback asked for faces at `size` (pixels; 0:
    /// the default), the text's size on the device (`Attrs::platform_size`).
    #[cfg(target_os = "macos")]
    pub fn platform_size(mut self, size: u16) -> Self {
        self.platform_size = size;
        self
    }

    /// zgx patch: whether the font `next` gave first was its default
    /// family's face (no monospace, script or other fallback looked at).
    pub(crate) fn gave_default(&self) -> bool {
        self.default_i == 1
            && self.platform_next() == 0
            && self.script_i == (0, 0)
            && self.common_i == 0
            && self.other_i == 0
            && self.family_i == 0
            && self.cjk_i == 0
            && !self.end
    }

    /// zgx patch: CJK text falls back to its line's faces (`cjk_region`),
    /// before any script's: one family for all of a run's Han, kana,
    /// Hangul and CJK symbols, in the face of each family nearest the
    /// text's weight. A family with all the line's letters first, of those
    /// the one nearest the weight.
    pub(crate) fn set_cjk(&mut self, cjk: LineCjk) {
        let ideal = self.ideal_weight.0;
        let families = self
            .font_system
            .dyn_fallback
            .script_fallback(Script::Han, cjk.region)
            .to_vec();
        let mut faces = Vec::with_capacity(families.len());
        for (i, family) in families.iter().enumerate() {
            let ids = self.font_system.faces_in_family(family).to_vec();
            let nearest = ids
                .into_iter()
                .filter_map(|id| {
                    let face = self.font_system.db().face(id)?;
                    let (weight, upright) = (face.weight.0, face.style == fontdb::Style::Normal);
                    // A variable face is drawn at any weight its axis has.
                    let weight = match self.font_system.weight_axis(id) {
                        Some((least, most)) => f32::from(ideal).clamp(least, most.max(least)) as u16,
                        None => weight,
                    };
                    Some(((u8::from(!upright), weight_rank(weight, ideal)), id))
                })
                .min_by_key(|(rank, _)| *rank);
            if let Some((rank, id)) = nearest {
                let whole = i < 8 && cjk.whole & (1 << i) != 0;
                faces.push(((!whole, rank), id));
            }
        }
        // Stable: of families as near, the list's order.
        faces.sort_by_key(|(rank, _)| *rank);
        self.cjk_faces = faces.into_iter().map(|(_, id)| id).collect();
        self.cjk_i = 0;
    }

    /// zgx patch: the next of the line's CJK faces (`set_cjk`), if any is
    /// left.
    fn next_cjk(&mut self) -> Option<Arc<Font>> {
        while let Some(id) = self.cjk_faces.get(self.cjk_i).copied() {
            self.cjk_i += 1;
            if let Some(font) = self.font_system.get_font_at(id, self.ideal_weight, self.optical) {
                return Some(font);
            }
        }
        None
    }

    /// zgx patch: whether this search looks through faces the kept first
    /// fallback (`first_fallback`) knows nothing of: its family's own
    /// fallbacks, and the CJK faces of its line, which vary by line.
    fn looks_past_scripts(&self) -> bool {
        !self.family_fallbacks.is_empty() || !self.cjk_faces.is_empty()
    }

    /// zgx patch: whether `font`, which `next` gave first, is its default
    /// family's face. Monospace without a face of its own gives the
    /// fixed-width face with most of the word's characters instead, which
    /// depends on the word.
    pub(crate) fn is_default_face(&self, font: &Font) -> bool {
        self.default_i == 1
            && self
                .default_font_match_key()
                .is_some_and(|key| key.id == font.id())
    }

    /// zgx patch: as `next` leaves it after giving its default family's
    /// face (`gave_default`), that face known already.
    pub(crate) fn pass_default(&mut self) {
        self.default_i = 1;
        self.given = true;
    }

    /// zgx patch: where the search stands, its default family passed, for
    /// `pass_to`. It looks at a word's characters only for monospace: a
    /// family with no face of its own finds the same fallback for every run
    /// of the same scripts, and walked every installed face to do so per word.
    pub(crate) fn place(&self) -> SearchPlace {
        SearchPlace {
            script_i: self.script_i,
            common_i: self.common_i,
            other_i: self.other_i,
        }
    }

    /// zgx patch: as `next` leaves it after giving the font found at `place`.
    pub(crate) fn pass_to(&mut self, place: SearchPlace) {
        // Every default family passed: the search went on from there.
        self.default_i = self.default_families.len();
        self.given = true;
        self.script_i = place.script_i;
        self.common_i = place.common_i;
        self.other_i = place.other_i;
    }

    /// zgx patch: whether the search gave its font with its default
    /// families passed (a named family and, on Windows, Arial after it:
    /// `shape_run`) and none left to look at: one `pass_to` can come back to.
    pub(crate) fn past_default(&self) -> bool {
        self.default_i == self.default_families.len() && !self.end
    }

    /// zgx patch: `FontSystem::first_fallback` for the run's scripts, which
    /// stands for this word unless the platform's fallback has faces for its
    /// characters (those go by the characters, not the scripts).
    pub(crate) fn first_fallback(
        &mut self,
        attrs: &crate::Attrs<'_>,
        scripts: &[Script],
    ) -> Option<(Arc<Font>, SearchPlace)> {
        if self.looks_past_scripts()
            || !self.platform_waits() && self.has_platform() && self.platform_has_faces()
        {
            return None;
        }
        self.font_system.first_fallback(attrs, scripts)
    }

    /// zgx patch: `FontSystem::keep_first_fallback`, unless the platform's
    /// fallback has faces for this word's characters (`first_fallback`).
    pub(crate) fn keep_first_fallback(
        &mut self,
        attrs: &crate::Attrs<'_>,
        scripts: &[Script],
        font: &Arc<Font>,
        place: SearchPlace,
    ) {
        if self.looks_past_scripts()
            || !self.platform_waits() && self.has_platform() && self.platform_has_faces()
        {
            return;
        }
        self.font_system.keep_first_fallback(attrs, scripts, font, place);
    }

    /// zgx: whether the platform's stage waits for the word's first font: in
    /// a word of Latin and common characters alone (no `scripts`), whose
    /// family has no face of its own, the platform's face for one of them
    /// (Core Text's for `…`) took the whole word, which drew apart from the
    /// words beside it. That first font is the search's, as theirs; the
    /// platform's are for what it lacks, character by character.
    #[inline]
    fn platform_waits(&self) -> bool {
        self.scripts.is_empty()
    }

    /// zgx: whether a platform fallback is installed: only then its stage
    /// runs (`next_platform`).
    #[inline]
    fn has_platform(&self) -> bool {
        #[cfg(feature = "std")]
        return self.font_system.platform.is_some();
        #[cfg(not(feature = "std"))]
        return false;
    }

    /// zgx: how many of the platform's faces for this word's characters
    /// the search has given (`Platform::next`).
    #[inline]
    fn platform_next(&self) -> usize {
        #[cfg(feature = "std")]
        return self.font_system.platform.as_ref().map_or(0, |platform| platform.next);
        #[cfg(not(feature = "std"))]
        return 0;
    }

    /// zgx: whether the platform's fallback has a face for any of this
    /// word's characters. Out of line: only with a platform fallback.
    #[cold]
    #[inline(never)]
    fn platform_has_faces(&mut self) -> bool {
        self.platform_face(0).is_some()
    }

    /// zgx: the platform's next face for this word's characters, past the
    /// ones given. Out of line: only with a platform fallback (`platform`).
    #[cold]
    #[inline(never)]
    fn next_platform(&mut self) -> Option<Arc<Font>> {
        while let Some((id, wght)) = self.platform_face(self.platform_next()) {
            #[cfg(feature = "std")]
            if let Some(platform) = &mut self.font_system.platform {
                platform.next += 1;
            }
            let weight = fontdb::Weight(wght);
            if let Some(font) = self.font_system.get_font_at(id, weight, self.optical) {
                return Some(font);
            }
        }
        None
    }

    /// zgx: the `n`th distinct face the platform's fallback gives this
    /// word's characters, in their order, and the weight to instance it at
    /// (`FontSystem::platform_face`).
    #[cfg(feature = "std")]
    fn platform_face(&mut self, n: usize) -> Option<(fontdb::ID, u16)> {
        self.font_system.platform.as_ref()?;
        #[cfg(not(target_os = "macos"))]
        let (weight, size) = (self.ideal_weight.0, self.optical);
        #[cfg(target_os = "macos")]
        let (weight, size) = (self.ideal_weight.0, self.platform_size);
        // The run's own face, which the platform's search starts from
        // (`PlatformFallbackFn`): the one its family's query picked, first;
        // none for a family not installed (whose first key is any face).
        let base = (self.font_match_keys.first())
            .filter(|key| key.query)
            .map(|key| key.id);
        let mut seen: Vec<fontdb::ID> = Vec::new();
        // (ASCII the run's face holds: it is asked only for what the faces
        // before it lack, as Chrome asks it.)
        for c in self.word.chars().filter(|c| !c.is_whitespace() && !c.is_ascii()) {
            let said = self.font_system.shape_buffer.said;
            let Some((id, wght)) = self.font_system.platform_face(c, weight, size, base, said) else {
                continue;
            };
            if seen.contains(&id) {
                continue;
            }
            if seen.len() == n {
                return Some((id, wght));
            }
            seen.push(id);
        }
        None
    }
    #[cfg(not(feature = "std"))]
    fn platform_face(&mut self, _n: usize) -> Option<(fontdb::ID, u16)> {
        None
    }

    /// zgx: the `n`th distinct face the last stage found for this word's
    /// characters, in their order (`FontSystem::scanned`).
    fn known_face(&self, n: usize) -> Option<fontdb::ID> {
        let found = |c: char| self.font_system.scanned.get(&c).copied().flatten();
        let chars = || self.word.chars().filter(|c| !c.is_whitespace());
        chars()
            .enumerate()
            .filter_map(|(i, c)| {
                let id = found(c)?;
                // Its first character holding it: each face once.
                chars().take(i).all(|earlier| found(earlier) != Some(id)).then_some(id)
            })
            .nth(n)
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
        let in_family = |m_key: &&FontMatchKey| self.face_contains_family(m_key.id, default_family_name);

        self.font_match_keys
            .iter()
            .filter(|m_key| m_key.font_weight_diff == 0 || m_key.variable_weight_match)
            .find(in_family)
            // zgx patch: a family without the weight asked for (a Medium of
            // a family that has Regular and Bold alone) draws in the face
            // fontdb's query picks for it, as CSS's font matching does,
            // rather than in another family that has that weight. The keys
            // hold the query's face first (`get_font_matches`, marked
            // `query`): where fontdb found none (the family isn't installed),
            // nothing more is looked at.
            .or_else(|| {
                self.font_match_keys
                    .first()
                    .filter(|m_key| m_key.query)
                    .filter(in_family)
            })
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

        // zgx: on Windows the platform's choice goes before the other
        // fixed-width faces installed too: Japanese in code drew in MS
        // Gothic, whose bitmaps DirectWrite takes at text sizes, where Chrome
        // draws it as in prose.
        let platform_over_mono = cfg!(windows)
            && self.has_platform()
            && !self.platform_waits()
            && self.default_families[self.default_i..].contains(&&Family::Monospace)
            && self.platform_has_faces();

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
                        self.font_system.family_face_covers_in_word(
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
                // zgx: the next family of the list, if any (Windows' CSS
                // sans-serif after a named family: `shape_run`).
                (false, None) => {
                    missing_warn!(
                        "No default font match for {:?} at weight {}",
                        self.default_families[self.default_i - 1],
                        self.ideal_weight.0,
                    );
                    continue 'DEF_FAM;
                }
                (false, Some(m_key)) => {
                    if let Some(font) = self.font_system.get_font_at(m_key.id, self.ideal_weight, self.optical) {
                        return Some(font);
                    }
                    continue 'DEF_FAM;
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
                if platform_over_mono {
                    break;
                }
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

        // zgx patch: the line's one CJK face (`set_cjk`). Off macOS before the
        // platform's choice, which goes by a character's script: on Windows a
        // Chinese line's Han came from YaHei and its kana from Meiryo. On
        // macOS Core Text goes first, whose cascade gives faces made for each
        // other.
        if cfg!(not(target_os = "macos")) {
            if let Some(font) = self.next_cjk() {
                return Some(font);
            }
        }

        // zgx: the platform's own choice for the characters the faces
        // above lack (macOS: Core Text's, as Chrome asks it), before the
        // lists, which can't name the faces it takes.
        if self.has_platform() && (self.given || !self.platform_waits()) {
            if let Some(font) = self.next_platform() {
                return Some(font);
            }
        }
        // (Waiting as the platform does (`platform_waits`): `。` alone took
        // this face first, and never the platform's.)
        if self.given || !self.platform_waits() || !self.has_platform() {
            if let Some(font) = self.next_cjk() {
                return Some(font);
            }
        }

        while self.script_i.0 < self.scripts.len() {
            let script = self.scripts[self.script_i.0];

            let script_families = match script {
                // Its run's language (`ShapeBuffer::han`): a Chinese
                // one's fonts, not the locale's.
                Script::Han => fallbacks.chinese_fallback(self.font_system.shape_buffer.han),
                _ => None,
            }
            .unwrap_or_else(|| fallbacks.script_fallback(script));
            // zgx: a Japanese or Korean run's Han that its faces lack
            // (simplified forms after kana: 车, 见) goes to the Chinese
            // faces next, as Core Text's cascade does, not to every face
            // in turn, which drew it in the first that had it (Arial
            // Unicode MS on macOS) and loaded some 400 faces on iOS.
            let chinese = match script {
                Script::Hiragana | Script::Katakana | Script::Hangul => {
                    let han = self.font_system.shape_buffer.han;
                    fallbacks.chinese_fallback(if (4..=6).contains(&han) { han } else { 4 })
                }
                _ => None,
            }
            .unwrap_or(&[]);

            while self.script_i.1 < script_families.len() + chinese.len() {
                let script_family = match script_families.get(self.script_i.1) {
                    Some(family) => *family,
                    None => chinese[self.script_i.1 - script_families.len()],
                };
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
        // zgx: or, where the fallback says so, the family's nearest weight
        // (the keys are sorted by how far their weight is).
        let any_weight = fallbacks.common_at_any_weight;
        while self.common_i < common_families.len() {
            let common_family = common_families[self.common_i];
            self.common_i += 1;
            // zgx: the family's faces, found once (`FontSystem::common_faces`):
            // each key's face looked for among them, not its names compared.
            let keys = self.font_match_keys;
            let mut from = 0;
            loop {
                let faces = self.font_system.common_faces(self.common_i - 1, common_family);
                let found = match faces.is_empty() {
                    true => None,
                    false => keys[from..]
                        .iter()
                        .position(|m_key| {
                            (m_key.font_weight_diff == 0 || m_key.variable_weight_match || any_weight)
                                && faces.contains(&m_key.id)
                        })
                        .map(|at| from + at),
                };
                let Some(at) = found else {
                    break;
                };
                from = at + 1;
                if let Some(font) = self.font_system.get_font_at(keys[at].id, self.ideal_weight, self.optical) {
                    return Some(font);
                }
            }
            log::debug!("failed to find family '{common_family}'");
        }

        //TODO: do we need to do this?
        //TODO: do not evaluate fonts more than once!
        let forbidden_families = fallbacks.forbidden_fallback();
        // zgx: the last stage looks at every face, loading each, so it runs
        // once a character: a word whose characters it has looked for
        // before takes the faces it found then (`FontSystem::scanned`).
        if self.last == 0 {
            let mut chars = self.word.chars().filter(|c| !c.is_whitespace()).peekable();
            let all_known =
                chars.peek().is_some() && chars.all(|c| self.font_system.scanned.contains_key(&c));
            self.last = if all_known { 2 } else { 1 };
            if !all_known {
                self.font_system.full_scans += 1;
            }
        }
        if self.last >= 2 {
            while let Some(id) = self.known_face((self.last - 2) as usize) {
                self.last += 1;
                if let Some(font) = self.font_system.get_font_at(id, self.ideal_weight, self.optical) {
                    return Some(font);
                }
            }
            self.end = true;
            return None;
        }
        while self.other_i < self.font_match_keys.len() {
            let id = self.font_match_keys[self.other_i].id;
            self.other_i += 1;
            if forbidden_families
                .iter()
                .all(|family_name| !self.face_contains_family(id, family_name))
            {
                if let Some(font) = self.font_system.get_font_at(id, self.ideal_weight, self.optical) {
                    // zgx: the characters it holds are found, for next time.
                    for c in self.word.chars().filter(|c| !c.is_whitespace()) {
                        let mut one = [0; 4];
                        if !self.font_system.scanned.contains_key(&c)
                            && self.font_system.get_font_supported_codepoints_in_word(
                                id,
                                self.ideal_weight,
                                c.encode_utf8(&mut one),
                            ) == Some(1)
                        {
                            self.font_system.scanned.insert(c, Some(id));
                        }
                    }
                    return Some(font);
                }
            }
        }

        // zgx: and what no face holds, so no search looks for it again.
        for c in self.word.chars().filter(|c| !c.is_whitespace()) {
            self.font_system.scanned.entry(c).or_insert(None);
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
        self.given |= item.is_some();
        item
    }
}
