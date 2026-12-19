//! Colours, type and spacing.
//!
//! The look follows the recorder: a dark grey desk with one lit display.

use egui::{Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Stroke, Theme, Visuals};
use vs_proto::meter_db;

pub const DESK: Color32 = Color32::from_rgb(0x17, 0x19, 0x1C);
pub const STRIP: Color32 = Color32::from_rgb(0x22, 0x25, 0x29);
/// Inputs sit on a cooler grey, so the two groups are told apart at a glance.
pub const STRIP_INPUT: Color32 = Color32::from_rgb(0x1F, 0x26, 0x2D);
pub const WELL: Color32 = Color32::from_rgb(0x0E, 0x10, 0x12);
pub const BUTTON: Color32 = Color32::from_rgb(0x31, 0x35, 0x3B);
pub const BUTTON_HOVER: Color32 = Color32::from_rgb(0x3D, 0x42, 0x49);
pub const LINE: Color32 = Color32::from_rgb(0x3A, 0x3F, 0x46);
pub const TEXT: Color32 = Color32::from_rgb(0xE4, 0xE7, 0xEA);
pub const DIM: Color32 = Color32::from_rgb(0x9A, 0xA1, 0xAA);
pub const FAINT: Color32 = Color32::from_rgb(0x5B, 0x62, 0x6B);
/// The lit display.
pub const GLASS: Color32 = Color32::from_rgb(0x0F, 0x1E, 0x24);
pub const LCD: Color32 = Color32::from_rgb(0x8F, 0xDD, 0xEE);
pub const LCD_DIM: Color32 = Color32::from_rgb(0x4B, 0x7F, 0x8D);

pub const RECORD: Color32 = Color32::from_rgb(0xF0, 0x4A, 0x4A);
pub const PLAY: Color32 = Color32::from_rgb(0x3F, 0xC3, 0x80);
pub const MUTE: Color32 = Color32::from_rgb(0xF2, 0xA3, 0x3A);
pub const SOLO: Color32 = Color32::from_rgb(0xF4, 0xDC, 0x4E);
pub const SOURCE: Color32 = Color32::from_rgb(0xC0, 0x8B, 0xF5);

/// What the mixer with faders of its own does.
pub const HAND: Color32 = Color32::from_rgb(0xFF, 0x8F, 0xC8);

pub const ROUND: CornerRadius = CornerRadius::same(3);

/// Text on top of a lit colour.
pub const ON_LIT: Color32 = Color32::from_rgb(0x14, 0x12, 0x10);

pub fn text(size: f32) -> FontId {
    FontId::proportional(size)
}

/// Digits that do not move when they change.
pub fn digits(size: f32) -> FontId {
    FontId::monospace(size)
}

/// Colour of a meter at a code of 0 to 54.
pub fn meter(code: u8) -> Color32 {
    match meter_db(code) {
        Some(db) if db >= 0.0 => RECORD,
        Some(db) if db >= -4.0 => MUTE,
        _ => PLAY,
    }
}

/// Uses the desktop's interface fonts when they are installed.
fn fonts() -> FontDefinitions {
    let mut fonts = FontDefinitions::default();
    for (family, name, paths) in [
        (
            FontFamily::Proportional,
            "interface",
            ["/usr/share/fonts/rsms-inter-fonts/Inter-Medium.ttf", "/usr/share/fonts/inter/Inter-Medium.ttf"],
        ),
        (
            FontFamily::Monospace,
            "digits",
            [
                "/usr/share/fonts/adwaita-mono-fonts/AdwaitaMono-Regular.ttf",
                "/usr/share/fonts/Adwaita/AdwaitaMono-Regular.ttf",
            ],
        ),
    ] {
        if let Some(bytes) = paths.iter().find_map(|path| std::fs::read(path).ok()) {
            fonts.font_data.insert(name.into(), FontData::from_owned(bytes).into());
            fonts.families.entry(family).or_default().insert(0, name.into());
        }
    }
    fonts
}

pub fn install(ctx: &egui::Context) {
    ctx.set_fonts(fonts());
    ctx.set_theme(Theme::Dark);
    ctx.all_styles_mut(|style| {
        let mut visuals = Visuals::dark();
        visuals.panel_fill = DESK;
        visuals.window_fill = STRIP;
        visuals.window_stroke = Stroke::new(1.0, LINE);
        visuals.extreme_bg_color = WELL;
        visuals.selection.bg_fill = LCD_DIM;
        visuals.selection.stroke = Stroke::new(1.5, LCD);
        for (widget, fill) in [
            (&mut visuals.widgets.inactive, BUTTON),
            (&mut visuals.widgets.hovered, BUTTON_HOVER),
            (&mut visuals.widgets.active, BUTTON_HOVER),
            (&mut visuals.widgets.open, BUTTON_HOVER),
        ] {
            widget.weak_bg_fill = fill;
            widget.bg_fill = fill;
            widget.bg_stroke = Stroke::NONE;
            widget.fg_stroke = Stroke::new(1.0, TEXT);
            widget.corner_radius = ROUND;
            widget.expansion = 0.0;
        }
        visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
        visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, LINE);
        style.visuals = visuals;
        for font in style.text_styles.values_mut() {
            *font = match font.family {
                FontFamily::Monospace => digits(13.0),
                _ => text(13.0),
            };
        }
        style.spacing.item_spacing = egui::vec2(6.0, 6.0);
        style.spacing.button_padding = egui::vec2(10.0, 5.0);
    });
}
