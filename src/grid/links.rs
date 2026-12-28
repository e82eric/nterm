//! What in a page's text is a link that nobody says is one: an address, or the
//! path of a file.
use super::lines::{Page, Text};
use onig::{MatchParam, Regex, Region, SearchOptions};
use std::sync::LazyLock;

const PATH: &str = r"[\w\-.~:\/?#@!$&*+;=%]";

/// As in Ghostty's src/config/url.zig, which says what for, and what is found by
/// it and what is not.
static LINK: LazyLock<Regex> = LazyLock::new(|| {
    let scheme = concat!(
        r"(?:https?://|mailto:|ftp://|file:|ssh:|git://|ssh://|tel:|magnet:|ipfs://|ipns://|gemini://|gopher://|news:)",
        r"(?:(?:\[[:0-9a-fA-F]+\](?::[0-9]+)?)|[\w\-.~:/?#@!$&*+,;=%]+(?:[\(\[]\w*[\)\]])?)+(?<![,.])",
    );
    let rooted = r"(?:\.\.\/|\.\/|(?<!\w)~\/|(?:[\w][\w\-.]*\/)*(?<!\w)\$[A-Za-z_]\w*\/|\.[\w][\w\-.]*\/|(?<![\w~\/])\/(?!\/))";
    // A path can have spaces in it, but not before what is another path.
    let space = r"(?<![:;!?]) (?!\w+:\/\/)(?!\.{0,2}\/)(?!~\/)";
    let end = r"(?:(?<![:.;!?])|(?<=\/\.)(?!\.)|(?<=\/\.\.)(?!\.))";
    let pattern = format!(
        r"{scheme}|{rooted}(?:(?={PATH}*\.){PATH}+(?:{space}{PATH}*[\/.])*{end}|(?!{PATH}*\.){PATH}+(?:{space}{PATH}+)*{end})|(?={PATH}*\.{PATH})(?<!\$\d*)(?<!\w)[\w][\w\-.]*\/{PATH}+{end}"
    );
    Regex::new(&pattern).expect("the pattern of a link")
});

/// How often the pattern may be tried another way at one place. An address with
/// many dots after it has twice as many ways with each of them.
const RETRIES: u32 = 100_000;

/// Where the first link of a text is, by its bytes. None as well if it takes too
/// many tries to tell.
fn find(text: &str) -> Option<(usize, usize)> {
    let mut limits = MatchParam::default();
    limits.set_retry_limit_in_match(RETRIES);
    let mut found = Region::new();
    // `Regex::find` would panic at the limit.
    LINK.search_with_param(text, 0, text.len(), SearchOptions::SEARCH_OPTION_NONE, Some(&mut found), limits).ok()??;
    found.pos(0)
}

/// The first and the last cell of the link that a cell is in.
pub(crate) fn link_at(page: &Page, at: [u16; 2]) -> Option<[[u16; 2]; 2]> {
    let mut text = String::new();
    // Where each cell's text ends, which is where the next one's begins. The end
    // of a row that the next does not go on with is one, after its last column.
    let mut ends: Vec<(usize, [u16; 2])> = Vec::new();
    for (y, line) in (0..page.rows).zip(&page.lines) {
        let mut x = 0;
        for span in &line.spans {
            // Nothing in a cell is a zero.
            let mut put = |of: &str, cells: u16| {
                for i in 0..cells {
                    if x >= line.hang {
                        text.push_str(if i == 0 { of } else { "\0" });
                        ends.push((text.len(), [x, y]));
                    }
                    x += 1;
                }
            };
            let mut buffer = [0; 4];
            match &span.text {
                Text::Narrow(text) => text.chars().for_each(|c| put(c.encode_utf8(&mut buffer), 1)),
                Text::Wide(text) => text.chars().for_each(|c| put(c.encode_utf8(&mut buffer), 2)),
                Text::Cluster { text, cells } => put(text, (*cells).into()),
                Text::Blank(cells) => (0..*cells).for_each(|_| put("\0", 1)),
                Text::Filler => put("\0", 1),
            }
        }
        for x in x..page.columns {
            text.push('\0');
            ends.push((text.len(), [x, y]));
        }
        if !line.wraps {
            text.push('\n');
            ends.push((text.len(), [page.columns, y]));
        }
    }
    let of = |byte: usize| ends.partition_point(|(end, _)| *end <= byte);
    let mut from = 0;
    // Each is looked for in what is left after the one before.
    while let Some((first, last)) = find(&text[from..]).map(|(first, end)| (of(from + first), of(from + end - 1))) {
        if ends[first..=last].iter().any(|(_, cell)| *cell == at) {
            return Some([ends[first].1, ends[last].1]);
        }
        from = ends[last].0;
    }
    None
}
