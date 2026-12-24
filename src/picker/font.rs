use crate::ghostty_ffi;

#[derive(Clone)]
pub(crate) struct Typography {
    pub(crate) font: egui::FontId,
    pub(crate) matched_font: egui::FontId,
    pub(crate) row_height: f32,
    /// A terminal's cell across, in points: as many whole pixels. None for
    /// text that is not a terminal's, whose cell is as wide as its font.
    pub(crate) cell_width: Option<f32>,
}

impl Default for Typography {
    fn default() -> Self {
        Self {
            font: egui::FontId::monospace(14.0),
            matched_font: egui::FontId::monospace(14.0),
            row_height: 18.0,
            cell_width: None,
        }
    }
}

pub(crate) struct PickerFont {
    family: egui::FontFamily,
    bold_family: egui::FontFamily,
    cached: Option<((u32, u32, u32), Typography)>,
}

impl PickerFont {
    /// Text drawn in the terminal's `font`, or its bold one: see
    /// `Terminal::font`.
    pub(crate) fn new(ctx: &egui::Context, font: impl Fn(bool) -> Option<egui::FontData>) -> Self {
        let mut definitions = egui::FontDefinitions::default();
        let mut load = |bold, name: &str| {
            let Some(font) = font(bold) else {
                crate::error_log::warning(
                    "picker font",
                    "Terminal font export failed",
                    "Using egui monospace fallback",
                );
                return egui::FontFamily::Monospace;
            };
            let family = egui::FontFamily::Name(name.into());
            definitions
                .font_data
                .insert(name.into(), std::sync::Arc::new(font));
            let mut fallback = definitions.families[&egui::FontFamily::Monospace].clone();
            fallback.insert(0, name.into());
            definitions.families.insert(family.clone(), fallback);
            family
        };
        let family = load(false, "ghostty-terminal");
        let bold_family = load(true, "ghostty-terminal-bold");
        ctx.set_fonts(definitions);
        Self {
            family,
            bold_family,
            cached: None,
        }
    }

    /// Sized to the terminal's `cells`, across and down in pixels.
    pub(crate) fn typography(&mut self, ctx: &egui::Context, (width, height): (u32, u32)) -> Typography {
        self.for_cells(ctx, width, height)
    }

    fn for_cells(&mut self, ctx: &egui::Context, width: u32, height: u32) -> Typography {
        let scale = ctx.pixels_per_point();
        let key = (width, height, scale.to_bits());
        if let Some((previous, typography)) = &self.cached
            && *previous == key
        {
            return typography.clone();
        }
        // The terminal's fonts are the context's from the frame after
        // they were given to it (`new`), and a family it has not yet is
        // not asked of it, which it would not survive: a pane made
        // during a frame is sized to in that frame, when its shell has
        // started in a workspace that shows. The usual font does for
        // that frame, and is not kept.
        let bound = |family: &egui::FontFamily| ctx.fonts(|fonts| fonts.families().contains(family));
        let ready = bound(&self.family) && bound(&self.bold_family);
        let family = |family: &egui::FontFamily| if ready { family.clone() } else { egui::FontFamily::Monospace };
        let mut font = egui::FontId::new(14.0, family(&self.family));
        let advance = ctx.fonts_mut(|fonts| fonts.glyph_width(&font, 'M'));
        if advance > 0.0 && width > 0 {
            font.size *= width as f32 / scale / advance;
        }
        let typography = Typography {
            matched_font: egui::FontId::new(font.size, family(&self.bold_family)),
            font,
            row_height: (height as f32 / scale).max(1.0),
            cell_width: (width > 0).then_some(width as f32 / scale),
        };
        if ready {
            self.cached = Some((key, typography.clone()));
        } else {
            ctx.request_repaint();
        }
        typography
    }
}

pub(crate) fn variation_coords(data: &ghostty_ffi::FontData) -> egui::epaint::text::VariationCoords {
    let mut coords = egui::epaint::text::VariationCoords::default();
    for axis in data.variations.iter().take(data.variation_count as usize) {
        coords.push(&axis.tag.to_be_bytes(), axis.value);
    }
    coords
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exported_design_coordinates_preserve_bold_and_other_axes() {
        let mut data = ghostty_ffi::FontData::default();
        assert!(variation_coords(&data).as_ref().is_empty());
        data.variation_count = 2;
        data.variations[0] = ghostty_ffi::FontVariation {
            tag: u32::from_be_bytes(*b"wght"),
            value: 700.0,
        };
        data.variations[1] = ghostty_ffi::FontVariation {
            tag: u32::from_be_bytes(*b"wdth"),
            value: 95.0,
        };
        let coords = variation_coords(&data);
        assert_eq!(coords.as_ref()[0].0.to_be_bytes(), *b"wght");
        assert_eq!(coords.as_ref()[0].1, 700.0);
        assert_eq!(coords.as_ref()[1].0.to_be_bytes(), *b"wdth");
        assert_eq!(coords.as_ref()[1].1, 95.0);
    }

    #[test]
    fn sizing_tracks_cell_width_height_zoom_and_dpi() {
        let ctx = egui::Context::default();
        let mut font = PickerFont {
            family: egui::FontFamily::Monospace,
            bold_family: egui::FontFamily::Monospace,
            cached: None,
        };
        for (scale, width, height) in [(1.0, 10, 20), (1.0, 15, 30), (2.0, 30, 60)] {
            ctx.set_pixels_per_point(scale);
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                let typography = font.for_cells(ui.ctx(), width, height);
                let advance = ui
                    .ctx()
                    .fonts_mut(|fonts| fonts.glyph_width(&typography.font, 'M'));
                assert!((advance - width as f32 / scale).abs() < 0.1);
                assert_eq!(typography.row_height, height as f32 / scale);
                assert_eq!(typography.cell_width, Some(width as f32 / scale));
                assert_eq!(
                    font.for_cells(ui.ctx(), width, height).font,
                    typography.font
                );
            });
            output.textures_delta.clear();
        }
    }
}
