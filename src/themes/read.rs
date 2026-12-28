//! What a theme's file says. It is a file of Ghostty's configuration, of which only
//! the colors are read: all that is written as Ghostty takes it means the same here.
use crate::grid::Theme;
use nterm_session::lines::Colors;

type Rgb = [u8; 3];

/// Without a theme, and for all that a theme does not set.
pub(crate) const NONE: Theme = Theme {
    colors: Colors { foreground: [0xff; 3], background: [0x28, 0x2c, 0x34], palette: PALETTE },
    cursor: None,
    cursor_text: None,
    selection_foreground: None,
    selection_background: None,
};

const PALETTE: [Rgb; 256] = {
    let named: [u32; 16] = [
        0x1d1f21, 0xcc6666, 0xb5bd68, 0xf0c674, 0x81a2be, 0xb294bb, 0x8abeb7, 0xc5c8c6, 0x666666, 0xd54e53, 0xb9ca4a, 0xe7c547, 0x7aa6da,
        0xc397d8, 0x70c0b1, 0xeaeaea,
    ];
    const fn step(of: usize) -> u8 {
        if of == 0 { 0 } else { of as u8 * 40 + 55 }
    }
    let mut palette = [[0; 3]; 256];
    let mut i = 0;
    while i < 256 {
        palette[i] = match i {
            0..16 => [(named[i] >> 16) as u8, (named[i] >> 8) as u8, named[i] as u8],
            16..232 => [step((i - 16) / 36), step((i - 16) / 6 % 6), step((i - 16) % 6)],
            _ => [(i - 232) as u8 * 10 + 8; 3],
        };
        i += 1;
    }
    palette
};

const BLANK: [char; 2] = [' ', '\t'];

/// The theme that `text` is, and what is wrong in it, by line. What is right is
/// taken all the same.
pub(super) fn read(text: &str) -> (Theme, Vec<(usize, String)>) {
    let mut theme = NONE;
    let mut wrong = Vec::new();
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    for (at, line) in text.split('\n').enumerate() {
        let line = line.trim_matches([' ', '\t', '\r']);
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (key, value) = match line.split_once('=') {
            Some((key, value)) => (key.trim_matches(BLANK), Some(unquoted(value.trim_matches(BLANK)))),
            None => (line, None),
        };
        if let Err(error) = set(&mut theme, key, value) {
            wrong.push((at + 1, format!("{key}: {error}")));
        }
    }
    (theme, wrong)
}

fn unquoted(value: &str) -> &str {
    value.strip_prefix('"').and_then(|value| value.strip_suffix('"')).unwrap_or(value)
}

/// An empty value is the one that there is without a theme.
fn set(theme: &mut Theme, key: &str, value: Option<&str>) -> Result<(), String> {
    let plain = |unset: Rgb| match given(value)? {
        "" => Ok(unset),
        value => color(value).ok_or_else(|| invalid(value)),
    };
    let of_cell = || match given(value)? {
        // The color that the cell itself has, which is nterm's to choose.
        "" | "cell-foreground" | "cell-background" => Ok(None),
        value => color(value).map(Some).ok_or_else(|| invalid(value)),
    };
    match key {
        "foreground" => theme.colors.foreground = plain(NONE.colors.foreground)?,
        "background" => theme.colors.background = plain(NONE.colors.background)?,
        "cursor-color" => theme.cursor = of_cell()?,
        "cursor-text" => theme.cursor_text = of_cell()?,
        "selection-foreground" => theme.selection_foreground = of_cell()?,
        "selection-background" => theme.selection_background = of_cell()?,
        "palette" => match given(value)? {
            "" => theme.colors.palette = PALETTE,
            value => {
                let entry = value.split_once('=').and_then(|(at, value)| Some((index(at.trim_matches(BLANK))?, color(value)?)));
                let (at, color) = entry.ok_or_else(|| invalid(value))?;
                theme.colors.palette[usize::from(at)] = color;
            }
        },
        _ => {}
    }
    Ok(())
}

fn given(value: Option<&str>) -> Result<&str, String> {
    value.ok_or_else(|| "value required".into())
}

fn invalid(value: &str) -> String {
    format!("invalid value \"{value}\"")
}

fn index(text: &str) -> Option<u8> {
    let (radix, digits) = match text.get(..2).unwrap_or_default().to_ascii_lowercase().as_str() {
        "0x" => (16, &text[2..]),
        "0o" => (8, &text[2..]),
        "0b" => (2, &text[2..]),
        _ => (10, text),
    };
    u8::from_str_radix(digits, radix).ok()
}

/// `#rgb`, `#rrggbb` and so on up to four digits for each, the first two also
/// without the `#`, the name of a color of X11, `rgb:r/g/b` with one to four digits
/// for each, or `rgbi:r/g/b` with parts of one.
fn color(text: &str) -> Option<Rgb> {
    let text = text.trim_matches(BLANK);
    if !text.is_ascii() {
        return None;
    }
    if let Some(digits) = text.strip_prefix('#') {
        return matches!(digits.len(), 3 | 6 | 9 | 12).then(|| even(digits)).flatten();
    }
    if let Some(color) = named(text) {
        return Some(color);
    }
    if matches!(text.len(), 3 | 6) {
        return even(text);
    }
    if let Some(parts) = text.strip_prefix("rgb:") {
        return three(parts.split('/').map(hexadecimal));
    }
    three(text.strip_prefix("rgbi:")?.split('/').map(part_of_one))
}

fn even(digits: &str) -> Option<Rgb> {
    let each = digits.len() / 3;
    three((0..3).map(|i| hexadecimal(&digits[i * each..][..each])))
}

fn three(parts: impl Iterator<Item = Option<u8>>) -> Option<Rgb> {
    parts.collect::<Option<Vec<u8>>>()?.try_into().ok()
}

fn hexadecimal(digits: &str) -> Option<u8> {
    if !(1..=4).contains(&digits.len()) || !digits.bytes().all(|digit| digit.is_ascii_hexdigit()) {
        return None;
    }
    let most = (1 << (4 * digits.len())) - 1;
    Some((u32::from_str_radix(digits, 16).ok()? * 255 / most) as u8)
}

fn part_of_one(text: &str) -> Option<u8> {
    if !text.bytes().all(|digit| digit.is_ascii_digit() || digit == b'.') {
        return None;
    }
    let part: f64 = text.parse().ok()?;
    (part <= 1.0).then_some((part * 255.0) as u8)
}

/// X11's colors, each line with red, green and blue in columns of their own and
/// the name behind them.
fn named(name: &str) -> Option<Rgb> {
    let line = include_str!("../../ghostty/src/terminal/res/rgb.txt")
        .lines()
        .find(|line| line.get(12..).is_some_and(|of| of.trim_matches(BLANK).eq_ignore_ascii_case(name)))?;
    three([0, 4, 8].into_iter().map(|at| line[at..at + 3].trim().parse().ok()))
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// How a color is written, and what it is.
    pub(crate) const WRITTEN: &[(&str, Option<Rgb>)] = &[
        ("#0A0b0C", Some([10, 11, 12])),
        ("0a0B0c", Some([10, 11, 12])),
        ("  #aabbcc\t", Some([0xaa, 0xbb, 0xcc])),
        ("\"#aabbcc\"", Some([0xaa, 0xbb, 0xcc])),
        ("#345", Some([0x33, 0x44, 0x55])),
        ("FFF", Some([255; 3])),
        ("#fff000888", Some([255, 0, 136])),
        ("#ffff00008888", Some([255, 0, 136])),
        ("rgb:f/80/1234", Some([255, 128, 18])),
        ("rgbi:1.0/0.5/0", Some([255, 127, 0])),
        ("black", Some([0; 3])),
        ("Dark Slate Gray", Some([47, 79, 79])),
        ("forestgreen", Some([34, 139, 34])),
        ("\u{e9}00", None),
        ("#12345", None),
        ("#ggg", None),
        ("12345678", None),
        ("a", None),
        ("nocolor", None),
        ("rgb:1/2", None),
        ("rgb:1/2/3/4", None),
        ("rgb:12345/0/0", None),
        ("rgbi:2/0/0", None),
    ];

    #[test]
    fn colors_are_taken_as_they_may_be_written() {
        for (written, expected) in WRITTEN {
            let (theme, wrong) = read(&format!("background = {written}"));
            assert_eq!((theme.colors.background, wrong.is_empty()), (expected.unwrap_or(NONE.colors.background), expected.is_some()), "{written}");
        }
    }
}
