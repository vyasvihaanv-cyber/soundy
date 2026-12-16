//! Track identities and natural ordering, matching the legacy Node app.

use std::cmp::Ordering;
use std::path::Path;

use sha1::{Digest, Sha1};

/// Audio extensions the scanner understands (lowercase, without the dot).
pub const AUDIO_EXTENSIONS: &[&str] = &[
    "wav", "wave", "mp3", "ogg", "oga", "opus", "flac", "m4a", "aac", "webm",
];

/// The stable id for a library-relative path: first 12 hex chars of SHA-1.
///
/// Paths always use `/` separators so a library keeps its ids if it moves
/// between Windows and other systems.
pub fn track_id(rel: &str) -> String {
    let digest = Sha1::digest(rel.as_bytes());
    let mut out = String::with_capacity(12);
    for byte in digest.iter().take(6) {
        use std::fmt::Write;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// True when the path ends in one of the supported audio extensions.
pub fn is_audio_path(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| AUDIO_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}

/// Case-insensitive natural ordering: "Pad 2" sorts before "Pad 10".
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (a_lower, b_lower) = (a.to_lowercase(), b.to_lowercase());
    let mut ai = a_lower.char_indices().peekable();
    let mut bi = b_lower.char_indices().peekable();

    loop {
        match (ai.peek().copied(), bi.peek().copied()) {
            (None, None) => break,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some((_, ac)), Some((_, bc))) => {
                if ac.is_ascii_digit() && bc.is_ascii_digit() {
                    // Compare the full digit runs numerically (ignoring
                    // leading zeros), then by length for equal values.
                    let a_start = ai.peek().unwrap().0;
                    let mut a_end = a_start;
                    while let Some(&(idx, ch)) = ai.peek() {
                        if ch.is_ascii_digit() {
                            a_end = idx + ch.len_utf8();
                            ai.next();
                        } else {
                            break;
                        }
                    }
                    let b_start = bi.peek().unwrap().0;
                    let mut b_end = b_start;
                    while let Some(&(idx, ch)) = bi.peek() {
                        if ch.is_ascii_digit() {
                            b_end = idx + ch.len_utf8();
                            bi.next();
                        } else {
                            break;
                        }
                    }
                    let a_digits = a_lower[a_start..a_end].trim_start_matches('0');
                    let b_digits = b_lower[b_start..b_end].trim_start_matches('0');
                    match a_digits.len().cmp(&b_digits.len()).then_with(|| a_digits.cmp(b_digits)) {
                        Ordering::Equal => {}
                        other => return other,
                    }
                    continue;
                }
                match ac.cmp(&bc) {
                    Ordering::Equal => {
                        ai.next();
                        bi.next();
                    }
                    other => return other,
                }
            }
        }
    }

    // Equal ignoring case: keep a deterministic order between the originals.
    a.cmp(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn track_id_is_sha1_prefix_with_slashes() {
        // sha1("Drums/Kick 1.wav") = 9c0f3f7c...
        let id = track_id("Drums/Kick 1.wav");
        assert_eq!(id.len(), 12);
        assert!(id.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
        assert_eq!(id, track_id("Drums/Kick 1.wav"));
        assert_ne!(id, track_id("Drums\\Kick 1.wav"));
        // Stable known vector: sha1("a") = 86f7e437faa5a7fce15d1ddcb9eaeaea377667b8
        assert_eq!(track_id("a"), "86f7e437faa5");
    }

    #[test]
    fn audio_paths_are_case_insensitive() {
        assert!(is_audio_path(Path::new("x.WAV")));
        assert!(is_audio_path(Path::new("x.flac")));
        assert!(is_audio_path(Path::new("x.opus")));
        assert!(!is_audio_path(Path::new("x.txt")));
        assert!(!is_audio_path(Path::new("noext")));
    }

    #[test]
    fn natural_ordering_sorts_numbers_by_value() {
        let mut names = vec!["Pad 10", "Pad 2", "pad 1", "Pad 02", "Pad 2a"];
        names.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(names, vec!["pad 1", "Pad 02", "Pad 2", "Pad 2a", "Pad 10"]);
    }
}
