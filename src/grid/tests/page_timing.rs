//! What pages cost the thread that draws the window, and how long after they
//! are asked for their frames are there. As the numbers of `timing`, these are
//! without what the GPU then does.
//!
//! ```text
//! cargo test --release --bin nterm grid::tests::page_timing -- --ignored --nocapture --test-threads 1
//! ```
use super::pages::app;
use super::*;
use crate::grid::Painter;
use nfm_egui::{GridPage, PagePainter as _};
use nfm_page_renderer::{cells, inspect::Pane};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// A large pane, and one of a whole screen.
const PANES: [(f32, [f32; 2]); 2] = [(1.0, [1000.0, 1000.0]), (1.5, [2560.0 / 1.5, 1440.0 / 1.5])];

fn say(what: &str, mut times: Vec<Duration>) {
    times.sort();
    let at = |part: usize| times[(times.len() - 1) * part / 100].as_secs_f64() * 1000.0;
    println!("{what}: median {:.3} ms, 95th {:.3}, worst {:.3}, of {}", at(50), at(95), at(100), times.len());
}

fn wait_for_the_gpu(fixture: &Fixture) {
    fixture.gpu.device.poll(egui_wgpu::wgpu::PollType::wait_indefinitely()).unwrap();
}

/// How long the thread takes for the pages people mostly see, for which
/// `WAIT` is to be long enough, and what the main thread does to have one.
#[test]
#[ignore = "measures"]
fn pages_and_the_thread_that_draws_them() {
    on_app_thread(|fixture| {
        println!("adapter: {}, debug build: {}", fixture.gpu.adapter.get_info().name, cfg!(debug_assertions));
        let app = app("");
        for (scale, size) in PANES {
            let mut pane = Pane::new(app.clone(), &fixture.context, scale, size);
            let first = pane.page(scale);
            let page = format!("{}x{} at {scale}", first.columns, first.rows);
            for (name, by, count) in [("a line further", 1, 200), ("a page further", first.rows as i32, 24)] {
                let pages: Vec<_> = (0..count).map(|turn| {
                    pane.top = turn * by;
                    pane.page(scale)
                }).collect();
                let mut times: [Vec<Duration>; 3] = Default::default();
                for page in &pages {
                    wait_for_the_gpu(fixture);
                    let start = Instant::now();
                    std::hint::black_box(cells::rows(page));
                    times[0].push(start.elapsed());
                    let start = Instant::now();
                    assert!(pane.painter.paint(&pane.ctx, pane.rect, page.clone()).is_some());
                    pane.painter.settle();
                    times[1].push(start.elapsed());
                    assert!(pane.painter.paint(&pane.ctx, pane.rect, page.clone()).is_some());
                    // npicker makes the page again every pass.
                    let again = Arc::new(GridPage::clone(page));
                    let start = Instant::now();
                    assert!(pane.painter.paint(&pane.ctx, pane.rect, again).is_some());
                    times[2].push(start.elapsed());
                }
                for (what, times) in ["made into rows", "from asking to its frame", "asked for again, unchanged"].into_iter().zip(times) {
                    say(&format!("{page}, {name}, {what}"), times);
                }
            }
            let mut times: [Vec<Duration>; 3] = Default::default();
            for _ in 0..30 {
                let painter = Painter::new(app.clone(), &fixture.context);
                let start = Instant::now();
                assert!(painter.paint(&pane.ctx, pane.rect, first.clone()).is_some());
                times[0].push(start.elapsed());
                painter.settle();
                times[1].push(start.elapsed());
                let start = Instant::now();
                drop(painter);
                times[2].push(start.elapsed());
            }
            while app.threads.running() > 1 {
                std::thread::sleep(Duration::from_millis(1));
            }
            for (what, times) in ["opened, the main thread, without its wait", "opened, from asking to its first frame", "closed, the main thread"].into_iter().zip(times) {
                say(&format!("{page}, {what}"), times);
            }
        }
    });
}

/// Pages of characters no page had before, and the same ones again.
#[test]
#[ignore = "measures"]
fn characters_never_drawn_before() {
    on_app_thread(|fixture| {
        println!("adapter: {}, debug build: {}", fixture.gpu.adapter.get_info().name, cfg!(debug_assertions));
        let emoji: Vec<u32> = [0x1f300..0x1f650, 0x1f680..0x1f6d8, 0x1f900..0x1fa00].into_iter().flatten().collect();
        // So many of them to a row.
        let kinds = [("Chinese", (0x4e00..0x4e00 + 14000).collect::<Vec<u32>>(), 38, 8), ("emoji", emoji, 8, 4)];
        for (scale, size) in PANES {
            for (name, characters, of, count) in &kinds {
                let mut times: [Vec<Duration>; 4] = Default::default();
                let mut late = [0; 2];
                // Each time with fonts that have drawn nothing.
                for _ in 0..3 {
                    let app = app("");
                    let pane = Pane::new(app.clone(), &fixture.context, scale, size);
                    let plain = pane.page(scale);
                    let mut left = characters.iter().filter_map(|character| char::from_u32(*character));
                    let pages: Vec<_> = (0..*count).map(|_| {
                        let mut page = GridPage::clone(&plain);
                        for row in page.cells.chunks_mut(page.columns) {
                            row.iter_mut().for_each(|cell| cell.text = " ".into());
                            for (two, character) in row.chunks_exact_mut(2).zip(left.by_ref().take(*of)) {
                                (two[0].text, two[1].text) = (character.into(), String::new());
                            }
                        }
                        Arc::new(page)
                    }).collect();
                    for (turn, late) in late.iter_mut().enumerate() {
                        for page in &pages {
                            wait_for_the_gpu(fixture);
                            let pass = || {
                                let mut output = pane.ctx.run_ui(Default::default(), |ui| drop(pane.painter.paint(ui.ctx(), pane.rect, page.clone())));
                                output.textures_delta.clear();
                            };
                            let start = Instant::now();
                            pass();
                            times[turn * 2].push(start.elapsed());
                            while pane.painter.settle() {
                                *late += 1;
                                pass();
                            }
                            times[turn * 2 + 1].push(start.elapsed());
                        }
                    }
                }
                println!("{name} at {scale}: {late:?} frames came too late for their pass, the first time and again");
                let what = ["never drawn before, the main thread", "to its frame", "drawn before, the main thread", "to its frame"];
                for (what, times) in what.into_iter().zip(times) {
                    say(&format!("{name} at {scale}, {what}"), times);
                }
            }
        }
    });
}
