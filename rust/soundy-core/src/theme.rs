//! Unified visual theme and interaction constants shared across Soundy
//! clients (`soundy-desktop`, `soundy-android`, and the served WebUI).

pub type Rgb = [u8; 3];

#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ThemePreset {
    #[default]
    AmberStage,
    CyanStudio,
    EmeraldCue,
    VioletPulse,
    CrimsonLive,
    HighContrastStage,
    DaylightStage,
}

impl ThemePreset {
    pub const ALL: [ThemePreset; 7] = [
        ThemePreset::AmberStage,
        ThemePreset::CyanStudio,
        ThemePreset::EmeraldCue,
        ThemePreset::VioletPulse,
        ThemePreset::CrimsonLive,
        ThemePreset::HighContrastStage,
        ThemePreset::DaylightStage,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ThemePreset::AmberStage => "Amber Stage (Classic)",
            ThemePreset::CyanStudio => "Cyan Studio",
            ThemePreset::EmeraldCue => "Emerald Cue",
            ThemePreset::VioletPulse => "Violet Pulse",
            ThemePreset::CrimsonLive => "Crimson Live",
            ThemePreset::HighContrastStage => "High-Contrast Stage",
            ThemePreset::DaylightStage => "Daylight Stage (Light)",
        }
    }

    pub fn default_accent(self) -> Rgb {
        match self {
            ThemePreset::AmberStage => AMBER,
            ThemePreset::CyanStudio => [0x38, 0xbd, 0xf8],
            ThemePreset::EmeraldCue => [0x34, 0xd3, 0x99],
            ThemePreset::VioletPulse => [0xa7, 0x8b, 0xfa],
            ThemePreset::CrimsonLive => [0xf4, 0x3f, 0x5e],
            ThemePreset::HighContrastStage => [0xff, 0xd6, 0x0a],
            ThemePreset::DaylightStage => [0xd9, 0x77, 0x06],
        }
    }

    pub fn default_bg(self) -> Rgb {
        match self {
            ThemePreset::HighContrastStage => [0x04, 0x04, 0x06],
            ThemePreset::DaylightStage => [0xf1, 0xf4, 0xf8],
            _ => BG,
        }
    }

    pub fn default_panel(self) -> Rgb {
        match self {
            ThemePreset::HighContrastStage => [0x0b, 0x0c, 0x10],
            ThemePreset::DaylightStage => [0xff, 0xff, 0xff],
            _ => PANEL,
        }
    }
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct ThemeConfig {
    pub preset: ThemePreset,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub custom_accent: Option<Rgb>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub custom_bg: Option<Rgb>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub custom_panel: Option<Rgb>,
}

impl ThemeConfig {
    pub fn resolve(&self) -> ThemePalette {
        ThemePalette::from_config(self)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThemePalette {
    pub is_light: bool,
    pub bg: Rgb,
    pub topbar: Rgb,
    pub panel: Rgb,
    pub panel2: Rgb,
    pub input_bg: Rgb,
    pub btn_bg: Rgb,
    pub btn_hover: Rgb,
    pub btn_active: Rgb,
    pub line: Rgb,
    pub line2: Rgb,
    pub line_hover: Rgb,
    pub text: Rgb,
    pub dim: Rgb,
    pub dim2: Rgb,
    pub accent: Rgb,
    pub accent_hover: Rgb,
    pub accent_down: Rgb,
    pub accent_dark: Rgb,
    pub accent_sub: Rgb,
    pub accent_chip_bg: Rgb,
    pub accent_chip_border: Rgb,
    pub accent_row_bg: Rgb,
    pub accent_row_border: Rgb,
    pub accent_playing_bg: Rgb,
    pub accent_playing_press: Rgb,
    pub accent_selection: Rgb,
}

pub fn mix_rgb(a: Rgb, b: Rgb, t: f32) -> Rgb {
    let t = t.clamp(0.0, 1.0);
    [
        (a[0] as f32 + (b[0] as f32 - a[0] as f32) * t).round().clamp(0.0, 255.0) as u8,
        (a[1] as f32 + (b[1] as f32 - a[1] as f32) * t).round().clamp(0.0, 255.0) as u8,
        (a[2] as f32 + (b[2] as f32 - a[2] as f32) * t).round().clamp(0.0, 255.0) as u8,
    ]
}

fn luma(c: Rgb) -> f32 {
    0.299 * c[0] as f32 + 0.587 * c[1] as f32 + 0.114 * c[2] as f32
}

impl ThemePalette {
    pub fn from_config(cfg: &ThemeConfig) -> Self {
        let accent = cfg.custom_accent.unwrap_or_else(|| cfg.preset.default_accent());
        let bg = cfg.custom_bg.unwrap_or_else(|| cfg.preset.default_bg());
        let panel = cfg.custom_panel.unwrap_or_else(|| cfg.preset.default_panel());
        let is_light = luma(panel) > 135.0;

        let (topbar, panel2, input_bg, btn_bg, btn_hover, btn_active, line, line2, line_hover, text, dim, dim2) =
            if is_light {
                // Material You (M3) light tonal surface containers tinted by dynamic accent
                let surf_low = mix_rgb(mix_rgb(panel, [0xe2, 0xe8, 0xf0], 0.30), accent, 0.04);
                let surf_high = mix_rgb(mix_rgb(panel, [0xe8, 0xed, 0xf3], 0.52), accent, 0.06);
                let surf_highest = mix_rgb(mix_rgb(panel, [0xdc, 0xe3, 0xec], 0.62), accent, 0.08);
                (
                    surf_low,
                    surf_high,
                    mix_rgb(mix_rgb(bg, [0xe2, 0xe8, 0xf0], 0.42), accent, 0.04),
                    surf_highest,
                    mix_rgb(surf_highest, accent, 0.10),
                    mix_rgb(surf_highest, accent, 0.18),
                    mix_rgb(mix_rgb(panel, [0x94, 0xa3, 0xb8], 0.34), accent, 0.10),
                    mix_rgb(mix_rgb(panel, [0x64, 0x74, 0x8b], 0.40), accent, 0.14),
                    mix_rgb(mix_rgb(panel, [0x47, 0x55, 0x69], 0.52), accent, 0.18),
                    [0x12, 0x16, 0x20],
                    [0x49, 0x54, 0x66],
                    [0x67, 0x72, 0x84],
                )
            } else {
                // Material You (M3) dark tonal surface containers tinted subtly by accent
                let hc = cfg.preset == ThemePreset::HighContrastStage && cfg.custom_panel.is_none();
                let contrast_white = [0xff, 0xff, 0xff];
                let tint = if hc { 0.03 } else { 0.055 };
                let surf_low = mix_rgb(mix_rgb(bg, panel, 0.52), accent, tint * 0.75);
                let surf_high = mix_rgb(
                    mix_rgb(panel, contrast_white, if hc { 0.08 } else { 0.045 }),
                    accent,
                    tint,
                );
                let surf_highest = mix_rgb(
                    mix_rgb(panel, contrast_white, if hc { 0.12 } else { 0.075 }),
                    accent,
                    tint * 1.25,
                );
                (
                    surf_low,
                    surf_high,
                    mix_rgb(mix_rgb(bg, panel, 0.28), accent, tint * 0.5),
                    surf_highest,
                    mix_rgb(mix_rgb(panel, contrast_white, 0.13), accent, tint * 1.5),
                    mix_rgb(mix_rgb(panel, contrast_white, 0.18), accent, tint * 1.9),
                    if hc { mix_rgb(panel, accent, 0.35) } else { mix_rgb(mix_rgb(panel, contrast_white, 0.10), accent, 0.08) },
                    if hc { mix_rgb(panel, accent, 0.55) } else { mix_rgb(mix_rgb(panel, contrast_white, 0.17), accent, 0.12) },
                    mix_rgb(mix_rgb(panel, contrast_white, 0.26), accent, 0.18),
                    [0xef, 0xf2, 0xf7],
                    if hc { [0xb8, 0xc2, 0xd0] } else { [0x91, 0x9b, 0xaa] },
                    [0x66, 0x70, 0x7e],
                )
            };

        let accent_hover = mix_rgb(accent, [0xff, 0xff, 0xff], if is_light { 0.15 } else { 0.22 });
        let accent_down = mix_rgb(accent, [0x00, 0x00, 0x00], 0.12);
        let accent_dark = if luma(accent) > 138.0 {
            mix_rgb(accent, [0x08, 0x0a, 0x0e], 0.86)
        } else {
            [0xff, 0xff, 0xff]
        };
        let accent_sub = mix_rgb(accent_dark, accent, 0.24);

        Self {
            is_light,
            bg,
            topbar,
            panel,
            panel2,
            input_bg,
            btn_bg,
            btn_hover,
            btn_active,
            line,
            line2,
            line_hover,
            text,
            dim,
            dim2,
            accent,
            accent_hover,
            accent_down,
            accent_dark,
            accent_sub,
            accent_chip_bg: mix_rgb(panel, accent, 0.10),
            accent_chip_border: mix_rgb(panel, accent, 0.32),
            accent_row_bg: mix_rgb(panel, accent, 0.11),
            accent_row_border: mix_rgb(panel, accent, 0.45),
            accent_playing_bg: mix_rgb(panel, accent, 0.18),
            accent_playing_press: mix_rgb(panel, accent, 0.24),
            accent_selection: mix_rgb(panel, accent, 0.32),
        }
    }
}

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

// Material You (M3) shape tokens: ExtraLarge / Large / Medium / Control / Full Pill
pub const RADIUS_PANEL: u8 = 20;
pub const RADIUS_CARD: u8 = 16;
pub const RADIUS_ROW: u8 = 14;
pub const RADIUS_CONTROL: u8 = 12;
pub const RADIUS_PILL: u8 = 20;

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derives_distinct_palettes_for_presets_and_custom_colors() {
        let dark = ThemePalette::from_config(&ThemeConfig::default());
        assert!(!dark.is_light);
        assert_eq!(dark.accent, AMBER);

        let cyan = ThemePalette::from_config(&ThemeConfig {
            preset: ThemePreset::CyanStudio,
            ..Default::default()
        });
        assert!(!cyan.is_light);
        assert_eq!(cyan.accent, [0x38, 0xbd, 0xf8]);
        assert_ne!(cyan.accent_playing_bg, dark.accent_playing_bg);

        let light = ThemePalette::from_config(&ThemeConfig {
            preset: ThemePreset::DaylightStage,
            ..Default::default()
        });
        assert!(light.is_light);
        assert_ne!(light.text, dark.text);

        let custom = ThemePalette::from_config(&ThemeConfig {
            preset: ThemePreset::AmberStage,
            custom_accent: Some([0x12, 0x34, 0x56]),
            custom_bg: Some([0x05, 0x05, 0x05]),
            custom_panel: Some([0x11, 0x11, 0x14]),
        });
        assert_eq!(custom.accent, [0x12, 0x34, 0x56]);
        assert_eq!(custom.bg, [0x05, 0x05, 0x05]);
        assert_eq!(custom.panel, [0x11, 0x11, 0x14]);
    }
}
