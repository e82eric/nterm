//! How long drawing takes on the thread that calls it: the work of the CPU and
//! handing it to the GPU, but not what the GPU then does. A software adapter
//! (Microsoft Basic Render Driver) does that on the CPU too. Run it in a release
//! build, alone:
//!
//! ```text
//! cargo test --release --bin nterm grid::tests::timing -- --ignored --nocapture
//! ```
use super::*;
use std::fmt::Write as _;
use std::time::{Duration, Instant};

/// A screen full of words, in a color of their own every few. Another `seed`
/// has other words in every row.
pub(super) fn screen(seed: u32, [columns, rows]: [u32; 2]) -> String {
    let mut out = String::from("\x1b[H");
    let mut state = seed.wrapping_mul(2_654_435_761) | 1;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        state
    };
    for y in 1..=rows {
        write!(out, "\x1b[{y};1H").unwrap();
        let mut x = 0;
        while x < columns {
            let length = (2 + next() % 9).min(columns - x);
            if next() % 3 == 0 {
                write!(out, "\x1b[0;{};38;5;{}m", next() % 5, next() % 256).unwrap();
            }
            out.extend((1..length).map(|_| char::from(b'a' + (next() % 26) as u8)));
            out.push(' ');
            x += length;
        }
    }
    out + "\x1b[0m\x1b[H"
}

pub(super) fn report(what: &str, mut times: Vec<Duration>) {
    times.sort();
    let at = |part: usize| times[(times.len() - 1) * part / 100].as_secs_f64() * 1000.0;
    println!("{what}: median {:.2} ms, 95th {:.2} ms, worst {:.2} ms, of {}", at(50), at(95), at(100), times.len());
}

/// Wait for the GPU, so that what is timed next does not wait behind it.
pub(super) fn settle(fixture: &Fixture) {
    fixture.gpu.device.poll(egui_wgpu::wgpu::PollType::wait_indefinitely()).unwrap();
}

pub(super) fn timed(run: impl FnOnce()) -> Duration {
    let start = Instant::now();
    run();
    start.elapsed()
}

#[test]
#[ignore = "measures"]
fn a_first_draw_with_fonts_to_find() {
    on_app_thread(|fixture| {
        let app = App::new("");
        let size = app.size(1.0, 240, 60);
        let mut terminal = app.terminal(1.0, [240, 60]);
        let mut text = String::new();
        for y in 0..60u32 {
            text.extend((0..100).map(|x| char::from_u32(0x4e00 + y * 100 + x).unwrap()));
            text.extend((0..15).map(|x| char::from_u32(0x1f300 + (y * 15 + x) % 0x300).unwrap()));
            text += if y < 59 { "\r\n" } else { "" };
        }
        let _ = terminal.feed(text.as_bytes());
        let page = terminal.read().unwrap().screen().page;
        let mut drawers = Vec::new();
        for what in ["first draw", "again"] {
            // One that has none of its rows, with the font as the one before left it.
            let mut drawer = app.drawer_of(&fixture.context, 1.0, false).unwrap();
            settle(fixture);
            let time = timed(|| drop(drawer.show(page.clone(), size).unwrap()));
            println!("240x60 with 6000 Chinese characters and 900 emoji, {what}: {:.2} ms", time.as_secs_f64() * 1000.0);
            drawers.push(drawer);
        }
    });
}
