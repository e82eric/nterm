//! A web pane's files, and the way a program in a pane's shell has the
//! daemon show them.
//!
//! A web pane is a pane with no shell: it shows a page, which is a bundle
//! of files with an `index.html`. A program gives the bundle to the daemon
//! that runs its shell, which keeps it and adds the pane to the workspace
//! the program's pane is in. The window that shows the workspace is sent
//! the bundle and shows the page from it, reaching nothing else: the files
//! are content, and nothing of them is run outside the page.

use crate::{
    pipe,
    protocol::{Control, Frame, PaneId, WebAsk},
};
use std::{collections::BTreeMap, io::BufReader, path::Path};

/// No bundle is larger than this, all its files together.
pub const LARGEST: u64 = 32 << 20;
/// Nor has more files, or a longer name for one.
const MOST_FILES: usize = 4096;
const LONGEST_NAME: usize = 1024;

/// What a bundle starts with as it travels.
const MARK: &[u8; 4] = b"NWB1";

/// The files of a page, by their path from its folder, with `/` between
/// folders. One of them is `index.html`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Bundle {
    files: BTreeMap<String, Vec<u8>>,
}

impl Bundle {
    /// A bundle of `files`, or what is wrong with them.
    pub fn of(files: impl IntoIterator<Item = (String, Vec<u8>)>) -> Result<Self, String> {
        let files: BTreeMap<String, Vec<u8>> = files.into_iter().collect();
        if !files.contains_key("index.html") {
            return Err("a page needs an index.html".into());
        }
        if files.len() > MOST_FILES {
            return Err(format!("a page has no more than {MOST_FILES} files, not {}", files.len()));
        }
        if let Some(name) = files.keys().find(|name| name.is_empty() || name.len() > LONGEST_NAME || name.contains('\0')) {
            return Err(format!("{name:?} is no name for a file of a page"));
        }
        let size: u64 = files.values().map(|bytes| bytes.len() as u64).sum();
        if size > LARGEST {
            return Err(format!("a page is no more than {} MiB, not {}", LARGEST >> 20, size.div_ceil(1 << 20)));
        }
        Ok(Self { files })
    }

    /// Every file under the folder `path`, which has an `index.html`; or
    /// the one file `path`, which is then the page.
    pub fn read(path: &Path) -> Result<Self, String> {
        let said = |at: &Path, error: std::io::Error| format!("{}: {error}", at.display());
        if path.is_file() {
            let bytes = std::fs::read(path).map_err(|error| said(path, error))?;
            return Self::of([("index.html".to_owned(), bytes)]);
        }
        let mut files = Vec::new();
        let mut size = 0u64;
        let mut folders = vec![(path.to_owned(), String::new())];
        while let Some((at, prefix)) = folders.pop() {
            for entry in std::fs::read_dir(&at).map_err(|error| said(&at, error))? {
                let entry = entry.map_err(|error| said(&at, error))?;
                // A name that is not text is not one a page could ask for.
                let Ok(name) = entry.file_name().into_string() else { continue };
                let kind = entry.file_type().map_err(|error| said(&entry.path(), error))?;
                let name = format!("{prefix}{name}");
                if kind.is_dir() {
                    folders.push((entry.path(), format!("{name}/")));
                } else if kind.is_file() {
                    let bytes = std::fs::read(entry.path()).map_err(|error| said(&entry.path(), error))?;
                    size += bytes.len() as u64;
                    if size > LARGEST || files.len() >= MOST_FILES {
                        return Err(format!(
                            "{} holds more than a page may: {} MiB, {MOST_FILES} files",
                            path.display(),
                            LARGEST >> 20
                        ));
                    }
                    files.push((name, bytes));
                }
            }
        }
        Self::of(files).map_err(|error| format!("{}: {error}", path.display()))
    }

    /// The one file read from `from`, which is then the page: no file of
    /// the page is one of this machine's. No more is read than a page
    /// may be, and nothing read is no page.
    pub fn page(from: impl std::io::Read) -> Result<Self, String> {
        use std::io::Read;
        let mut bytes = Vec::new();
        from.take(LARGEST + 1).read_to_end(&mut bytes).map_err(|error| format!("the page could not be read: {error}"))?;
        if bytes.is_empty() {
            return Err("nothing was given to read a page from".into());
        }
        Self::of([("index.html".to_owned(), bytes)])
    }

    /// How many files it has, and how many bytes they are together.
    pub fn files(&self) -> usize {
        self.files.len()
    }
    pub fn size(&self) -> u64 {
        self.files.values().map(|bytes| bytes.len() as u64).sum()
    }

    /// The bundle as it travels: the mark, how many files, and for each
    /// its name's length, its name, its length and its bytes.
    pub fn encode(&self) -> Vec<u8> {
        let names: usize = self.files.keys().map(String::len).sum();
        let mut out = Vec::with_capacity(8 + self.files.len() * 6 + names + self.size() as usize);
        out.extend_from_slice(MARK);
        out.extend_from_slice(&(self.files.len() as u32).to_le_bytes());
        for (name, bytes) in &self.files {
            out.extend_from_slice(&(name.len() as u16).to_le_bytes());
            out.extend_from_slice(name.as_bytes());
            out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
            out.extend_from_slice(bytes);
        }
        out
    }

    /// The bundle `bytes` are, or why they are none.
    pub fn decode(bytes: &[u8]) -> Result<Self, String> {
        const SHORT: &str = "the page's files are cut short";
        fn take<'a>(rest: &mut &'a [u8], count: usize) -> Result<&'a [u8], String> {
            let (taken, after) = rest.split_at_checked(count).ok_or(SHORT)?;
            *rest = after;
            Ok(taken)
        }
        let mut rest = bytes;
        if take(&mut rest, 4)? != MARK {
            return Err("these are not the files of a page".into());
        }
        let count = u32::from_le_bytes(take(&mut rest, 4)?.try_into().expect("four bytes")) as usize;
        if count > MOST_FILES {
            return Err(format!("a page has no more than {MOST_FILES} files, not {count}"));
        }
        let mut files = Vec::with_capacity(count);
        for _ in 0..count {
            let length = u16::from_le_bytes(take(&mut rest, 2)?.try_into().expect("two bytes")) as usize;
            let name = std::str::from_utf8(take(&mut rest, length)?).map_err(|_| "a file of the page has a name that is not text")?;
            let length = u32::from_le_bytes(take(&mut rest, 4)?.try_into().expect("four bytes")) as usize;
            files.push((name.to_owned(), take(&mut rest, length)?.to_vec()));
        }
        if !rest.is_empty() {
            return Err("there is more after the page's files".into());
        }
        if files.len() != files.iter().map(|(name, _)| name).collect::<std::collections::BTreeSet<_>>().len() {
            return Err("two files of the page have one name".into());
        }
        Self::of(files)
    }

    /// The file a URL's path names, and what kind of file it is. A path
    /// that ends at a folder names the `index.html` there.
    pub fn file(&self, path: &str) -> Option<(&[u8], &'static str)> {
        let path = path.split(['?', '#']).next().unwrap_or("");
        let path = unescaped(path.trim_start_matches('/'));
        let path = if path.is_empty() || path.ends_with('/') { format!("{path}index.html") } else { path };
        let bytes = self.files.get(&path)?;
        let kind = match path.rsplit('.').next().unwrap_or("").to_ascii_lowercase().as_str() {
            "html" | "htm" => "text/html; charset=utf-8",
            "css" => "text/css; charset=utf-8",
            "js" | "mjs" => "text/javascript; charset=utf-8",
            "json" | "map" => "application/json",
            "svg" => "image/svg+xml",
            "png" => "image/png",
            "jpg" | "jpeg" => "image/jpeg",
            "gif" => "image/gif",
            "webp" => "image/webp",
            "avif" => "image/avif",
            "ico" => "image/x-icon",
            "woff" => "font/woff",
            "woff2" => "font/woff2",
            "ttf" => "font/ttf",
            "otf" => "font/otf",
            "wasm" => "application/wasm",
            "mp4" => "video/mp4",
            "webm" => "video/webm",
            "mp3" => "audio/mpeg",
            "txt" | "md" | "csv" => "text/plain; charset=utf-8",
            _ => "application/octet-stream",
        };
        Some((bytes, kind))
    }

    /// What the page calls itself: the `<title>` of its `index.html`, if
    /// it has one that says something.
    pub fn title(&self) -> Option<String> {
        let index = String::from_utf8_lossy(self.files.get("index.html")?);
        // Only its head: a title is not looked for through a whole page.
        let head: String = index.chars().take(1 << 16).collect();
        let lower = head.to_ascii_lowercase();
        let open = lower.find("<title")?;
        let from = open + lower[open..].find('>')? + 1;
        let to = from + lower[from..].find("</title")?;
        let title = head.get(from..to)?.split_whitespace().collect::<Vec<_>>().join(" ");
        (!title.is_empty()).then(|| title.chars().take(120).collect())
    }
}

/// `path` with what a URL escaped put back.
fn unescaped(path: &str) -> String {
    let mut bytes = Vec::with_capacity(path.len());
    let mut rest = path.as_bytes();
    while let [first, after @ ..] = rest {
        let escaped = (*first == b'%')
            .then(|| after.get(..2))
            .flatten()
            .and_then(|hex| u8::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok());
        match escaped {
            Some(byte) => {
                bytes.push(byte);
                rest = &after[2..];
            }
            None => {
                bytes.push(*first);
                rest = after;
            }
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Ask the daemon serving `session` what `ask` says, for a program in the
/// shell of pane `pane`, with the files `bundle` when the ask comes with
/// files: see `Control::Web`. The web pane it was done to, or why it was
/// not done.
pub fn ask(session: &str, pane: PaneId, ask: WebAsk, bundle: Option<&Bundle>) -> Result<PaneId, String> {
    let lost = |error: std::io::Error| format!("unable to reach the session daemon: {error}");
    let connection = pipe::connect(session).map_err(lost)?;
    let mut writer = connection.writer().map_err(lost)?;
    Frame::Control(Control::Web { pane, ask }).write(&mut writer).map_err(lost)?;
    if let Some(bundle) = bundle {
        use std::io::Write;
        writer.write_all(&Frame::encode_web(0, &bundle.encode())).and_then(|()| writer.flush()).map_err(lost)?;
    }
    let mut reader = BufReader::new(connection.reader().map_err(lost)?);
    let answer = loop {
        match Frame::read(&mut reader) {
            Ok(Frame::Control(Control::WebShown { pane })) => break Ok(pane),
            Ok(Frame::Control(Control::Error { message, .. })) => break Err(message),
            Ok(_) => {}
            Err(error) => break Err(format!("the session daemon did not answer: {error}")),
        }
    };
    connection.close();
    answer
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bundle() -> Bundle {
        let files = [
            ("index.html", "<!doctype html>\n<TITLE>\n  A   design </Title><p>hi"),
            ("lib/said.js", "export default 1"),
            ("a b.css", "p{}"),
        ];
        Bundle::of(files.map(|(name, text)| (name.to_owned(), text.as_bytes().to_vec()))).unwrap()
    }

    /// What is read is the page, whole, and no more of it than a page may be.
    #[test]
    fn a_page_is_read_from_what_is_given_and_not_past_the_largest() {
        let page = Bundle::page(&b"<p>hi"[..]).unwrap();
        assert_eq!(page.file("/index.html").map(|(bytes, _)| bytes), Some(&b"<p>hi"[..]));
        assert_eq!(page.files(), 1);
        assert!(Bundle::page(std::io::repeat(b' ')).is_err());
        assert!(Bundle::page(std::io::empty()).is_err());
    }

    #[test]
    fn a_url_path_names_a_file_of_the_bundle() {
        let bundle = bundle();
        let kind = |path| bundle.file(path).map(|(_, kind)| kind);
        assert_eq!(kind(""), Some("text/html; charset=utf-8"));
        assert_eq!(kind("/"), Some("text/html; charset=utf-8"));
        assert_eq!(kind("/index.html?x=1#top"), Some("text/html; charset=utf-8"));
        assert_eq!(kind("/lib/said.js"), Some("text/javascript; charset=utf-8"));
        assert_eq!(kind("/lib%2Fsaid.js"), Some("text/javascript; charset=utf-8"));
        assert_eq!(kind("/a%20b.css"), Some("text/css; charset=utf-8"));
        // Nothing above the bundle is in it, however it is asked for.
        assert_eq!(kind("/../Cargo.toml"), None);
        assert_eq!(kind("/lib/"), None);
        assert_eq!(kind("/missing.js"), None);
    }

    #[test]
    fn a_bundle_travels_whole_and_what_is_not_one_is_refused() {
        let bundle = bundle();
        let sent = bundle.encode();
        assert_eq!(Bundle::decode(&sent), Ok(bundle.clone()));
        assert_eq!((bundle.files(), bundle.size()), (3, 50 + 16 + 3));
        assert_eq!(bundle.title().as_deref(), Some("A design"));
        // Cut short anywhere, or with more after it, it is none.
        for cut in 0..sent.len() {
            assert!(Bundle::decode(&sent[..cut]).is_err(), "{cut}");
        }
        assert!(Bundle::decode(&[sent.as_slice(), b"x"].concat()).is_err());
        assert!(Bundle::decode(b"<html>").is_err());
        // A page has an index, and a name for every file.
        let file = |name: &str| (name.to_owned(), Vec::new());
        assert!(Bundle::of([file("main.html")]).unwrap_err().contains("index.html"));
        assert!(Bundle::of([file("index.html"), file("")]).is_err());
        let twice = Bundle { files: Default::default() }.encode();
        assert!(Bundle::decode(&twice).is_err());
        // One file of a name: the second is not let stand for the first.
        let mut doubled = MARK.to_vec();
        doubled.extend_from_slice(&2u32.to_le_bytes());
        for _ in 0..2 {
            doubled.extend_from_slice(&10u16.to_le_bytes());
            doubled.extend_from_slice(b"index.html");
            doubled.extend_from_slice(&0u32.to_le_bytes());
        }
        assert!(Bundle::decode(&doubled).unwrap_err().contains("one name"));
        // A page with no title says none.
        assert_eq!(Bundle::of([file("index.html")]).unwrap().title(), None);
    }
}
