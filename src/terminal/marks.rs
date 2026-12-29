//! What is marked on rows that are drawn: the cursor of copy mode, what is
//! selected or found, and the labels of a quick select.
use egui::Color32;
use nfm_egui::copy_mode::{CellPosition, CellRange};
use nfm_page_renderer::cells::rgb;
use nterm_session::copying::{Mark, Shown};
use nterm_session::lines::{CELL, Color, Colors, Cursor, Line, Page, Span, Style, Styles, Text, Underline, push};

#[derive(Clone, Default, PartialEq)]
pub(crate) struct Marks {
    /// A cell has the colors of the first that covers it. A wide character
    /// has those of its first half.
    pub(crate) layers: Vec<Layer>,
    pub(crate) labels: Vec<Label>,
    pub(crate) cursor: Option<CellPosition>,
}

#[derive(Clone, PartialEq)]
pub(crate) struct Layer {
    pub(crate) ranges: Vec<CellRange>,
    pub(crate) paint: Paint,
}

/// The colors of cells that are marked.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Paint {
    /// None for the text's own.
    pub(crate) foreground: Option<Color32>,
    pub(crate) background: Color32,
    /// A cell with a background of its own is not given these: its colors
    /// change places.
    pub(crate) inverts: bool,
}

/// A character in place of the one in a cell, whatever layers cover that.
#[derive(Clone, PartialEq)]
pub(crate) struct Label {
    pub(crate) cell: CellPosition,
    pub(crate) letter: char,
    pub(crate) paint: Paint,
}

/// What is on a cell: one of the layers or of the labels.
#[derive(Clone, Copy, PartialEq)]
enum On {
    Nothing,
    Layer(u16),
    Label(u16),
}

/// The marks of a quick select, for the screen that has the hints it is of: see
/// `Shown::hints`.
#[derive(Clone, PartialEq)]
pub(crate) struct Labels {
    pub(crate) copy: u32,
    pub(crate) hints: u32,
    pub(crate) marks: Marks,
}

impl Marks {
    /// What `shown` says is marked, in the theme's colors.
    pub(crate) fn of(shown: &Shown) -> Self {
        let palette = crate::colors::palette();
        let paint = |foreground, background| Paint { foreground: Some(foreground), background, inverts: false };
        let mut marks = Self::default();
        for (mark, ranges) in &shown.marks {
            let paint = match mark {
                Mark::Yanked(strength) => yank_paint(*strength),
                Mark::Cursor => {
                    // What was yanked is over it.
                    let over = |cell: &CellPosition| marks.layers.iter().flat_map(|layer| &layer.ranges).any(|range| ((range.start.y, range.start.x)..=(range.end.y, range.end.x)).contains(&(cell.y, cell.x)));
                    marks.cursor = ranges.first().map(|range| range.start).filter(|cell| !over(cell));
                    continue;
                }
                Mark::Selected => selection_paint(),
                Mark::Picked => paint(palette.background, palette.match_highlight),
                Mark::Found => paint(palette.search_match_text, palette.search_match_background),
            };
            marks.layers.push(Layer { ranges: ranges.clone(), paint });
        }
        marks
    }

    /// Which rows of a page of `height` rows from `top` on have something on
    /// them.
    pub(crate) fn rows(&self, top: u64, height: u16) -> impl Iterator<Item = u16> {
        let labels = self.labels.iter().map(|label| label.cell.y..=label.cell.y);
        let ranges = self.layers.iter().flat_map(|layer| &layer.ranges).map(|range| range.start.y..=range.end.y);
        let cursor = self.cursor.iter().map(|cell| cell.y..=cell.y);
        ranges.chain(labels).chain(cursor).flat_map(move |rows| {
            let last = (*rows.end()).min(top + u64::from(height) - 1);
            ((*rows.start()).max(top)..=last).map(move |y| (y - top) as u16)
        })
    }

    /// Mark `page`, which has its colors, and whose first row is the one that
    /// the marks call `top`. The labels are all in it.
    pub(crate) fn put_on(&self, page: &mut Page, top: u64) {
        let colors = page.colors.as_ref().expect("the colors of the page");
        let on = self.on(top, page.rows.into(), page.columns.into());
        let mut styles = Styles::of(std::mem::take(&mut page.styles));
        page.lines.resize(page.rows.into(), Line::default());
        for (line, on) in page.lines.iter_mut().zip(on.chunks(page.columns.into())) {
            if let Some(first) = on.iter().find(|on| **on != On::Nothing) {
                if let Some(figure) = line.form.as_mut().and_then(|form| form.figure.as_mut()) {
                    // It has no text to be behind.
                    if let On::Layer(at) = first {
                        let color = self.layers[usize::from(*at)].paint.background;
                        figure.frame = Some([color.r(), color.g(), color.b()]);
                    }
                    continue;
                }
                let form = line.form.unwrap_or_default();
                // There are fewer of larger ones.
                let cells = (on.len() * CELL as usize / usize::from(form.size)).max(1);
                line.spans = self.marked(&line.spans, &on[..cells], colors, &mut styles);
            }
        }
        page.styles = styles.list;
        if let Some(cell) = self.cursor.filter(|cell| (top..top + u64::from(page.rows)).contains(&cell.y)) {
            let palette = crate::colors::palette();
            let color = rgb(palette.copy_cursor_background.unwrap_or(palette.accent));
            let y = (cell.y - top) as u16;
            let form = page.lines[usize::from(y)].form.as_mut();
            if let Some(figure) = form.and_then(|form| form.figure.as_mut()) {
                figure.frame = Some(color);
            } else {
                let text = Some(rgb(palette.background));
                page.cursor = Cursor { at: Some([cell.x as u16, y]), visible: true, color: Some(color), text, ..Cursor::default() };
            }
        }
    }

    /// What is on each cell of `height` rows from `top` on.
    fn on(&self, top: u64, height: u32, columns: u32) -> Vec<On> {
        let columns = columns as usize;
        let mut on = vec![On::Nothing; height as usize * columns];
        for (at, layer) in self.layers.iter().enumerate().rev() {
            for range in &layer.ranges {
                for y in range.start.y.max(top)..=range.end.y.min(top + u64::from(height) - 1) {
                    let row = (y - top) as usize * columns;
                    let first = if y == range.start.y { range.start.x as usize } else { 0 };
                    let last = if y == range.end.y { range.end.x as usize } else { columns - 1 };
                    on[row + first..=row + last].fill(On::Layer(at as u16));
                }
            }
        }
        for (label, at) in self.labels.iter().zip(0..) {
            on[(label.cell.y - top) as usize * columns + label.cell.x as usize] = On::Label(at);
        }
        on
    }

    /// The row of `spans`, with what is `on` its cells.
    fn marked(&self, spans: &[Span], on: &[On], colors: &Colors, styles: &mut Styles) -> Vec<Span> {
        let printed: usize = spans.iter().map(|span| span.text.cells()).sum();
        // A wide character is wider than a page of one column.
        let blank = Span { style: 0, link: 0, text: Text::Blank(on.len().saturating_sub(printed) as u16) };
        let mut marked = Vec::new();
        let mut at = 0;
        for span in spans.iter().chain([&blank]) {
            let own = usize::from(span.style).checked_sub(1).map_or_else(Style::default, |style| styles.list[style]);
            let mut put = |text, on| {
                let style = match on {
                    On::Nothing => span.style,
                    On::Layer(layer) => styles.place(self.layers[usize::from(layer)].paint.over(&own, colors)),
                    On::Label(label) => styles.place(Style {
                        underline: Underline::Single,
                        flags: Style::BOLD,
                        ..self.labels[usize::from(label)].paint.over(&own, colors)
                    }),
                };
                push(&mut marked, Span { style, link: span.link, text });
            };
            // Its characters, and how many cells each takes.
            let (mut chars, mut count, width) = match &span.text {
                Text::Narrow(text) => (text.as_str(), text.chars().count(), 1),
                Text::Wide(text) => (text.as_str(), text.chars().count(), 2),
                Text::Cluster { cells, .. } => ("", 1, usize::from(*cells)),
                Text::Blank(cells) => ("", usize::from(*cells), 1),
                Text::Filler => ("", 1, 1),
            };
            while count > 0 {
                let here = on[at];
                // A label is on one character alone.
                let alike = on[at..].iter().step_by(width).take(count).take_while(|on| **on == here).count();
                let (these, rest) = chars.split_at(chars.char_indices().nth(alike).map_or(chars.len(), |(byte, _)| byte));
                match (here, &span.text) {
                    // The other half of a wide one is blank, or has the next label.
                    (On::Label(_), _) => on[at..].iter().take(width).for_each(|on| match on {
                        On::Label(label) => put(Text::Narrow(self.labels[usize::from(*label)].letter.into()), *on),
                        _ => put(Text::Blank(1), *on),
                    }),
                    (_, Text::Narrow(_)) => put(Text::Narrow(these.into()), here),
                    (_, Text::Wide(_)) => put(Text::Wide(these.into()), here),
                    (_, Text::Blank(_)) => put(Text::Blank(alike as u16), here),
                    (_, whole) => put(whole.clone(), here),
                }
                (chars, count, at) = (rest, count - alike, at + alike * width);
            }
        }
        if marked.last().is_some_and(|last| last.style == 0 && matches!(last.text, Text::Blank(_))) {
            marked.pop();
        }
        marked
    }
}

fn selection_paint() -> Paint {
    Paint { foreground: None, background: crate::colors::palette().selection_background, inverts: true }
}

/// The yank pulse background at `strength`, from the terminal background up to
/// the selection color pushed toward the text color: lighter on dark themes and
/// darker on light ones, so it always stands out from the selection.
fn yank_pulse_background(palette: &crate::colors::UiPalette, strength: f32) -> Color32 {
    let peak = crate::colors::blend(palette.selection_background, palette.text, 0.30);
    crate::colors::blend(palette.background, peak, strength)
}

/// Only the background changes, so the copied text keeps its colors, but for
/// cells with one of their own, as in the selection.
fn yank_paint(strength: f32) -> Paint {
    Paint { background: yank_pulse_background(&crate::colors::palette(), strength), ..selection_paint() }
}

impl Paint {
    /// `style`, marked. The colors it is not given are its own, as they are
    /// seen: an inverse cell's have changed places.
    fn over(&self, style: &Style, colors: &Colors) -> Style {
        let mut style = *style;
        let or = |color, default| if color == Color::Default { Color::Rgb(default) } else { color };
        if style.flags & Style::INVERSE != 0 {
            (style.foreground, style.background) = (or(style.background, colors.background), or(style.foreground, colors.foreground));
            style.flags &= !Style::INVERSE;
        }
        let behind = match style.background {
            Color::Default => colors.background,
            Color::Palette(index) => colors.palette[usize::from(index)],
            Color::Rgb(rgb) => rgb,
        };
        if self.inverts && behind != colors.background {
            (style.foreground, style.background) = (Color::Rgb(behind), or(style.foreground, colors.foreground));
            return style;
        }
        if let Some(color) = self.foreground {
            style.foreground = Color::Rgb(rgb(color));
        }
        style.background = Color::Rgb(rgb(self.background));
        style
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nterm_session::lines::{Figure, Form};

    /// A page need not be a held copy's: this one has links, a character of
    /// several codepoints, a cell left free, and fewer rows than it is high.
    #[test]
    fn marks_leave_what_a_page_says_of_its_text() {
        let bold = Style { flags: Style::BOLD, ..Style::default() };
        let span = |style, link, text| Span { style, link, text };
        let cluster = Text::Cluster { text: "e\u{301}".into(), cells: 1 };
        let text = vec![span(1, 1, Text::Narrow("abc".into())), span(0, 0, cluster.clone()), span(0, 2, Text::Wide("界".into())), span(1, 0, Text::Filler)];
        let line = Line { spans: text, wraps: true, ..Line::default() };
        let colors = Colors { foreground: [200; 3], background: [0; 3], palette: [[0; 3]; 256] };
        let mut page = Page {
            above: 0,
            columns: 7,
            rows: 3,
            lines: vec![line.clone(), line.clone()],
            styles: vec![bold],
            links: vec!["one".into(), "two".into()],
            colors: Some(colors),
            cursor: Default::default(),
        };
        let at = |x, y| CellPosition { x, y };
        let paint = Paint { foreground: None, background: Color32::from_rgb(9, 0, 0), inverts: false };
        let ranges = vec![CellRange { start: at(1, 11), end: at(6, 11) }, CellRange { start: at(5, 12), end: at(5, 12) }];
        let labels = vec![Label { cell: at(4, 11), letter: 'x', paint }];
        Marks { layers: vec![Layer { ranges, paint }], labels, cursor: None }.put_on(&mut page, 10);
        let red = Color::Rgb([9, 0, 0]);
        let marked = |style| Style { background: red, ..style };
        let label = Style { underline: Underline::Single, ..marked(bold) };
        assert_eq!(page.styles, [bold, marked(bold), marked(Style::default()), label]);
        assert_eq!(page.lines[0], line);
        let expected = vec![
            span(1, 1, Text::Narrow("a".into())),
            span(2, 1, Text::Narrow("bc".into())),
            span(3, 0, cluster),
            span(4, 2, Text::Narrow("x".into())),
            span(3, 2, Text::Blank(1)),
            span(2, 0, Text::Filler),
        ];
        assert_eq!(page.lines[1], Line { spans: expected, ..line });
        assert_eq!(page.lines[2].spans, [span(0, 0, Text::Blank(5)), span(3, 0, Text::Blank(1))]);
    }

    /// All of a figure is marked, and only the cells there are of a line of larger text.
    #[test]
    fn a_marked_figure_has_a_frame() {
        let figure = Figure { number: 7, column: 0, size: [400, 200], frame: None };
        let form = Form { height: 200, figure: Some(figure), ..Form::default() };
        let title = Line { spans: vec![Span { style: 0, link: 0, text: Text::Narrow("abc".into()) }], form: Some(Form { height: 200, size: 200, ..Form::default() }), ..Line::default() };
        let mut page = Page {
            columns: 7,
            rows: 5,
            lines: vec![title, Line { form: Some(form), ..Line::default() }],
            above: 0,
            styles: Vec::new(),
            links: Vec::new(),
            colors: Some(Colors { foreground: [200; 3], background: [0; 3], palette: [[0; 3]; 256] }),
            cursor: Default::default(),
        };
        let paint = Paint { foreground: None, background: Color32::from_rgb(9, 0, 0), inverts: false };
        let range = CellRange { start: CellPosition { x: 0, y: 4 }, end: CellPosition { x: 6, y: 5 } };
        Marks { layers: vec![Layer { ranges: vec![range], paint }], ..Marks::default() }.put_on(&mut page, 4);
        assert_eq!(page.lines[0].spans.iter().map(|span| span.text.cells()).sum::<usize>(), 3);
        assert!(page.lines[1].spans.is_empty());
        assert_eq!(page.lines[1].form.unwrap().figure, Some(Figure { frame: Some([9, 0, 0]), ..figure }));
        assert_eq!(page.check(), Ok(()));
    }

    #[test]
    fn yank_pulse_stands_out_from_the_selection_and_fades() {
        use crate::colors::{UiPalette, contrast};
        let theme = |background, foreground, selection_background| {
            let colors = Colors { foreground, background, palette: [[0; 3]; 256] };
            UiPalette::from_theme(&crate::grid::Theme { colors, selection_background: Some(selection_background), ..crate::themes::NONE })
        };
        // Dark, light, and light with a white selection.
        for palette in [
            theme([0x1e; 3], [0xd4; 3], [0x26, 0x4f, 0x78]),
            theme([0xff; 3], [0x33; 3], [0xad, 0xd6, 0xff]),
            theme([0xff; 3], [0x33; 3], [0xff; 3]),
        ] {
            let stand_out = |color| contrast(color, palette.background);
            let peak = yank_pulse_background(&palette, 1.0);
            assert!(stand_out(peak) > stand_out(palette.selection_background));
            let faded = yank_pulse_background(&palette, nfm_egui::copy_mode::YANK_PULSE[4]);
            assert!(stand_out(faded) < stand_out(peak));
        }
    }
}
