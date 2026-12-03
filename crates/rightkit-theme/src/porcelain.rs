//! Porcelain: the page-body design tokens for native UIs.
//!
//! The same values as `@rightkit/theme`'s `porcelain.css` and `PORCELAIN`, as `0xRRGGBB` integers. They
//! describe the body of a window: page, cards, ink, hairline, status colours and the liquid form's gradient
//! stops. They never describe an app shell's chrome (sidebar, titlebar, selected-row fuse); the shell's
//! tokens come from `resolve_brand` and stay with the shell owner.

/// A colour as `0xRRGGBB`.
pub type Rgb = u32;

/// The hairline: a colour and an opacity in 0..=255.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hairline {
    pub rgb: Rgb,
    pub alpha: u8,
}

/// The page-body colours for one appearance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Palette {
    pub page: Rgb,
    pub sidebar: Rgb,
    pub card: Rgb,
    pub ink: Rgb,
    pub secondary_ink: Rgb,
    pub tertiary_ink: Rgb,
    pub hairline: Hairline,
    pub success: Rgb,
    pub warning: Rgb,
    pub warning_background: Rgb,
    /// Highlight, middle and edge of the liquid form at rest.
    pub liquid: [Rgb; 3],
    /// Highlight, middle and edge of the liquid form when a question is waiting.
    pub amber: [Rgb; 3],
}

pub const LIGHT: Palette = Palette {
    page: 0xf7f6f2,
    sidebar: 0xf2f0ea,
    card: 0xffffff,
    ink: 0x181715,
    secondary_ink: 0x57534e,
    tertiary_ink: 0x6f6962,
    hairline: Hairline {
        rgb: 0x181715,
        alpha: 28,
    },
    success: 0x2f6b4f,
    warning: 0x8a4b08,
    warning_background: 0xfbf1de,
    liquid: [0xfbfaf6, 0xb9d6c8, 0xd9c29b],
    amber: [0xfff6e2, 0xe9b872, 0xc2772b],
};

pub const DARK: Palette = Palette {
    page: 0x0f0f10,
    sidebar: 0x141415,
    card: 0x1a1a1c,
    ink: 0xf3f1ec,
    secondary_ink: 0xb5b0a8,
    tertiary_ink: 0x948f87,
    hairline: Hairline {
        rgb: 0xffffff,
        alpha: 28,
    },
    success: 0x7fc4a2,
    warning: 0xe9b872,
    warning_background: 0x2b2217,
    liquid: [0xf3f1ec, 0x6fa892, 0xb4996a],
    amber: [0xfff6e2, 0xe9b872, 0xc2772b],
};

impl Palette {
    /// The palette for an appearance.
    pub const fn for_dark(dark: bool) -> &'static Palette {
        if dark {
            &DARK
        } else {
            &LIGHT
        }
    }
}

pub const PAGE_TITLE_SIZE: u32 = 32;
pub const PAGE_TITLE_WEIGHT: u32 = 600;
pub const PAGE_TITLE_TRACKING_EM: f32 = -0.03;
pub const SECTION_TITLE_SIZE: u32 = 15;
pub const SECTION_TITLE_WEIGHT: u32 = 600;
pub const CARD_RADIUS: f32 = 16.0;
pub const BUTTON_RADIUS: f32 = 10.0;
pub const BUTTON_MIN_HEIGHT: f32 = 44.0;
