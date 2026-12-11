use gpui::{Hsla, rgb};

pub struct Theme;

impl Theme {
    pub fn bg_app() -> Hsla {
        rgb(0x090c10).into()
    }
    pub fn bg_sidebar() -> Hsla {
        rgb(0x0d1117).into()
    }
    pub fn bg_card() -> Hsla {
        rgb(0x131922).into()
    }
    pub fn bg_surface() -> Hsla {
        rgb(0x1b2330).into()
    }
    pub fn bg_surface_hover() -> Hsla {
        rgb(0x232d3d).into()
    }
    pub fn bg_stage() -> Hsla {
        rgb(0x06080c).into()
    }
    pub fn border() -> Hsla {
        rgb(0x243042).into()
    }
    pub fn accent() -> Hsla {
        rgb(0x3b82f6).into()
    }
    pub fn accent_hover() -> Hsla {
        rgb(0x2563eb).into()
    }
    pub fn danger() -> Hsla {
        rgb(0xef4444).into()
    }
    pub fn success() -> Hsla {
        rgb(0x22c55e).into()
    }
    pub fn warning() -> Hsla {
        rgb(0xf59e0b).into()
    }
    pub fn text_primary() -> Hsla {
        rgb(0xf1f5f9).into()
    }
    pub fn text_secondary() -> Hsla {
        rgb(0x94a3b8).into()
    }
    pub fn text_muted() -> Hsla {
        rgb(0x64748b).into()
    }
}
