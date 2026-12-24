//! Desktop color roles and theme definitions for retro but modern presentation.

use super::view::{App, StartWindow, Theme};
use serde::Deserialize;
use slint::{Color, ComponentHandle, RgbaColor};
use std::{fs, path::Path};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeKind {
    Night,
    Light,
    GreenScreen,
}

impl ThemeKind {
    #[cfg(test)]
    pub const ALL: [Self; 3] = [Self::Night, Self::Light, Self::GreenScreen];

    pub fn name(self) -> &'static str {
        match self {
            Self::Night => "Night",
            Self::Light => "Light",
            Self::GreenScreen => "Green Screen",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Night => Self::Light,
            Self::Light => Self::GreenScreen,
            Self::GreenScreen => Self::Night,
        }
    }

    pub fn is_dark(self) -> bool {
        match self {
            Self::Night | Self::GreenScreen => true,
            Self::Light => false,
        }
    }

    pub fn palette(self) -> PaletteColors {
        match self {
            Self::Night => PaletteColors {
                background: hex("#0e1416"),
                surface: hex("#172124"),
                surface_header: hex("#1c2729"),
                surface_popover: hex("#1c2729"),
                screen_bg: hex("#070b0c"),
                line: hex("#283538"),
                line_dim: hex("#354447"),
                text: hex("#f4f0df"),
                text_body: hex("#c9d3d2"),
                text_dim: hex("#8fa1a2"),
                text_muted: hex("#6f8284"),
                muted: hex("#2a383b"),
                accent: hex("#e5c15b"),
                accent_dim: hex("#3a3219"),
                accent_bright: hex("#f1d98a"),
                info: hex("#6e9fd4"),
                info_dim: hex("#1a2d44"),
                info_bright: hex("#e4f0fb"),
                success: hex("#5cb85c"),
                warning: hex("#e8a65c"),
                error: hex("#d9534f"),
            },
            Self::Light => PaletteColors {
                background: hex("#f5f2eb"),
                surface: hex("#eae5d9"),
                surface_header: hex("#dfd9cc"),
                surface_popover: hex("#e2dccf"),
                screen_bg: hex("#1a1a1a"),
                line: hex("#d2cbbd"),
                line_dim: hex("#bfb7a7"),
                text: hex("#1f2527"),
                text_body: hex("#2e383a"),
                text_dim: hex("#5c686a"),
                text_muted: hex("#7f8d8f"),
                muted: hex("#dbd4c5"),
                accent: hex("#b08210"),
                accent_dim: hex("#f0e2b8"),
                accent_bright: hex("#7c5c0b"),
                info: hex("#1e5a96"),
                info_dim: hex("#d7e6f6"),
                info_bright: hex("#123a66"),
                success: hex("#2e7d32"),
                warning: hex("#b26a00"),
                error: hex("#c62828"),
            },
            Self::GreenScreen => PaletteColors {
                background: hex("#0f380f"),
                surface: hex("#306230"),
                surface_header: hex("#306230"),
                surface_popover: hex("#255225"),
                screen_bg: hex("#0f380f"),
                line: hex("#1e4d1e"),
                line_dim: hex("#1a421a"),
                text: hex("#9bbc0f"),
                text_body: hex("#8bac0f"),
                text_dim: hex("#8bac0f"),
                text_muted: hex("#306230"),
                muted: hex("#173f17"),
                accent: hex("#9bbc0f"),
                accent_dim: hex("#0f380f"),
                accent_bright: hex("#9bbc0f"),
                info: hex("#9bbc0f"),
                info_dim: hex("#8bac0f"),
                info_bright: hex("#0f380f"),
                success: hex("#9bbc0f"),
                warning: hex("#8bac0f"),
                error: hex("#0f380f"),
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PaletteColors {
    pub background: Color,
    pub surface: Color,
    pub surface_header: Color,
    pub surface_popover: Color,
    pub screen_bg: Color,
    pub line: Color,
    pub line_dim: Color,
    pub text: Color,
    pub text_body: Color,
    pub text_dim: Color,
    pub text_muted: Color,
    pub muted: Color,
    pub accent: Color,
    pub accent_dim: Color,
    pub accent_bright: Color,
    pub info: Color,
    pub info_dim: Color,
    pub info_bright: Color,
    pub success: Color,
    pub warning: Color,
    pub error: Color,
}

pub fn hex(s: &str) -> Color {
    try_hex(s).unwrap_or_else(|| {
        Color::from(RgbaColor {
            red: 0,
            green: 0,
            blue: 0,
            alpha: 255,
        })
    })
}

pub fn try_hex(s: &str) -> Option<Color> {
    let s = s.strip_prefix('#')?;
    if s.len() == 6 && s.is_ascii() {
        let r = u8::from_str_radix(&s[0..2], 16).ok()?;
        let g = u8::from_str_radix(&s[2..4], 16).ok()?;
        let b = u8::from_str_radix(&s[4..6], 16).ok()?;
        Some(Color::from(RgbaColor {
            red: r,
            green: g,
            blue: b,
            alpha: 255,
        }))
    } else {
        None
    }
}

#[allow(dead_code)]
#[derive(Debug, Deserialize)]
pub struct UserTheme {
    pub name: String,
    pub dark: Option<bool>,
    pub background: Option<String>,
    pub surface: Option<String>,
    pub line: Option<String>,
    pub text: Option<String>,
    pub text_body: Option<String>,
    pub text_dim: Option<String>,
    pub accent: Option<String>,
    pub info: Option<String>,
    pub success: Option<String>,
    pub warning: Option<String>,
    pub error: Option<String>,
}

#[allow(dead_code)]
pub fn load_user_theme(path: &Path) -> Result<(String, bool, PaletteColors), String> {
    let content = fs::read_to_string(path).map_err(|e| format!("Cannot read theme file: {e}"))?;
    let toml: UserTheme = toml_parse(&content).map_err(|e| format!("Invalid theme TOML: {e}"))?;

    let default = ThemeKind::Night.palette();
    let validate = |key: &str, opt: &Option<String>, fallback: Color| -> Result<Color, String> {
        match opt {
            Some(s) => try_hex(s).ok_or_else(|| format!("Invalid hex color for '{key}': {s}")),
            None => Ok(fallback),
        }
    };

    let colors = PaletteColors {
        background: validate("background", &toml.background, default.background)?,
        surface: validate("surface", &toml.surface, default.surface)?,
        surface_header: validate("surface", &toml.surface, default.surface_header)?,
        surface_popover: validate("surface", &toml.surface, default.surface_popover)?,
        screen_bg: default.screen_bg,
        line: validate("line", &toml.line, default.line)?,
        line_dim: validate("line", &toml.line, default.line_dim)?,
        text: validate("text", &toml.text, default.text)?,
        text_body: validate("text_body", &toml.text_body, default.text_body)?,
        text_dim: validate("text_dim", &toml.text_dim, default.text_dim)?,
        text_muted: default.text_muted,
        muted: default.muted,
        accent: validate("accent", &toml.accent, default.accent)?,
        accent_dim: default.accent_dim,
        accent_bright: default.accent_bright,
        info: validate("info", &toml.info, default.info)?,
        info_dim: default.info_dim,
        info_bright: default.info_bright,
        success: validate("success", &toml.success, default.success)?,
        warning: validate("warning", &toml.warning, default.warning)?,
        error: validate("error", &toml.error, default.error)?,
    };

    let dark = toml.dark.unwrap_or(true);
    Ok((toml.name, dark, colors))
}

#[allow(dead_code)]
fn toml_parse(s: &str) -> Result<UserTheme, String> {
    let mut name = String::new();
    let mut dark = None;
    let mut background = None;
    let mut surface = None;
    let mut line = None;
    let mut text = None;
    let mut text_body = None;
    let mut text_dim = None;
    let mut accent = None;
    let mut info = None;
    let mut success = None;
    let mut warning = None;
    let mut error = None;

    for line_str in s.lines() {
        let line_str = line_str.trim();
        if line_str.is_empty() || line_str.starts_with('#') {
            continue;
        }
        let Some((key, val)) = line_str.split_once('=') else {
            return Err(format!("Expected key = value on: {line_str}"));
        };
        let key = key.trim();
        let val = val.trim().trim_matches('"');
        match key {
            "name" => name = val.to_string(),
            "dark" => dark = Some(val == "true"),
            "background" => background = Some(val.to_string()),
            "surface" => surface = Some(val.to_string()),
            "line" => line = Some(val.to_string()),
            "text" => text = Some(val.to_string()),
            "text_body" => text_body = Some(val.to_string()),
            "text_dim" => text_dim = Some(val.to_string()),
            "accent" => accent = Some(val.to_string()),
            "info" => info = Some(val.to_string()),
            "success" => success = Some(val.to_string()),
            "warning" => warning = Some(val.to_string()),
            "error" => error = Some(val.to_string()),
            _ => {}
        }
    }
    if name.is_empty() {
        return Err("Theme requires a 'name' field".into());
    }
    Ok(UserTheme {
        name,
        dark,
        background,
        surface,
        line,
        text,
        text_body,
        text_dim,
        accent,
        info,
        success,
        warning,
        error,
    })
}

pub fn apply(app: &App, kind: ThemeKind) {
    let colors = kind.palette();
    apply_colors(app, &colors);
    app.set_theme_name(kind.name().into());
    app.set_theme_dark(kind.is_dark());
}

pub fn apply_colors(app: &App, colors: &PaletteColors) {
    set_colors(&app.global::<Theme>(), colors);
}

pub fn apply_start(app: &StartWindow, kind: ThemeKind) {
    set_colors(&app.global::<Theme>(), &kind.palette());
    app.set_theme_name(kind.name().into());
    app.set_theme_dark(kind.is_dark());
}

fn set_colors(theme: &Theme<'_>, colors: &PaletteColors) {
    theme.set_background(colors.background);
    theme.set_surface(colors.surface);
    theme.set_surface_header(colors.surface_header);
    theme.set_surface_popover(colors.surface_popover);
    theme.set_screen_bg(colors.screen_bg);
    theme.set_line(colors.line);
    theme.set_line_dim(colors.line_dim);
    theme.set_text(colors.text);
    theme.set_text_body(colors.text_body);
    theme.set_text_dim(colors.text_dim);
    theme.set_text_muted(colors.text_muted);
    theme.set_muted(colors.muted);
    theme.set_accent(colors.accent);
    theme.set_accent_dim(colors.accent_dim);
    theme.set_accent_bright(colors.accent_bright);
    theme.set_info(colors.info);
    theme.set_info_dim(colors.info_dim);
    theme.set_info_bright(colors.info_bright);
    theme.set_success(colors.success);
    theme.set_warning(colors.warning);
    theme.set_error(colors.error);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_valid_user_theme() {
        let dir = std::env::temp_dir();
        let path = dir.join("valid_theme.toml");
        fs::write(
            &path,
            r##"
name = "Custom Gold"
dark = true
background = "#121212"
surface = "#1e1e1e"
accent = "#ffd700"
"##,
        )
        .unwrap();

        let (name, dark, palette) = load_user_theme(&path).unwrap();
        assert_eq!(name, "Custom Gold");
        assert!(dark);
        assert_eq!(palette.background, hex("#121212"));
        assert_eq!(palette.accent, hex("#ffd700"));
        let _ = fs::remove_file(path);
    }

    #[test]
    fn rejects_invalid_hex_color() {
        let dir = std::env::temp_dir();
        let path = dir.join("invalid_theme.toml");
        fs::write(
            &path,
            r##"
name = "Bad Theme"
background = "not-a-color"
"##,
        )
        .unwrap();

        let result = load_user_theme(&path);
        assert!(result.is_err());
        assert!(result.unwrap_err().contains("Invalid hex color"));
        let _ = fs::remove_file(path);
    }

    #[test]
    fn try_hex_rejects_six_byte_non_ascii_without_panicking() {
        assert!(try_hex("#\u{65e5}\u{672c}").is_none());
        assert!(try_hex("#\u{00e9}\u{00e9}\u{00e9}").is_none());
    }

    /// Teal is green and blue both well above red and close to each other.
    fn is_teal(color: Color) -> bool {
        let red = i16::from(color.red());
        let green = i16::from(color.green());
        let blue = i16::from(color.blue());
        green > red + 20 && blue > red + 20 && (green - blue).abs() < 25
    }

    fn contrast(foreground: Color, background: Color) -> f64 {
        fn channel(value: u8) -> f64 {
            let value = f64::from(value) / 255.0;
            if value <= 0.04045 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        }
        let luminance = |color: Color| {
            0.2126 * channel(color.red())
                + 0.7152 * channel(color.green())
                + 0.0722 * channel(color.blue())
        };
        let (high, low) = {
            let left = luminance(foreground);
            let right = luminance(background);
            (left.max(right), left.min(right))
        };
        (high + 0.05) / (low + 0.05)
    }

    #[test]
    fn night_and_light_info_is_blue_and_badge_text_is_readable() {
        for kind in [ThemeKind::Night, ThemeKind::Light] {
            let palette = kind.palette();
            for color in [palette.info, palette.info_dim, palette.info_bright] {
                assert!(!is_teal(color), "{kind:?} still has a teal info color");
            }
            assert!(
                contrast(palette.info_bright, palette.info_dim) >= 4.5,
                "{kind:?} co-player badge"
            );
            assert!(
                contrast(palette.accent_bright, palette.accent_dim) >= 4.5,
                "{kind:?} you badge"
            );
            assert!(
                contrast(palette.text_body, palette.muted) >= 4.5,
                "{kind:?} paused badge"
            );
            assert_ne!(palette.info_dim, palette.accent_dim);
            assert_ne!(palette.info_dim, palette.muted);
            assert_ne!(palette.accent_dim, palette.muted);
        }
    }

    /// Green Screen has four phosphor shades, so its three owner badges
    /// differ by fill as well as by label: You is the dark screen with a
    /// bright edge, Co-player is lit (dark text on a light fill), and Paused
    /// is a dim well. Every label still reads at 4.5 to 1.
    #[test]
    fn green_screen_badges_are_readable_and_distinct() {
        let palette = ThemeKind::GreenScreen.palette();
        let ramp = ["#0f380f", "#306230", "#8bac0f", "#9bbc0f"].map(hex);
        for role in [
            palette.info,
            palette.info_dim,
            palette.info_bright,
            palette.accent_dim,
        ] {
            assert!(ramp.contains(&role), "badge colours stay on the ramp");
        }
        assert!(contrast(palette.info_bright, palette.info_dim) >= 4.5);
        assert!(contrast(palette.accent_bright, palette.accent_dim) >= 4.5);
        assert!(contrast(palette.text_body, palette.muted) >= 4.5);
        assert_ne!(palette.info_dim, palette.accent_dim);
        assert_ne!(palette.info_dim, palette.muted);
        assert_ne!(palette.accent_dim, palette.muted);
        for fill in [palette.info_dim, palette.accent_dim, palette.muted] {
            assert_ne!(fill, palette.surface_header, "a badge is not the header");
        }
        // The meter track shares the muted role and sits on a card.
        assert_ne!(palette.muted, palette.surface);
    }

    #[test]
    fn a_user_theme_can_still_set_info() {
        let path = std::env::temp_dir().join(format!(
            "pokebrute-info-theme-{}-{}.toml",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::write(
            &path,
            r##"
name = "Custom Blue"
dark = true
info = "#224466"
"##,
        )
        .unwrap();
        let (name, dark, palette) = load_user_theme(&path).unwrap();
        assert_eq!(name, "Custom Blue");
        assert!(dark);
        assert_eq!(palette.info, hex("#224466"));
        let _ = fs::remove_file(path);
    }
}
