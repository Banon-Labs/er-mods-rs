//! Cutting a build's display name down to something Elden Ring will accept as a character name.
//!
//! The only rename is `CS::PlayerGameData::CopyChrName`, which validates nothing it needs to, so
//! the validation is here where `cargo test` reaches it.
//! `er_build_import_runtime::chr_name::adopt_build_name` makes the call and pins
//! [`CHR_NAME_MAX_UNITS`] against the real `PlayerGameData` layout.

/// UTF-16 code units a character name may actually contain.
///
/// `PlayerGameData::characterName` is a `wchar_t[17]` (`+0x9c`..`+0xbe`), but the binding limit is
/// the native writer's gate `if (wcslen(name) < 0x11)`: a 17-unit name fits the array and is still
/// silently refused.
pub const CHR_NAME_MAX_UNITS: usize = 16;

/// A build name cut down to something `CopyChrName` will accept.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClampedName {
    /// The clamped text, for logging and for the caller's read-back comparison.
    pub text: String,
    /// The same text as a NUL-terminated UTF-16 buffer -- the argument the native takes.
    pub buffer: Vec<u16>,
    /// Whether anything was dropped for length.
    pub truncated: bool,
}

/// Cut a build's display name down to a character name, or `None` when nothing usable is left.
///
/// The native catches none of these:
///
/// 1. **Length is in UTF-16 code units.** `CopyChrName` compares `wcslen(name) < 0x11`, and an
///    astral character is two units. This accumulates `char::len_utf16` and stops before the
///    budget, so a surrogate pair is never split.
/// 2. **An interior NUL truncates silently** (`wcslen`). Control characters are dropped too: they
///    render as boxes, and other players see the name.
/// 3. **The buffer must be NUL-terminated**: `wcslen` runs before any validation, so an
///    unterminated slice is an out-of-bounds read. The terminator is pushed here.
///
/// ```
/// use er_build_import_core::chr_name::clamp_to_field;
/// let clamped = clamp_to_field("Steelovsky Malenia Killer").expect("a usable name");
/// assert_eq!(clamped.text, "Steelovsky Malen");
/// assert!(clamped.truncated);
/// assert_eq!(clamped.buffer.last(), Some(&0));
/// ```
pub fn clamp_to_field(build_name: &str) -> Option<ClampedName> {
    let cleaned: String = build_name.chars().filter(|ch| !ch.is_control()).collect();
    let cleaned = cleaned.trim();
    if cleaned.is_empty() {
        return None;
    }

    let mut text = String::new();
    let mut units = 0usize;
    for ch in cleaned.chars() {
        let width = ch.len_utf16();
        if units + width > CHR_NAME_MAX_UNITS {
            break;
        }
        units += width;
        text.push(ch);
    }
    let truncated = text.len() < cleaned.len();
    // A cut mid-word can leave a trailing space.
    let text = text.trim_end().to_owned();
    if text.is_empty() {
        return None;
    }

    let mut buffer: Vec<u16> = text.encode_utf16().collect();
    buffer.push(0);
    Some(ClampedName {
        text,
        buffer,
        truncated,
    })
}

#[cfg(test)]
mod tests {
    use super::{CHR_NAME_MAX_UNITS, clamp_to_field};

    /// The buffer is `wcslen`'d before validation, so it must always be terminated.
    #[test]
    fn the_buffer_is_always_nul_terminated() {
        for name in ["Bean Smith", "x", &"a".repeat(200)] {
            let clamped = clamp_to_field(name).expect("a usable name");
            assert_eq!(
                clamped.buffer.last(),
                Some(&0),
                "{name:?} lost its terminator"
            );
        }
    }

    /// The native's gate is `wcslen(name) < 0x11`, so the text must never reach 17 units.
    #[test]
    fn nothing_ever_exceeds_the_field() {
        for name in [
            "Bean Smith",
            &"a".repeat(200),
            "\u{1f5ff}\u{1f5ff}\u{1f5ff}\u{1f5ff}\u{1f5ff}\u{1f5ff}\u{1f5ff}\u{1f5ff}\u{1f5ff}\u{1f5ff}",
            "\u{395}\u{3bb}\u{3bb}\u{3b7}\u{3bd}\u{3b9}\u{3ba}\u{3ac} \u{3bf}\u{3bd}\u{3cc}\u{3bc}\u{3b1}\u{3c4}\u{3b1} \u{3b5}\u{3b4}\u{3ce}",
        ] {
            let clamped = clamp_to_field(name).expect("a usable name");
            let units = clamped.text.encode_utf16().count();
            assert!(
                units <= CHR_NAME_MAX_UNITS,
                "{name:?} clamped to {units} units"
            );
            assert_eq!(clamped.buffer.len(), units + 1);
        }
    }

    /// Astral characters are two units each: ten are twenty units, so eight survive, and the cut
    /// never splits a surrogate pair.
    #[test]
    fn a_surrogate_pair_is_never_split() {
        let clamped = clamp_to_field(
            "\u{1f5ff}\u{1f5ff}\u{1f5ff}\u{1f5ff}\u{1f5ff}\u{1f5ff}\u{1f5ff}\u{1f5ff}\u{1f5ff}\u{1f5ff}",
        )
        .expect("a usable name");
        assert_eq!(clamped.text.chars().count(), 8);
        assert_eq!(clamped.text.encode_utf16().count(), CHR_NAME_MAX_UNITS);
        assert!(clamped.truncated);
        assert!(
            String::from_utf16(&clamped.buffer[..clamped.buffer.len() - 1]).is_ok(),
            "the clamped buffer is not valid UTF-16, so a pair was split"
        );
    }

    /// An interior NUL would make `wcslen` stop early and silently drop the rest of the name.
    #[test]
    fn control_characters_including_nul_are_dropped() {
        let clamped = clamp_to_field("Bean\0 Smith\n").expect("a usable name");
        assert_eq!(clamped.text, "Bean Smith");
        assert!(!clamped.buffer[..clamped.buffer.len() - 1].contains(&0));
    }

    /// A name of only whitespace or control characters is not a name; blanking it would trip the
    /// game's `ReplaceCharacterNameWithDefaultIfEmpty`.
    #[test]
    fn an_unusable_name_is_refused_rather_than_blanked() {
        assert!(clamp_to_field("").is_none());
        assert!(clamp_to_field("   ").is_none());
        assert!(clamp_to_field("\0\0\0").is_none());
    }

    /// A cut that lands on a space must not leave one dangling.
    #[test]
    fn a_truncated_name_does_not_end_in_a_space() {
        let clamped = clamp_to_field("Steelovsky Malenia Killer").expect("a usable name");
        assert_eq!(clamped.text, "Steelovsky Malen");
        assert!(clamped.truncated);
        // The 16th unit here is the space.
        let on_a_space = clamp_to_field("Steelovsky Male nia").expect("a usable name");
        assert_eq!(on_a_space.text, "Steelovsky Male");
        assert!(on_a_space.truncated);
    }

    /// The names decoded out of real build links must pass through unchanged.
    #[test]
    fn the_real_build_names_survive_unchanged() {
        for name in ["Steelovsky M", "Steelovsky S", "Bean Smith"] {
            let clamped = clamp_to_field(name).expect("a usable name");
            assert_eq!(clamped.text, name);
            assert!(!clamped.truncated);
        }
    }
}
