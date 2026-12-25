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
                    assert!(pane.page.painter.paint(&pane.ctx, pane.rect, page.clone()).is_some());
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
                assert!(painter.paint(&pane.ctx, pane.rect, first.clone()).is_some());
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

/// How much a diagram has to it: boxes with names, and arrows between them.
fn boxes(seed: u32, [width, height]: [u32; 2]) -> String {
    use std::fmt::Write as _;
    let mut out = format!("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{width}\" height=\"{height}\"><rect width=\"{width}\" height=\"{height}\" fill=\"#22{:02x}33\"/>", 40 + seed * 20);
    for y in 0..height / 100 {
        for x in 0..width / 150 {
            let [left, top] = [x * 150 + 15, y * 100 + 20];
            write!(out, "<rect x=\"{left}\" y=\"{top}\" width=\"110\" height=\"55\" rx=\"8\" fill=\"#335577\" stroke=\"#aabbcc\"/>").unwrap();
            write!(out, "<text x=\"{}\" y=\"{}\" fill=\"white\" font-size=\"14\">box {seed} {x} {y}</text>", left + 12, top + 32).unwrap();
            write!(out, "<path d=\"M{} {}h40\" stroke=\"#ddbb66\" fill=\"none\"/>", left + 110, top + 27).unwrap();
        }
    }
    out + "</svg>"
}

/// A key and the frame that came of it.
struct Step {
    main: Duration,
    whole: Duration,
    late: bool,
}

fn tell(what: &str, steps: &[Step]) {
    if steps.is_empty() {
        return println!("{what}: none");
    }
    let late = steps.iter().filter(|step| step.late).count();
    say(&format!("{what}: {late} of {} too late for their pass; to the frame", steps.len()), steps.iter().map(|step| step.whole).collect());
    say(&format!("{what}: the main thread"), steps.iter().map(|step| step.main).collect());
}

/// The diagrams that the page last asked for has.
fn picture_ids(pane: &Pane) -> Vec<u64> {
    let page = pane.page.painter.page().unwrap();
    let id = |mark: &nfm_egui::Mark| match &mark.paint {
        nfm_egui::Paint::Picture(picture) => Some(picture.id()),
        nfm_egui::Paint::Color(_) => None,
    };
    page.marks.iter().filter_map(id).collect()
}

fn step(fixture: &Fixture, pane: &mut Pane, keys: &[(Key, bool, &str)]) -> Step {
    let _ = fixture.gpu.device.poll(egui_wgpu::wgpu::PollType::wait_indefinitely());
    let start = Instant::now();
    pane.pass(keys);
    let main = start.elapsed();
    let mut late = false;
    while pane.page.painter.settle() {
        late = true;
        pane.pass(&[]);
    }
    Step { main, whole: start.elapsed(), late }
}

/// Scrolling past diagrams, a line and a page at a time.
#[test]
#[ignore = "measures"]
fn scrolling_past_diagrams() {
    const NAMES: [&str; 4] = ["no diagram", "in view already", "for the first time", "back in view"];
    on_app_thread(|fixture| {
        println!("adapter: {}, debug build: {}", fixture.gpu.adapter.get_info().name, cfg!(debug_assertions));
        let app = app("");
        for (scale, size) in [(1.0, [1000.0, 1000.0]), (1.5, [2560.0 / 1.5, 1440.0 / 1.5])] {
            for diagram in [[600, 300], [900, 700]] {
                let mut text = String::new();
                for i in 0..4 {
                    text += &"Some **bold**, *leaning* and `code` text, which goes on for a while on its line.\n\n".repeat(35);
                    text += &format!("![diagram {i}]({i}.svg)\n\n");
                }
                text += &"more\n\n".repeat(60);
                text += "the end\n";
                let mut files = vec![("index.md".to_owned(), text.into_bytes())];
                files.extend((0..4).map(|i| (format!("{i}.svg"), boxes(i, diagram).into_bytes())));
                let open = || {
                    let page = Markdown::new(Bundle::of(files.clone()).unwrap(), Rc::new(Painter::new(app.clone(), &fixture.context)));
                    assert!(self::text(&page, "the end"));
                    let ctx = egui::Context::default();
                    ctx.set_pixels_per_point(scale);
                    let at = (egui::vec2(41.0, 33.0) / scale).to_pos2();
                    let mut pane = Pane { page, ctx, rect: egui::Rect::from_min_size(at, size.into()), shapes: Vec::new() };
                    (0..2).for_each(|_| drop(pane.frame(&[])));
                    pane
                };
                let what = format!("{}x{} points at {scale}", diagram[0], diagram[1]);
                for (by, there, back, count) in [("a line", (Key::J, false, "j"), (Key::K, false, "k"), 400), ("a page", (Key::PageDown, false, ""), (Key::PageUp, false, ""), 9)] {
                    let mut steps: [Vec<Step>; 4] = Default::default();
                    for _ in 0..if count > 100 { 1 } else { 3 } {
                        let mut pane = open();
                        let mut seen: Vec<u64> = Vec::new();
                        let mut before: Vec<u64> = Vec::new();
                        for key in std::iter::repeat_n(there, count).chain(std::iter::repeat_n(back, count)) {
                            let mut keys = vec![key];
                            // Once for the key, and once more when a diagram is drawn.
                            for _ in 0..2 {
                                let step = step(fixture, &mut pane, &keys);
                                let now = picture_ids(&pane);
                                let new = now.iter().filter(|id| !before.contains(id)).collect::<Vec<_>>();
                                let kind = match (now.is_empty(), new.is_empty()) {
                                    (true, _) => 0,
                                    (_, true) => 1,
                                    _ if new.iter().any(|id| !seen.contains(id)) => 2,
                                    _ => 3,
                                };
                                steps[kind].push(step);
                                seen.extend(now.iter().filter(|id| !seen.contains(id)).collect::<Vec<_>>());
                                before = now;
                                if !waits_for_a_diagram(&mut pane) {
                                    break;
                                }
                                keys.clear();
                            }
                        }
                    }
                    for (name, steps) in NAMES.iter().zip(&steps) {
                        tell(&format!("{what}, {by} at a time, {name}"), steps);
                    }
                }
                // As a key that is held down, with the window's own pace and
                // whatever the GPU still has to do.
                let mut pane = open();
                (0..2).for_each(|_| {
                    (0..230).for_each(|_| drop(pane.frame(&[(Key::J, false, "j")])));
                    while waits_for_a_diagram(&mut pane) {
                        pane.frame(&[]);
                    }
                    pane.frame(&[(Key::G, false, "g"), (Key::G, false, "g")]);
                });
                let (mut late, mut main) = ([[0; 2]; 2], Vec::new());
                let mut next = Instant::now();
                for key in std::iter::repeat_n((Key::J, false, "j"), 230).chain(std::iter::repeat_n((Key::K, false, "k"), 230)) {
                    std::thread::sleep(next.saturating_duration_since(Instant::now()));
                    next += Duration::from_micros(16_667);
                    let start = Instant::now();
                    pane.pass(&[key]);
                    main.push(start.elapsed());
                    let of = &mut late[usize::from(!picture_ids(&pane).is_empty())];
                    of[0] += usize::from(!pane.page.painter.is_shown());
                    of[1] += 1;
                }
                println!("{what}, a line every 16.7 ms: {} of {} passes late with no diagram in view, {} of {} with one", late[0][0], late[0][1], late[1][0], late[1][1]);
                say(&format!("{what}, a line every 16.7 ms: the main thread"), main);
            }
        }
    });
}

/// Whether a diagram that is in view has yet to be in the page: true once it
/// is drawn, for the next pass to have it.
fn waits_for_a_diagram(pane: &mut Pane) -> bool {
    // A diagram's text is on the page, and not seen.
    let page = pane.page.painter.page().unwrap();
    let rows = page.cells.chunks(page.columns).filter(|row| row.iter().any(|cell| cell.invisible && !cell.text.trim().is_empty()));
    if rows.count() <= picture_ids(pane).len() {
        return false;
    }
    std::thread::sleep(Duration::from_millis(30));
    true
}
