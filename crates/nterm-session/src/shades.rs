//! Colors of a theme that nterm works out from its terminal's own: what is beside text, and
//! what tells things apart that are read as text. A window and a page have the same.
use crate::lines::Colors;

pub type Rgb = [u8; 3];

const WHITE: Rgb = [255; 3];
const BLACK: Rgb = [0; 3];

/// `a` with so much of `b` in it, from 0 to 1.
pub fn blend(a: Rgb, b: Rgb, amount: f32) -> Rgb {
    [0, 1, 2].map(|i| (f32::from(a[i]) * (1.0 - amount) + f32::from(b[i]) * amount).round() as u8)
}

fn luminance(color: Rgb) -> f32 {
    let [red, green, blue] = color.map(|value| {
        let value = f32::from(value) / 255.0;
        if value <= 0.04045 { value / 12.92 } else { ((value + 0.055) / 1.055).powf(2.4) }
    });
    0.2126 * red + 0.7152 * green + 0.0722 * blue
}

pub fn contrast(a: Rgb, b: Rgb) -> f32 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

pub fn is_dark(background: Rgb) -> bool {
    contrast(WHITE, background) > contrast(BLACK, background)
}

/// `color`, or as much nearer to white or black as it takes to be read on `background`.
pub fn readable(color: Rgb, background: Rgb) -> Rgb {
    let reads = |color: &Rgb| contrast(*color, background) >= 4.5;
    let target = if is_dark(background) { WHITE } else { BLACK };
    (0..=20).map(|step| blend(color, target, step as f32 / 20.0)).find(reads).unwrap_or(target)
}

/// See `UiPalette` of the window for what each is for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shades {
    pub background: Rgb,
    pub text: Rgb,
    pub panel: Rgb,
    pub muted: Rgb,
    pub border: Rgb,
    pub accent: Rgb,
    /// The theme's blue.
    pub link: Rgb,
    pub success: Rgb,
    pub warning: Rgb,
    pub error: Rgb,
}

impl Shades {
    pub fn of(colors: &Colors) -> Self {
        let (background, text) = (colors.background, colors.foreground);
        let panel = blend(background, text, 0.06);
        let palette = |index: usize| readable(colors.palette[index], panel);
        Self {
            background,
            text,
            panel,
            muted: readable(blend(background, text, 0.60), panel),
            border: blend(background, text, 0.20),
            accent: palette(6),
            link: palette(4),
            success: palette(2),
            warning: palette(3),
            error: palette(1),
        }
    }
}
