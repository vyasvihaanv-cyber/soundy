//! Material Design Icons (Round) font data and verified Unicode codepoints
//! sourced from `https://github.com/google/material-design-icons`.
//!
//! Embedded offline so Desktop and Android share crisp vector icon glyphs
//! across every button, tab, pad, and modal with zero runtime network I/O.

/// Embedded `MaterialIconsRound-Regular.otf` font bytes.
pub const MATERIAL_ICONS_ROUND_OTF: &[u8] =
    include_bytes!("../assets/MaterialIconsRound-Regular.otf");

// Verified codepoints from `MaterialIconsRound-Regular.codepoints`
pub const ADD: &str = "\u{e145}";
pub const ARCHIVE: &str = "\u{e149}";
pub const ARROW_DOWN: &str = "\u{e5db}";
pub const ARROW_UP: &str = "\u{e5d8}";
pub const AUTO_FIX: &str = "\u{e663}";
pub const BLUETOOTH: &str = "\u{e1a7}";
pub const BOLT: &str = "\u{ea0b}";
pub const BOOKMARK: &str = "\u{e866}";
pub const BOOKMARK_ADD: &str = "\u{e598}";
pub const CAMPAIGN: &str = "\u{ef49}";
pub const CHECK: &str = "\u{e5ca}";
pub const CHECK_CIRCLE: &str = "\u{e86c}";
pub const CHEVRON_LEFT: &str = "\u{e5cb}";
pub const CHEVRON_RIGHT: &str = "\u{e5cc}";
pub const CLOSE: &str = "\u{e5cd}";
pub const COPY: &str = "\u{f08a}";
pub const DELETE: &str = "\u{e872}";
pub const DESCRIPTION: &str = "\u{e873}";
pub const DRAG_INDICATOR: &str = "\u{e945}";
pub const EDIT: &str = "\u{e3c9}";
pub const EQUALIZER: &str = "\u{e01d}";
pub const FACT_CHECK: &str = "\u{f0c5}";
pub const FLASH_ON: &str = "\u{e3e7}";
pub const FOLDER_OPEN: &str = "\u{e2c8}";
pub const FOLDER_ZIP: &str = "\u{eb2c}";
pub const GRAPHIC_EQ: &str = "\u{e1b8}";
pub const GRID_VIEW: &str = "\u{e9b0}";
pub const HEADPHONES: &str = "\u{f01f}";
pub const INFO: &str = "\u{e88e}";
pub const KEYBOARD: &str = "\u{e312}";
pub const LAYERS: &str = "\u{e53b}";
pub const LIBRARY_MUSIC: &str = "\u{e030}";
pub const LOCK: &str = "\u{e897}";
pub const LOCK_OPEN: &str = "\u{e898}";
pub const LOOP_ICON: &str = "\u{e028}";
pub const MIC: &str = "\u{e029}";
pub const MUSIC_NOTE: &str = "\u{e405}";
pub const NOTIFICATIONS: &str = "\u{e7f4}";
pub const PALETTE: &str = "\u{e40a}";
pub const PAUSE: &str = "\u{e034}";
pub const PIANO: &str = "\u{e521}";
pub const PICTURE_AS_PDF: &str = "\u{e415}";
pub const PLAY: &str = "\u{e037}";
pub const QR_CODE: &str = "\u{e00a}";
pub const QUEUE_MUSIC: &str = "\u{e03d}";
pub const REFRESH: &str = "\u{e5d5}";
pub const REPEAT: &str = "\u{e040}";
pub const SAVE: &str = "\u{e161}";
pub const SEARCH: &str = "\u{e8b6}";
pub const SETTINGS: &str = "\u{e8b8}";
pub const SKIP_NEXT: &str = "\u{e044}";
pub const SKIP_PREV: &str = "\u{e045}";
pub const SPEAKER: &str = "\u{e32d}";
pub const STOP: &str = "\u{e047}";
pub const SWAP_HORIZ: &str = "\u{e8d4}";
pub const SWIPE: &str = "\u{e9ec}";
pub const SYSTEM_UPDATE: &str = "\u{e62a}";
pub const TUNE: &str = "\u{e429}";
pub const UPLOAD_FILE: &str = "\u{e9fc}";
pub const USB: &str = "\u{e1e0}";
pub const VOLUME_OFF: &str = "\u{e04f}";
pub const VOLUME_UP: &str = "\u{e050}";
pub const WARNING: &str = "\u{e002}";
pub const WIFI: &str = "\u{e63e}";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_material_icons_otf_and_codepoints_are_valid() {
        assert!(MATERIAL_ICONS_ROUND_OTF.starts_with(b"OTTO"));
        let all = [
            ADD,
            ARROW_DOWN,
            ARROW_UP,
            BLUETOOTH,
            BOOKMARK,
            BOOKMARK_ADD,
            CHECK,
            CHECK_CIRCLE,
            CLOSE,
            COPY,
            DELETE,
            DESCRIPTION,
            EDIT,
            EQUALIZER,
            FACT_CHECK,
            FLASH_ON,
            FOLDER_OPEN,
            FOLDER_ZIP,
            GRAPHIC_EQ,
            GRID_VIEW,
            HEADPHONES,
            KEYBOARD,
            LAYERS,
            LOCK,
            LOCK_OPEN,
            MUSIC_NOTE,
            PALETTE,
            PIANO,
            PICTURE_AS_PDF,
            PLAY,
            QR_CODE,
            QUEUE_MUSIC,
            REFRESH,
            REPEAT,
            SEARCH,
            SETTINGS,
            SKIP_NEXT,
            SKIP_PREV,
            STOP,
            SWAP_HORIZ,
            TUNE,
            USB,
            VOLUME_OFF,
            VOLUME_UP,
            WARNING,
        ];
        for glyph in all {
            let mut chars = glyph.chars();
            let ch = chars.next().expect("glyph has char");
            assert!(chars.next().is_none());
            assert!(('\u{e000}'..='\u{f8ff}').contains(&ch));
        }
    }
}
