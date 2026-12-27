//! Characters, and how the font puts them together.
use super::{Screen, Stage};
use crate::grid::lines::Page;

/// Select these cells of the first row.
pub(super) fn select(first: u16, last: u16) -> impl Fn(&mut Page) {
    move |page| page.lines[0].selected = Some([first, last])
}

/// Everything of a font that joins characters, one to a line.
const LIGATURES: &str = "-> => <= >= != ==\r\n=== !== <=> |> <| ::\r\n/* */ // www ++ --\r\n==> <-- ~~> ... ..<";

pub(super) fn screens() -> Vec<Screen> {
    vec![
        Stage::of("The quick brown fox jumps over the lazy\r\ndog 0123456789 !\"#$%&'()*+,-./:;<=>?@\r\n[\\]^_`{|}~").named("ascii"),
        Stage::of("ÀÉÎÕÜ àéîõü ñç øåæ ßþð œŒ\r\nĀăĄ ćĈċ ĐđĒ ğĠģ ĥħ ıİ ĸ ŁłŃ ŐŒ Šš Žž\r\nẤầẨẫậ ẮằẲẵặ ỚờỞỡợ").named("accents"),
        Stage::of("e\u{301} a\u{308} n\u{303} o\u{302}\u{301} u\u{31b}\u{323}\r\nq\u{307} x\u{338} =\u{338} a\u{35c}b Z\u{351}\u{36b}\u{343}\u{32a}\u{342}").named("combining marks"),
        Stage::of("\u{301}a \u{20dd}b\r\n1\u{20e3} A\u{20dd} \u{25cc}\u{301}").named("marks with nothing under them"),
        Stage::of("αβγδ ΑΒΓΔ ἀρχῇ\r\nжшщ ЖШЩ ёЁ\r\nԱԲԳ աբգ ႠႡႢ აბგ").named("greek and cyrillic"),
        Stage::of("中文字符 日本語テスト\r\n한국어 가나다 ｆｕｌｌ １２３\r\n、。「」！？").named("wide characters"),
        // It goes to the next row, and leaves a cell behind.
        Stage::of("1234567中文").cells(8, 3).named("wide character that does not fit"),
        Stage::of("ｱｲｳｴｵ ｶﾞｷﾞ ﾊﾟ\r\nか\u{3099}は\u{309a}").named("kana with marks"),
        // Each character is in its cell, from the left.
        Stage::of("שלום עולם\r\nمرحبا بالعالم\r\nabc שלום def 123").named("right to left"),
        Stage::of("नमस्ते क्षत्रिय\r\nสวัสดี ก่อน\r\nவணக்கம் বাংলা").named("scripts that join"),
        Stage::of(LIGATURES).named("ligatures"),
        Stage::of("a => b -> c")
            .named("cursor in a ligature")
            .then("on its first cell", |stage| stage.print("\x1b[1;3H"))
            .then_again("on its second", |stage| stage.print("\x1b[1;4H"))
            .then("on the next one", |stage| stage.print("\x1b[1;8H"))
            .then_again("away again", |stage| stage.print("\x1b[1;30H")),
        Stage::of("=\x1b[31m>\x1b[0m =\x1b[1m>\x1b[0m =\x1b[3m>\x1b[0m\r\n-\x1b[4m>\x1b[0m -\x1b[7m>\x1b[0m -\x1b[2m>\x1b[0m").named("ligatures of two styles"),
        // What is behind them does not take them apart.
        Stage::of("=\x1b[44m>\x1b[0m \x1b[41m=\x1b[42m=\x1b[43m=\x1b[0m").named("ligatures on two backgrounds"),
        Stage::of("=> => ===")
            .by_hand(select(1, 6))
            .named("ligatures with a selection")
            .then("around them", |stage| stage.by_hand(select(0, 8)))
            .then("of one cell", |stage| stage.by_hand(select(7, 7)))
            .then("of none", |stage| Stage { by_hand: None, ..stage }),
        // The renderer takes these apart.
        Stage::of("fi fl ffi st office first float\r\nfa sa").named("no ligatures of letters"),
        Stage::of(LIGATURES).settings("font-feature = -calt").named("a font without its ligatures"),
        Stage::of("a => b\x1b[1;4H").named("a cursor that takes ligatures apart").then("a setting against it", |stage| stage.settings("font-shaping-break = no-cursor")),
        Stage::of("😀🎉🚀 ❤️ ☀️ ✨").named("emoji"),
        Stage::of("👋🏻👋🏼👋🏽👋🏾👋🏿 👩🏽‍💻\r\n\u{1f3fb}\u{1f3ff}").named("emoji with skin tones"),
        Stage::of("👨‍👩‍👧‍👦 👩‍🚀 🏳️‍🌈 🐻‍❄️\r\n👁️‍🗨️ ❤️‍🔥").named("emoji that are joined"),
        Stage::of("🇩🇪🇯🇵🇺🇸 🇽🇽 🇩 \u{1f3f4}\u{e0067}\u{e0062}\u{e0073}\u{e0063}\u{e0074}\u{e007f}").named("flags"),
        Stage::of("☁ ☁\u{fe0e} ☁\u{fe0f} ✈ ✈\u{fe0e} ✈\u{fe0f}\r\n⌚ ⌚\u{fe0e} ⌚\u{fe0f} 😀\u{fe0e}\r\n#\u{fe0f}\u{20e3} 5\u{fe0f}\u{20e3} ©\u{fe0f} ©").named("variation selectors"),
        // Without the mode a program knows nothing of clusters.
        Stage::of("\x1b[?2027l👨‍👩‍👧 👋🏽 e\u{301} ☁\u{fe0f}").named("clusters taken apart"),
        Stage::of("𓀀𓁐 𒀀𒁀 ᚠᚢᚦ ꙮ 𐍈").named("characters of other fonts"),
        Stage::of("a\u{378}b \u{e123} \u{f0000} \u{10fffd} \u{1fbfe}\r\n\u{fffd} \u{e0b8}\u{2ffff}").named("characters that no font has"),
        Stage::of("a\u{200b}b a\u{200d}b a\u{ad}b a\u{2060}b\r\na\u{a0}b\u{2002}c\u{3000}d\u{202f}e").named("spaces and joiners"),
        Stage::of("W").named("a letter").then("another", |stage| stage.print("\rM")).then_again("the first again", |stage| stage.print("\rW")),
        Stage::of("ab\tcd\tef\r\n  gh  \x1b[3Xij").named("gaps"),
        Stage::of("ひ".repeat(30)).cells(20, 4).named("rows of wide characters"),
    ]
}
