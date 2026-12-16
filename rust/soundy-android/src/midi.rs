//! Android USB MIDI hardware & `libamidi.so` capability probing without
//! requiring Java classes or `classes.dex` (`minSdkVersion 24`).

use soundy_core::midi_proto::MidiStatusSummary;

#[cfg(target_os = "android")]
pub fn amidi_library_present() -> bool {
    use std::ffi::CStr;
    // Dynamically probe `libamidi.so` (introduced in Android 10 / API 29) so
    // API 24-28 devices run without linker failures.
    let name = c"libamidi.so";
    let handle = unsafe { libc::dlopen(name.as_ptr(), libc::RTLD_LAZY) };
    if handle.is_null() {
        return false;
    }
    let sym = unsafe { libc::dlsym(handle, c"AMidiDevice_fromJava".as_ptr()) };
    let ok = !sym.is_null();
    unsafe { libc::dlclose(handle) };
    let _ = CStr::from_bytes_with_nul(b"AMidiDevice_fromJava\0");
    ok
}

#[cfg(not(target_os = "android"))]
pub fn amidi_library_present() -> bool {
    false
}

/// Inspects ALSA `/proc/asound/cards` cleanly for USB MIDI gadgets / host devices.
pub fn parse_asound_midi_cards(cards_text: &str) -> Vec<String> {
    let mut found = Vec::new();
    for line in cards_text.lines() {
        let trimmed = line.trim();
        let low = trimmed.to_ascii_lowercase();
        if low.contains("usb-audio") || low.contains("midi") || low.contains("f_midi") {
            found.push(trimmed.to_string());
        }
    }
    found
}

pub fn probe_midi_status() -> MidiStatusSummary {
    let cards = std::fs::read_to_string("/proc/asound/cards").unwrap_or_default();
    let usb_cards = parse_asound_midi_cards(&cards);
    let has_amidi = amidi_library_present();
    let active_device = usb_cards.first().cloned();
    let note = if !usb_cards.is_empty() {
        Some("USB MIDI interface active — plug-and-play CC/SysEx ready; enable USB Tethering for full scene & library sync without Dev Options".to_string())
    } else if has_amidi {
        Some("AMidi API 29+ available; switch phone USB mode to MIDI or USB Tethering".to_string())
    } else {
        Some("Enable USB Tethering on Android Settings for instant no-Dev-Options sync".to_string())
    };
    MidiStatusSummary {
        inputs: usb_cards.clone(),
        outputs: usb_cards,
        active_device,
        rx_count: 0,
        tx_count: 0,
        note,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_proc_asound_cards_for_usb_midi() {
        let sample = " 0 [qcomsndcard    ]: qcom - sm8250-mtp\n 1 [MIDI           ]: USB-Audio - Android USB MIDI Gadget\n";
        let cards = parse_asound_midi_cards(sample);
        assert_eq!(cards.len(), 1);
        assert!(cards[0].contains("Android USB MIDI Gadget"));
    }
}
