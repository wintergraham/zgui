//! Which bytes Luau's string patterns count as letters and spaces.

/// Keeps `%s`, `%w`, `string.lower` and the rest to ASCII on this thread,
/// whatever locale the process takes. Luau asks the C library, a byte at a
/// time, and macOS answers for the bytes 0x80 to 0xFF as if they were Latin-1
/// characters under a UTF-8 locale (which AppKit or a browser engine sets):
/// 0xA0 is a space, so `gsub(name, "%s+", " ")` took the last byte off 素
/// (E7 B4 A0) and off à (C3 A0), leaving text that is not UTF-8. A thread's
/// own locale outranks the process's, set before or after it; only the
/// character classes are the "C" locale's.
#[cfg(target_os = "macos")]
pub(crate) fn keep_ascii() {
    thread_local! {
        static KEPT: () = {
            // SAFETY: both calls make locales of their own, checked before
            // use. The one the thread takes lives as long as the process:
            // the thread uses it until it ends.
            unsafe {
                let base = libc::duplocale(libc::uselocale(std::ptr::null_mut()));
                let ascii = libc::newlocale(libc::LC_CTYPE_MASK, c"C".as_ptr(), base);
                if !ascii.is_null() {
                    libc::uselocale(ascii);
                }
            }
        };
    }
    KEPT.with(|()| ());
}

/// Elsewhere the C library already keeps bytes past 0x7F out of every class:
/// glibc in a UTF-8 locale, Windows in the "C" locale a process starts with.
#[cfg(not(target_os = "macos"))]
pub(crate) fn keep_ascii() {}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use mlua::{Lua, LuaString};

    /// 素 ends in 0xA0, a space to macOS under a UTF-8 locale, and starts
    /// with 0xE7, a letter there.
    #[test]
    fn patterns_leave_multibyte_characters_whole_under_a_utf8_locale() {
        // SAFETY: a valid locale name; no test here reads the locale.
        let set = unsafe { libc::setlocale(libc::LC_CTYPE, c"en_US.UTF-8".as_ptr()) };
        assert!(!set.is_null());
        let run = || -> [Vec<u8>; 3] {
            let lua = Lua::new();
            let (spaces, trimmed, letters): (LuaString, LuaString, LuaString) = lua
                .load(
                    r#"local s = "素材规划"
                    return (string.gsub(s, "%s+", " ")), string.match("voilà", "^%s*(.-)%s*$"), (string.gsub(s, "%w", ""))"#,
                )
                .eval()
                .unwrap();
            [spaces, trimmed, letters].map(|s| s.as_bytes().to_vec())
        };
        let broken = std::thread::spawn(run);
        assert_eq!(
            broken.join().unwrap()[0],
            b"\xE7\xB4 \xE6\x9D\x90\xE8\xA7\x84\xE5\x88\x92",
            "what the locale does to a thread left to it"
        );
        super::keep_ascii();
        let [spaces, trimmed, letters] = run();
        assert_eq!(spaces, "素材规划".as_bytes());
        assert_eq!(trimmed, "voilà".as_bytes());
        assert_eq!(letters, "素材规划".as_bytes());
    }
}
