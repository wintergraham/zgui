//! The words zgx's own controls show, as the app's interface language has them: an editor's context menu (Cut, Copy,
//! Paste, Select All), its spelling items. The app sets one localizer (zgx-desktop's `set_menu_localizer` sets it
//! too); without one they stay English.

use std::cell::RefCell;
use std::rc::Rc;

type Localizer = Rc<dyn Fn(&str) -> Option<String>>;

thread_local! {
    static LOCALIZER: RefCell<Option<Localizer>> = const { RefCell::new(None) };
}

/// Translates zgx's own English words: `localize` gets the English and returns the text to show, or `None` to keep it.
pub fn set_localizer(localize: impl Fn(&str) -> Option<String> + 'static) {
    LOCALIZER.with_borrow_mut(|l| *l = Some(Rc::new(localize)));
}

/// `english` in the app's language, or as it is.
pub fn tr(english: &str) -> String {
    LOCALIZER
        .with_borrow(|l| l.clone())
        .and_then(|l| l(english))
        .unwrap_or_else(|| english.to_owned())
}
