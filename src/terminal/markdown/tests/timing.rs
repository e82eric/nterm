//! What pages cost the thread that draws the window, and how long after a key
//! their frames are there. As the numbers of `crate::grid::tests::timing`,
//! these are without what the GPU then does.
//!
//! ```text
//! cargo test --release --bin nterm markdown::tests::timing -- --ignored --nocapture --test-threads 1
//! ```
use super::*;
use std::time::{Duration, Instant};

pub(super) fn say(what: &str, mut times: Vec<Duration>) {
    times.sort();
    let at = |part: usize| times[(times.len() - 1) * part / 100].as_secs_f64() * 1000.0;
    println!("{what}: median {:.3} ms, 95th {:.3}, worst {:.3}, of {}", at(50), at(95), at(100), times.len());
}

/// Lines of characters that come once each, after a page without them.
fn distinct(characters: impl IntoIterator<Item = u32>, of: usize) -> String {
    let characters: Vec<char> = characters.into_iter().filter_map(char::from_u32).collect();
    let lines = characters.chunks(of).map(|line| line.iter().collect::<String>());
    format!("{}{}\n\nthe last line", "text\n\n".repeat(25), lines.collect::<Vec<_>>().join("\n\n"))
}

/// Pages of characters no page had before, a page further with each key,
/// and the same ones again on the way back.
#[test]
#[ignore = "measures"]
fn characters_never_drawn_before() {
    on_app_thread(|fixture| {
        println!("adapter: {}, debug build: {}", fixture.gpu.adapter.get_info().name, cfg!(debug_assertions));
        // The first page, which opening draws, is Latin in all of them.
        let emoji: Vec<u32> = [0x1f300..0x1f650, 0x1f680..0x1f6d8, 0x1f900..0x1fa00].into_iter().flatten().collect();
        let kinds = [("Latin", DOCUMENT.repeat(40), 12), ("Chinese", distinct(0x4e00..0x4e00 + 14000, 38), 12), ("emoji", distinct(emoji, 8), 6)];
        for (scale, size) in [(1.0, [1000.0, 1000.0]), (1.5, [2560.0 / 1.5, 1440.0 / 1.5])] {
            for (name, text, steps) in &kinds {
                // Each time with fonts that have drawn nothing.
                let mut times: [Vec<Duration>; 4] = Default::default();
                let (mut page, mut late) = (String::new(), [0; 2]);
                for _ in 0..3 {
                    let app = app("");
                    let mut pane = Pane::new(fixture, &app, text, scale, size);
                    let first = pane.page.painter.page().unwrap();
                    page = format!("{}x{} at {scale}", first.columns, first.rows);
                    for (key, main, whole) in [((Key::PageDown, false, ""), 0, 1), ((Key::PageUp, false, ""), 2, 3)] {
                        for _ in 0..*steps {
                            let _ = fixture.gpu.device.poll(egui_wgpu::wgpu::PollType::wait_indefinitely());
                            let start = Instant::now();
                            pane.pass(&[key]);
                            times[main].push(start.elapsed());
                            while pane.page.painter.settle() {
                                late[main / 2] += 1;
                                pane.pass(&[]);
                            }
                            times[whole].push(start.elapsed());
                        }
                    }
                }
                println!("{name}, {page}: {late:?} frames came too late for their pass, on the way there and back");
                let what = ["never drawn before, the main thread", "from the key to its frame", "drawn before, the main thread", "from the key to its frame"];
                for (what, times) in what.into_iter().zip(times) {
                    say(&format!("{name}, {page}, {what}"), times);
                }
            }
        }
    });
}

/// How long the thread takes for the pages people mostly see, for which
/// `WAIT` is to be long enough, and what the main thread does to have one.
#[test]
#[ignore = "measures"]
fn pages_and_the_thread_that_draws_them() {
    use nfm_egui::PagePainter as _;
    on_app_thread(|fixture| {
        println!("adapter: {}, debug build: {}", fixture.gpu.adapter.get_info().name, cfg!(debug_assertions));
        let app = app("");
        for (scale, size) in [(1.0, [1000.0, 1000.0]), (1.5, [2560.0 / 1.5, 1440.0 / 1.5])] {
            let mut pane = Pane::new(fixture, &app, &DOCUMENT.repeat(40), scale, size);
            let first = pane.page.painter.page().unwrap();
            let page = format!("{}x{} at {scale}", first.columns, first.rows);
            for (name, key, count) in [("a line further", (Key::J, false, "j"), 200), ("a page further", (Key::PageDown, false, ""), 24)] {
                let mut times = Vec::new();
                pane.frame(&[(Key::G, false, "g"), (Key::G, false, "g")]);
                // From where a line further scrolls.
                (0..first.rows).for_each(|_| drop(pane.frame(&[(Key::J, false, "j")])));
                let mut pages = Vec::new();
                for _ in 0..count {
                    pane.frame(&[key]);
                    pages.push(pane.page.painter.page().unwrap());
                }
                for page in &pages {
                    let _ = fixture.gpu.device.poll(egui_wgpu::wgpu::PollType::wait_indefinitely());
                    let start = Instant::now();
                    pane.page.painter.paint(&pane.ctx, pane.rect, page.clone()).unwrap();
                    pane.page.painter.settle();
                    times.push(start.elapsed());
                }
                say(&format!("{page}, {name}, from asking to its frame"), times);
            }
            let mut times = Vec::new();
            for _ in 0..200 {
                let start = Instant::now();
                pane.pass(&[]);
                times.push(start.elapsed());
            }
            say(&format!("{page}, a pass with nothing changed"), times);
            let mut times: [Vec<Duration>; 3] = Default::default();
            for _ in 0..30 {
                let painter = Painter::new(app.clone(), &fixture.context);
                let start = Instant::now();
                painter.paint(&pane.ctx, pane.rect, first.clone()).unwrap();
                times[0].push(start.elapsed());
                painter.settle();
                times[1].push(start.elapsed());
                let start = Instant::now();
                drop(painter);
                times[2].push(start.elapsed());
            }
            while app.1.running() > 1 {
                std::thread::sleep(Duration::from_millis(1));
            }
            for (what, times) in ["opened, the main thread, without its wait", "opened, from asking to its first frame", "closed, the main thread"].into_iter().zip(times) {
                say(&format!("{page}, {what}"), times);
            }
        }
    });
}
