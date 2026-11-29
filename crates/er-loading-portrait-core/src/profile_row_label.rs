//! The ProfileSelect row's merged header label: One text element replacing the three that used to
//! sit before the attribute block (`PlayerName`, the `Level` FMG caption, and the `Level` value).
//!
//! One field lets the font lay out the spacing, instead of aligning three proportional-font fields
//! by hand, and frees room for a `WL` (max weapon upgrade level) readout.
//!
//! The text is staged into the row model's `PlayerName` `CS::MenuString` (`rowModel + 0x50`) and
//! drawn by the game's own writer (`FUN_140876c80` -> `FUN_14074b1d0`), which does not enable HTML
//! on that field, so this emits plain text and a `<` in a name stays literal.
//!
//! The `Level` caption and value are hidden per row (`RowSlotFieldVisibility::NATIVE_MERGED` in
//! `title_stats_text`): a zeroed level word still formats to "0".

/// Marker for the character's name.
pub const MARKER_CHARACTER_NAME: &str = "%character_name";
/// Marker for the character's Rune Level.
pub const MARKER_RUNE_LEVEL: &str = "%rune_level";
/// Marker for the character's maximum weapon upgrade level.
pub const MARKER_WEAPON_LEVEL: &str = "%weapon_level";

/// The shipped row-header template.
///
/// `[ ... ]` is an optional group, emitted only when every marker inside resolves, so one template
/// serves every row state: an undecoded level renders the bare name, and `WL` appears once known.
/// The leading space and the comma live inside the groups, so a dropped group leaves neither.
pub const SHIPPED_ROW_HEADER_TEMPLATE: &str =
    "%character_name[, RL %rune_level][ WL %weapon_level]";

/// Rune Level bounds, matching the save decoder's own plausibility window
/// (`er_save_loader::stats`, `1..=713`). A value outside it means a wrong offset; its group drops.
const RUNE_LEVEL_MIN: i32 = 1;
const RUNE_LEVEL_MAX: i32 = 713;

/// Weapon upgrade bounds. Standard weapons reinforce `+0..=+25`, somber weapons `+0..=+10`, so 25 is
/// the maximum any single armament can reach. `+0` renders.
const WEAPON_LEVEL_MIN: i32 = 0;
const WEAPON_LEVEL_MAX: i32 = 25;

/// The values a row header can interpolate; each is optional, and a missing one shortens the label.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RowHeaderValues {
    /// The character name.
    pub character_name: Option<String>,
    /// Rune Level, dropped when outside the decoder's plausibility window.
    pub rune_level: Option<i32>,
    /// Highest weapon upgrade level on the character, dropped when outside `+0..=+25`.
    pub weapon_level: Option<i32>,
}

impl RowHeaderValues {
    /// A header carrying just the name -- what a row falls back to when nothing else decoded.
    pub fn from_name(name: impl Into<String>) -> Self {
        Self {
            character_name: Some(name.into()),
            rune_level: None,
            weapon_level: None,
        }
    }

    /// Attach a Rune Level, ignoring implausible values (see [`RUNE_LEVEL_MIN`]).
    #[must_use]
    pub fn with_rune_level(mut self, level: i32) -> Self {
        self.rune_level = (RUNE_LEVEL_MIN..=RUNE_LEVEL_MAX)
            .contains(&level)
            .then_some(level);
        self
    }

    /// Attach a maximum weapon upgrade level, ignoring implausible values.
    #[must_use]
    pub fn with_weapon_level(mut self, level: i32) -> Self {
        self.weapon_level = (WEAPON_LEVEL_MIN..=WEAPON_LEVEL_MAX)
            .contains(&level)
            .then_some(level);
        self
    }

    fn resolve(&self, marker: &str) -> Option<String> {
        match marker {
            MARKER_CHARACTER_NAME => self.character_name.clone(),
            MARKER_RUNE_LEVEL => self.rune_level.map(|v| v.to_string()),
            MARKER_WEAPON_LEVEL => self.weapon_level.map(|v| v.to_string()),
            _ => None,
        }
    }
}

/// Every marker this module knows, longest first so a prefix never shadows a longer name.
const MARKERS: [&str; 3] = [
    MARKER_CHARACTER_NAME,
    MARKER_RUNE_LEVEL,
    MARKER_WEAPON_LEVEL,
];

/// Expand `template` against `values`.
///
/// Outside a group an unresolved marker expands to nothing; inside `[ ... ]` it drops the whole
/// group. A group with no markers is literal text. A `[` with no `]` runs to the end: a template
/// typo degrades the text, never panics the game thread.
pub fn expand_row_header(template: &str, values: &RowHeaderValues) -> String {
    let mut out = String::with_capacity(template.len() + 32);
    let bytes = template.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'[' => {
                let start = i + 1;
                let end = template[start..]
                    .find(']')
                    .map_or(template.len(), |off| start + off);
                let (body, complete) = (
                    &template[start..end],
                    expand_group(&template[start..end], values),
                );
                if let Some(text) = complete {
                    out.push_str(&text);
                }
                debug_assert!(body.len() + start <= template.len());
                i = if end < template.len() { end + 1 } else { end };
            }
            b']' => {
                // A stray closer with no opener is literal text.
                out.push(']');
                i += 1;
            }
            _ => {
                if let Some((marker, text)) = take_marker(template, i, values) {
                    out.push_str(&text);
                    i += marker.len();
                } else {
                    let ch_len = char_len_at(template, i);
                    out.push_str(&template[i..i + ch_len]);
                    i += ch_len;
                }
            }
        }
    }
    out
}

/// Expand one optional group, or `None` when a marker inside it did not resolve.
fn expand_group(body: &str, values: &RowHeaderValues) -> Option<String> {
    let mut out = String::with_capacity(body.len() + 8);
    let mut i = 0usize;
    while i < body.len() {
        if let Some(marker) = MARKERS.iter().find(|m| body[i..].starts_with(**m)) {
            // The group is all-or-nothing: bail on the first unresolved marker.
            out.push_str(&values.resolve(marker)?);
            i += marker.len();
        } else {
            let ch_len = char_len_at(body, i);
            out.push_str(&body[i..i + ch_len]);
            i += ch_len;
        }
    }
    Some(out)
}

/// If a marker starts at `i`, return it and its expansion (empty when unresolved).
fn take_marker<'a>(text: &'a str, i: usize, values: &RowHeaderValues) -> Option<(&'a str, String)> {
    let marker = MARKERS.iter().find(|m| text[i..].starts_with(**m))?;
    Some((marker, values.resolve(marker).unwrap_or_default()))
}

/// Byte length of the UTF-8 character starting at `i`, so slicing a non-ASCII name cannot panic.
fn char_len_at(text: &str, i: usize) -> usize {
    text[i..].chars().next().map_or(1, char::len_utf8)
}

/// The shipped row header for a character row: name, plus the level and weapon-level groups when
/// their values are known. This is the one the DLL calls.
pub fn row_header_label(values: &RowHeaderValues) -> String {
    expand_row_header(SHIPPED_ROW_HEADER_TEMPLATE, values)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shipped_template_renders_name_level_and_weapon_level() {
        let v = RowHeaderValues::from_name("Maddened Bean")
            .with_rune_level(125)
            .with_weapon_level(25);
        assert_eq!(row_header_label(&v), "Maddened Bean, RL 125 WL 25");
    }

    #[test]
    fn an_unknown_weapon_level_drops_its_group_without_trailing_space() {
        let v = RowHeaderValues::from_name("Maddened Bean").with_rune_level(125);
        assert_eq!(row_header_label(&v), "Maddened Bean, RL 125");
    }

    #[test]
    fn an_unknown_level_leaves_the_bare_name() {
        let v = RowHeaderValues::from_name("Maddened Bean");
        assert_eq!(row_header_label(&v), "Maddened Bean");
    }

    /// The group is all-or-nothing: no dangling "Bean RL ".
    #[test]
    fn a_group_drops_entirely_when_any_marker_inside_it_is_unresolved() {
        let v = RowHeaderValues::from_name("Bean");
        assert_eq!(
            expand_row_header("%character_name[ RL %rune_level]", &v),
            "Bean"
        );
        assert_eq!(
            expand_row_header(
                "[%rune_level and %weapon_level]",
                &RowHeaderValues::default()
            ),
            ""
        );
    }

    /// The template renders correctly with and without a weapon level.
    #[test]
    fn weapon_level_zero_renders_but_absent_weapon_level_does_not() {
        let base = RowHeaderValues::from_name("Bean").with_rune_level(1);
        assert_eq!(row_header_label(&base), "Bean, RL 1");
        assert_eq!(
            row_header_label(&base.clone().with_weapon_level(0)),
            "Bean, RL 1 WL 0"
        );
    }

    /// An out-of-range value (a wrong offset) never reaches the label.
    #[test]
    fn implausible_values_are_refused_rather_than_rendered() {
        let v = RowHeaderValues::from_name("Bean")
            .with_rune_level(0)
            .with_weapon_level(26);
        assert_eq!(v.rune_level, None);
        assert_eq!(v.weapon_level, None);
        assert_eq!(row_header_label(&v), "Bean");

        let hi = RowHeaderValues::from_name("Bean")
            .with_rune_level(714)
            .with_weapon_level(-1);
        assert_eq!(hi.rune_level, None);
        assert_eq!(hi.weapon_level, None);

        let edges = RowHeaderValues::from_name("Bean")
            .with_rune_level(713)
            .with_weapon_level(25);
        assert_eq!(edges.rune_level, Some(713));
        assert_eq!(edges.weapon_level, Some(25));
    }

    /// Non-ASCII names must not panic the game thread.
    #[test]
    fn multibyte_names_and_templates_survive_expansion() {
        let v = RowHeaderValues::from_name("褪せ人・ツリー").with_rune_level(150);
        assert_eq!(row_header_label(&v), "褪せ人・ツリー, RL 150");
        assert_eq!(expand_row_header("★[ ☆%rune_level ☆]★", &v), "★ ☆150 ☆★");
    }

    /// A template typo must degrade the text, never panic a row populate.
    #[test]
    fn malformed_templates_degrade_instead_of_panicking() {
        let v = RowHeaderValues::from_name("Bean").with_rune_level(9);
        assert_eq!(
            expand_row_header("%character_name[ RL %rune_level", &v),
            "Bean RL 9"
        );
        assert_eq!(expand_row_header("%character_name]", &v), "Bean]");
        assert_eq!(expand_row_header("", &v), "");
        assert_eq!(expand_row_header("[]", &v), "");
        assert_eq!(expand_row_header("[literal]", &v), "literal");
    }

    /// Outside a group an unresolved marker expands to nothing, never the marker text.
    #[test]
    fn an_unresolved_marker_never_renders_its_own_name() {
        let out = expand_row_header("%character_name %rune_level", &RowHeaderValues::default());
        assert!(!out.contains('%'), "marker text leaked to the row: {out:?}");
        assert_eq!(out, " ");
    }

    /// `%rune_level` must not be shadowed by a shorter marker sharing its prefix.
    #[test]
    fn markers_are_matched_longest_first() {
        let v = RowHeaderValues::from_name("Bean")
            .with_rune_level(7)
            .with_weapon_level(3);
        assert_eq!(
            expand_row_header("%rune_level/%weapon_level/%character_name", &v),
            "7/3/Bean"
        );
    }
}
