//! Unified visual theme and interaction constants shared across Soundy
//! clients (`soundy-desktop`, `soundy-android`, and the served WebUI).

pub type Rgb = [u8; 3];

pub const BG: Rgb = [0x0b, 0x0d, 0x10];
pub const TOPBAR: Rgb = [0x0d, 0x10, 0x14];
pub const PANEL: Rgb = [0x12, 0x15, 0x19];
pub const PANEL2: Rgb = [0x18, 0x1c, 0x22];
pub const INPUT_BG: Rgb = [0x0d, 0x10, 0x14];

pub const BTN_BG: Rgb = [0x1a, 0x1f, 0x26];
pub const BTN_HOVER: Rgb = [0x22, 0x28, 0x33];
pub const BTN_ACTIVE: Rgb = [0x2a, 0x31, 0x3d];

pub const LINE: Rgb = [0x24, 0x2b, 0x34];
pub const LINE2: Rgb = [0x31, 0x3a, 0x46];
pub const LINE_HOVER: Rgb = [0x46, 0x52, 0x62];

pub const TEXT: Rgb = [0xe9, 0xed, 0xf2];
pub const DIM: Rgb = [0x8a, 0x94, 0xa2];
pub const DIM2: Rgb = [0x5f, 0x69, 0x75];

pub const AMBER: Rgb = [0xff, 0xb4, 0x54];
pub const AMBER_HOVER: Rgb = [0xff, 0xc3, 0x6d];
pub const AMBER_DOWN: Rgb = [0xf2, 0xa7, 0x48];
pub const AMBER_DARK: Rgb = [0x24, 0x16, 0x07];
pub const AMBER_SUB: Rgb = [0x3a, 0x25, 0x08];
pub const AMBER_CHIP_BG: Rgb = [0x20, 0x19, 0x0f];
pub const AMBER_CHIP_BORDER: Rgb = [0x4a, 0x37, 0x1f];
pub const AMBER_ROW_BG: Rgb = [0x1f, 0x19, 0x10];
pub const AMBER_ROW_BORDER: Rgb = [0x6b, 0x4a, 0x21];
pub const AMBER_PLAYING_BG: Rgb = [0x3a, 0x2c, 0x16];
pub const AMBER_PLAYING_PRESS: Rgb = [0x45, 0x33, 0x18];
pub const AMBER_SELECTION: Rgb = [0x5a, 0x3f, 0x1c];

pub const RED: Rgb = [0xff, 0x55, 0x66];
pub const RED_SOFT: Rgb = [0xff, 0xb3, 0xbb];
pub const RED_BG: Rgb = [0x22, 0x13, 0x16];
pub const RED_BG_DEEP: Rgb = [0x2a, 0x15, 0x19];
pub const RED_BORDER: Rgb = [0x5a, 0x2a, 0x30];
pub const RED_BORDER_STRONG: Rgb = [0x66, 0x2e, 0x37];

pub const GREEN: Rgb = [0x5e, 0xe3, 0x9a];
pub const GREEN_BG: Rgb = [0x13, 0x26, 0x1d];
pub const GREEN_BORDER: Rgb = [0x2d, 0x6b, 0x4d];

pub const MASTER_DEFAULT: f32 = 0.8;
pub const TRACK_GAIN_MAX: f32 = 1.5;

pub const RADIUS_PANEL: u8 = 14;
pub const RADIUS_CARD: u8 = 12;
pub const RADIUS_ROW: u8 = 10;
pub const RADIUS_CONTROL: u8 = 8;
pub const RADIUS_PILL: u8 = 12;

/// Uniform display formatter for duration/position shared across clients.
pub fn format_time_secs(seconds: f32) -> String {
    if !seconds.is_finite() || seconds <= 0.0 {
        return "0:00".to_string();
    }
    if seconds < 10.0 && seconds.fract() != 0.0 {
        return format!("{seconds:.1}s");
    }
    let whole = seconds.floor() as u64;
    format!("{}:{:02}", whole / 60, whole % 60)
}
