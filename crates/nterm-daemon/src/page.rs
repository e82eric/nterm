//! Pages: panes that show markdown in place of a shell. A program in a pane's shell reads
//! one and asks for it, and here it becomes lines and figures: see `Copy::of_page` for how
//! it is shown. Nothing of a page is run, and nothing but the program that asks reads files
//! for it.
use nfm_figure::Figure;
use nfm_markdown::{DocumentWriter, Theme, events};
use nterm_session::lines::Colors;
use nterm_session::lines::document::Document;
use nterm_session::pipe;
use nterm_session::protocol::{Control, Frame, PaneId};
use nterm_session::shades::{Shades, is_dark};
use nterm_session::form;
use bincode::Options as _;
use pulldown_cmark::{Event, Tag, TagEnd};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::{BufReader, Read, Write};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// What a page is, all its files together.
const LARGEST: u64 = 32 << 20;
/// What its text is, which is many times as large when it is laid out.
const LONGEST: u64 = 4 << 20;

/// What a program asks for: see `Frame::Page`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Ask {
    /// A pane after the program's own, or a float.
    Show { float: bool, title: String, source: Source },
    /// Another in the pane that has one, whose reader stays where they are.
    Replace { page: PaneId, title: String, source: Source },
    Close { page: PaneId },
}

/// A page as it was written.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Source {
    pub text: String,
    /// The files of the pictures in it, by what it calls each.
    pub pictures: BTreeMap<String, Vec<u8>>,
}

impl Source {
    /// The markdown of `from`, with the pictures that it names, from `folder` if that is
    /// not a whole path. And why each it goes without is not there: its description is
    /// shown for it.
    pub fn read(from: impl Read, folder: &Path) -> Result<(Self, Vec<String>), String> {
        let larger = || format!("a page is no more than {} MiB with its pictures", LARGEST >> 20);
        let mut text = Vec::new();
        from.take(LONGEST + 1).read_to_end(&mut text).map_err(|error| format!("the page cannot be read: {error}"))?;
        if text.len() as u64 > LONGEST {
            return Err(format!("the text of a page is no more than {} MiB", LONGEST >> 20));
        }
        let mut left = LARGEST - text.len() as u64;
        if text.is_empty() {
            return Err("there is nothing in the page".into());
        }
        let text = String::from_utf8_lossy(&text).into_owned();
        let (mut pictures, mut without) = (BTreeMap::new(), Vec::new());
        for name in pictures_of(&text) {
            if pictures.contains_key(&name) {
                continue;
            }
            let path = unescaped(&name);
            // One of another machine's, or no file at all. Windows has two ways to say so:
            // `\\host` and `\??\UNC\host`.
            let start = path.trim_start().replace('\\', "/");
            if start.starts_with("//") || start.starts_with("/?") {
                without.push(format!("{path}: only files of this machine are shown"));
                continue;
            }
            let at = folder.join(path);
            let mut bytes = Vec::new();
            match std::fs::File::open(&at).and_then(|file| file.take(left + 1).read_to_end(&mut bytes)) {
                Ok(length) => left = left.checked_sub(length as u64).ok_or_else(larger)?,
                Err(error) => {
                    without.push(format!("{}: {error}", at.display()));
                    continue;
                }
            }
            pictures.insert(name, bytes);
        }
        Ok((Self { text, pictures }, without))
    }

    /// Its first heading, if it has one that says something.
    pub fn title(&self) -> Option<String> {
        let mut events = events(&self.text).skip_while(|event| !matches!(event, Event::Start(Tag::Heading { .. })));
        events.next()?;
        let mut title = String::new();
        for event in events.take_while(|event| !matches!(event, Event::End(TagEnd::Heading(_)))) {
            match event {
                Event::Text(part) | Event::Code(part) => title.push_str(&part),
                Event::SoftBreak | Event::HardBreak => title.push(' '),
                _ => {}
            }
        }
        let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
        (!title.is_empty()).then(|| title.chars().take(120).collect())
    }
}

/// What `markdown` calls its pictures: those of a kind that is drawn, on a disk.
fn pictures_of(markdown: &str) -> Vec<String> {
    let is_drawn = |name: &String| {
        let kind = Path::new(name).extension().and_then(|kind| kind.to_str()).unwrap_or("").to_ascii_lowercase();
        !name.contains("://") && !name.starts_with("data:") && ["svg", "png", "jpg", "jpeg", "gif", "webp"].contains(&kind.as_str())
    };
    let named = events(markdown).filter_map(|event| match event {
        Event::Start(Tag::Image { dest_url, .. }) => Some(dest_url.into_string()),
        _ => None,
    });
    named.filter(is_drawn).collect()
}

/// `path` with what is escaped in it as in a URL put back.
fn unescaped(path: &str) -> String {
    let mut parts = path.split('%');
    let mut bytes = parts.next().unwrap_or("").as_bytes().to_vec();
    for part in parts {
        let escaped = part.get(..2).filter(|hex| hex.bytes().all(|digit| digit.is_ascii_hexdigit()));
        match escaped.and_then(|hex| u8::from_str_radix(hex, 16).ok()) {
            Some(byte) => {
                bytes.push(byte);
                bytes.extend(&part.as_bytes()[2..]);
            }
            None => bytes.extend([b"%", part.as_bytes()].concat()),
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Ask the daemon that serves `session`, for a program in the shell of pane `pane`. The
/// pane of the page, or why it was not done.
pub fn ask(session: &str, pane: PaneId, ask: &Ask) -> Result<PaneId, String> {
    let lost = |error: std::io::Error| format!("unable to reach the session daemon: {error}");
    let connection = pipe::connect(session).map_err(lost)?;
    let mut writer = connection.writer().map_err(lost)?;
    let bytes = form().serialize(ask).map_err(|error| error.to_string())?;
    Frame::Page { pane, bytes }.write(&mut writer).and_then(|()| writer.flush()).map_err(lost)?;
    let mut reader = BufReader::new(connection.reader().map_err(lost)?);
    let answer = loop {
        match Frame::read(&mut reader) {
            Ok(Frame::Control(Control::PageShown { pane })) => break Ok(pane),
            Ok(Frame::Control(Control::Error { message, .. })) => break Err(message),
            Ok(_) => {}
            Err(error) => break Err(format!("the session daemon did not answer: {error}")),
        }
    };
    connection.close();
    answer
}

impl Ask {
    pub(crate) fn decode(bytes: &[u8]) -> Result<Self, String> {
        form().deserialize(bytes).map_err(|error| format!("what was asked cannot be read: {error}"))
    }
}

/// Figures by their numbers. No two of a daemon's have the same.
pub(crate) type Figures = Vec<(u64, Arc<Figure>)>;

/// `source` in a terminal's colors. Its figures that are among `before` keep their numbers,
/// and are not sent again.
pub(crate) fn made(source: &Source, colors: &Colors, before: &Figures) -> (Document, Figures) {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let mut writer = DocumentWriter::default();
    writer.markdown(&source.text, &theme(colors), &|name| source.pictures.get(name).cloned());
    let (mut document, figures) = writer.finish();
    // Two that are alike are two all the same.
    let mut before: Vec<_> = before.iter().collect();
    let number = |figure: Figure| match before.iter().position(|(_, before)| **before == figure) {
        Some(at) => before.remove(at).clone(),
        None => (NEXT.fetch_add(1, Ordering::Relaxed), Arc::new(figure)),
    };
    let figures: Figures = figures.into_iter().map(number).collect();
    for drawing in document.paragraphs.iter_mut().filter_map(|line| line.figure.as_mut()) {
        drawing.number = figures[drawing.number as usize].0;
    }
    (document, figures)
}

fn theme(colors: &Colors) -> Theme {
    let Shades { background, text, panel, muted, border, accent, link, success, warning, error } = Shades::of(colors);
    Theme {
        // The terminal's own.
        text: None,
        headings: vec![accent, link, success],
        heading_sizes: vec![150, 120, 100],
        heading_line: Some(border),
        heading_space: 50,
        code: warning,
        code_background: Some(panel),
        inline_code_background: Some(panel),
        code_theme: Some(if is_dark(background) { "gruvbox-dark" } else { "gruvbox-light" }.into()),
        link,
        quote: muted,
        marker: muted,
        alerts: [link, success, accent, warning, error],
        figures: Some(nfm_figure::Colors { background, panel, line: border, text, muted, a: link, b: success, c: warning, warn: error }),
        ..Theme::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A page has the pictures of this machine that it names, by the names it has for them,
    /// and says which it goes without.
    #[test]
    fn a_page_has_the_pictures_it_names() {
        let folder = std::env::temp_dir().join(format!("nterm-page-{}", std::process::id()));
        std::fs::create_dir_all(folder.join("a b")).unwrap();
        std::fs::write(folder.join("a b/flow.svg"), "<svg/>").unwrap();
        std::fs::write(folder.join("secret.txt"), "no picture").unwrap();
        let text = "---\nname: x\n---\nBefore\n\n# How `it`\n\n![flow](a%20b/flow.svg) ![flow](a%20b/flow.svg) ![](gone.png)\n\n\
                    ![](https://example.com/x.png) ![](secret.txt) ![](//no.example/s/x.png) ![](%5C%5Cno.example%5Cs%5Cy.png) ![](%5C%3F%3F%5CUNC%5Cno.example%5Cs%5Cz.png)\n\n```\n![](in-code.png)\n```\n";
        let read = Source::read(text.as_bytes(), &folder);
        std::fs::remove_dir_all(&folder).unwrap();
        let (page, without) = read.unwrap();
        assert_eq!(page.pictures, BTreeMap::from([("a%20b/flow.svg".to_owned(), b"<svg/>".to_vec())]));
        assert_eq!((page.text.as_str(), page.title().as_deref()), (text, Some("How it")));
        assert_eq!(without.len(), 4, "{without:?}");
        assert!(without[0].contains("gone.png") && without[1..].iter().all(|error| error.contains("of this machine")), "{without:?}");
        assert!(Source::read(std::io::empty(), Path::new(".")).is_err());
        assert!(Source::read(std::io::repeat(b' '), Path::new(".")).is_err());
        assert_eq!([unescaped("a%2Fb%2"), unescaped("50%"), unescaped("%C3%A9%zz")], ["a/b%2", "50%", "é%zz"]);
    }

    #[test]
    fn a_figure_that_was_there_before_keeps_its_number() {
        let colors = Colors { foreground: [255; 3], background: [0; 3], palette: [[128; 3]; 256] };
        let svg = |width: u32| format!("```svg\n<svg viewBox=\"0 0 {width} 5\"><rect class=\"box\"/></svg>\n```\n\n");
        let page = |widths: &[u32]| Source { text: widths.iter().map(|width| svg(*width)).collect(), ..Source::default() };
        let numbers = |figures: &Figures| figures.iter().map(|(number, _)| *number).collect::<Vec<_>>();
        let (document, first) = made(&page(&[10, 20]), &colors, &Vec::new());
        let drawn = |document: &Document| document.paragraphs.iter().filter_map(|line| Some(line.figure?.number)).collect::<Vec<_>>();
        assert_eq!(drawn(&document), numbers(&first));
        let (document, second) = made(&page(&[20, 30, 10]), &colors, &first);
        let [twenty, thirty, ten] = numbers(&second)[..] else { panic!() };
        assert_eq!([ten, twenty], numbers(&first)[..]);
        assert!(!numbers(&first).contains(&thirty));
        assert_eq!(drawn(&document), [twenty, thirty, ten]);
        // Two that are alike are two.
        let twice = made(&page(&[10, 10]), &colors, &first).1;
        assert!(twice[0].0 == ten && twice[1].0 > thirty);
        // In other colors it is another.
        let light = Colors { background: [250; 3], ..colors };
        assert!(made(&page(&[10]), &light, &first).1[0].0 > thirty);
    }
}
