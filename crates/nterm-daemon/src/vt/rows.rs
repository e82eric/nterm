//! The library's rows as nterm's.
use ghostty_terminal::{Cell, Color, Row, Rows, Style};
use nterm_session::lines;

fn color(color: Color) -> lines::Color {
    match color.tag {
        1 => lines::Color::Palette(color.rgb[0]),
        2 => lines::Color::Rgb(color.rgb),
        _ => lines::Color::Default,
    }
}

/// The flags have the same bits in both.
fn style(style: &Style) -> lines::Style {
    use lines::Underline;
    lines::Style {
        foreground: color(style.foreground),
        background: color(style.background),
        underline_color: color(style.underline_color),
        underline: match style.underline {
            1 => Underline::Single,
            2 => Underline::Double,
            3 => Underline::Curly,
            4 => Underline::Dotted,
            5 => Underline::Dashed,
            _ => Underline::None,
        },
        flags: style.flags,
    }
}

pub fn page(rows: &Rows) -> lines::Page {
    let (colors, cursor) = (rows.colors(), rows.cursor());
    lines::Page {
        columns: rows.columns(),
        rows: rows.count(),
        lines: rows.iter().map(|(row, cells)| line(rows, row, cells)).collect(),
        above: 0,
        styles: rows.styles().iter().map(style).collect(),
        links: rows.links().map(|link| String::from_utf8_lossy(link).into_owned()).collect(),
        colors: Some(lines::Colors { foreground: colors.foreground, background: colors.background, palette: colors.palette }),
        cursor: lines::Cursor {
            at: cursor.in_view.then_some([cursor.x, cursor.y]),
            shape: match cursor.shape {
                0 => lines::CursorShape::Bar,
                2 => lines::CursorShape::Underline,
                3 => lines::CursorShape::HollowBlock,
                _ => lines::CursorShape::Block,
            },
            visible: cursor.visible,
            blinking: cursor.blinking,
            password_input: cursor.password_input,
            color: cursor.has_color.then_some(cursor.color),
            text: None,
        },
    }
}

fn line(rows: &Rows, row: &Row, cells: &[Cell]) -> lines::Line {
    use lines::{Span, Text};
    let character = |cell: &Cell| char::from_u32(cell.codepoint).unwrap_or(char::REPLACEMENT_CHARACTER);
    // What makes cells next to each other one span, but for a character of
    // several codepoints, which is one alone.
    let kind = |cell: &Cell| (cell.style, cell.link, cell.width, cell.codepoint == 0, cell.extra_len > 0);
    // The second cell of a wide character is part of its text.
    let mut rest = cells.iter().filter(|cell| cell.width != Cell::TAIL).peekable();
    let mut spans: Vec<Span> = Vec::new();
    while let Some(cell) = rest.next() {
        let mut alike = std::iter::from_fn(|| rest.next_if(|next| kind(next) == kind(cell)));
        let text = if cell.width == Cell::FILLER {
            Text::Filler
        } else if cell.codepoint == 0 {
            Text::Blank(1 + alike.count() as u16)
        } else if cell.extra_len > 0 {
            Text::Cluster {
                text: std::iter::once(cell.codepoint)
                    .chain(rows.extra(cell).iter().copied())
                    .map(|codepoint| char::from_u32(codepoint).unwrap_or(char::REPLACEMENT_CHARACTER))
                    .collect(),
                cells: if cell.width == Cell::WIDE { 2 } else { 1 },
            }
        } else {
            let mut text = String::with_capacity(16);
            text.push(character(cell));
            text.extend(alike.by_ref().map(character));
            if cell.width == Cell::WIDE { Text::Wide(text) } else { Text::Narrow(text) }
        };
        spans.push(Span { style: cell.style, link: cell.link, text });
    }
    if let Some(Span { style: 0, text: Text::Blank(_), .. }) = spans.last() {
        spans.pop();
    }
    lines::Line {
        hang: 0,
        spans,
        wraps: row.wraps,
        prompt: match row.prompt {
            1 => lines::Prompt::Primary,
            2 => lines::Prompt::Continuation,
            _ => lines::Prompt::None,
        },
        prompt_cells: cells.iter().any(|cell| cell.content == Cell::PROMPT),
        input_column: cells.iter().position(|cell| cell.content == Cell::INPUT).map(|x| x as u16),
        selected: row.selected(),
        form: None,
    }
}
