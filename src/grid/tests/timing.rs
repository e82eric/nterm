//! How long a grid takes on the thread that calls it: the work of the CPU and
//! handing it to the GPU, but not what the GPU then does. A software adapter
//! does that on the CPU too, and all the numbers in the trial's report came
//! from one (Microsoft Basic Render Driver). Run it in a release build, alone:
//!
//! ```text
//! cargo test --release --bin nterm grid::tests::timing -- --ignored --nocapture
//! ```
use super::*;
use std::fmt::Write as _;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

const SIZES: [[u32; 2]; 2] = [[240, 60], [426, 108]];

/// A screen full of words, in a color of their own every few. Another `seed`
/// has other words in every row.
fn screen(seed: u32, [columns, rows]: [u32; 2]) -> String {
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

fn report(what: &str, mut times: Vec<Duration>) {
    times.sort();
    let at = |part: usize| times[(times.len() - 1) * part / 100].as_secs_f64() * 1000.0;
    println!("{what}: median {:.2} ms, 95th {:.2} ms, worst {:.2} ms, of {}", at(50), at(95), at(100), times.len());
}

/// Wait for the GPU, so that what is timed next does not wait behind it.
fn settle(fixture: &Fixture) {
    fixture.gpu.device.poll(egui_wgpu::wgpu::PollType::wait_indefinitely()).unwrap();
}

fn timed(run: impl FnOnce()) -> Duration {
    let start = Instant::now();
    run();
    start.elapsed()
}

fn show(grid: &mut Grid, page: Page) -> Duration {
    timed(|| {
        grid.show(page).unwrap();
        grid.draw(true, true).unwrap();
    })
}

#[test]
#[ignore = "measures"]
fn whole_screens_and_single_rows() {
    on_app_thread(|fixture| {
        println!("adapter: {}, debug build: {}", fixture.gpu.adapter.get_info().name, cfg!(debug_assertions));
        for cells in SIZES {
            let name = format!("{}x{}", cells[0], cells[1]);
            let app = App::new("");
            let size = app.size(1.0, cells[0], cells[1]);
            let twin = Terminal::new(&app, &fixture.context, 1.0, None, size);
            let page = |text: &str| {
                twin.write(text.as_bytes());
                twin.page()
            };
            let pages = [page(&screen(1, cells)), page(&screen(2, cells))];
            assert_eq!((u32::from(pages[0].columns), u32::from(pages[0].rows)), (cells[0], cells[1]));

            let before = fixture.context.usage().2;
            let mut grid = Grid::new(app.0, &fixture.context, 1.0, None, size).unwrap();
            println!("{name} first draw, which loads the font's glyphs: {:.2} ms", show(&mut grid, pages[0].clone()).as_secs_f64() * 1000.0);
            let mut full = Vec::new();
            for i in 1..=60 {
                let page = pages[i % 2].clone();
                settle(fixture);
                full.push(show(&mut grid, page));
            }
            report(&format!("{name} whole screen"), full);

            // What the times are made of: with nothing changed, drawing only
            // hands the GPU what it had.
            let (mut given, mut same) = (Vec::new(), Vec::new());
            for i in 1..=60 {
                let page = pages[i % 2].clone();
                settle(fixture);
                given.push(timed(|| grid.show(page).unwrap()));
                grid.draw(true, true).unwrap();
                settle(fixture);
                same.push(timed(|| grid.draw(true, true).unwrap()));
            }
            report(&format!("{name} of it giving the rows"), given);
            report(&format!("{name} drawing with nothing changed"), same);

            let mut row = Vec::new();
            for i in 0..200 {
                let mut page = pages[0].clone();
                page.lines[30] = pages[1].lines[i % 40].clone();
                // The styles of the other page are in other places.
                page.lines[30].spans.iter_mut().for_each(|span| span.style = 1 + span.style % 100);
                settle(fixture);
                row.push(show(&mut grid, page));
            }
            report(&format!("{name} one row"), row);
            println!("{name} GPU memory: {:.1} MiB", (fixture.context.usage().2 - before) as f64 / f64::from(1 << 20));

            let mut terminal = Vec::new();
            for i in 1..=60 {
                twin.write(screen(1 + i % 2, cells).as_bytes());
                settle(fixture);
                let mut frame = GpuFrame::default();
                terminal.push(timed(|| unsafe {
                    assert!(ghostty_grid_twin_draw(twin.raw, true, true) && ghostty_grid_twin_take_frame(twin.raw, &mut frame));
                }));
                unsafe { fixture.context.release(frame.texture) };
            }
            report(&format!("{name} whole screen, the terminal itself"), terminal);
        }
    });
}

#[test]
#[ignore = "measures"]
fn a_first_draw_with_fonts_to_find() {
    on_app_thread(|fixture| {
        let app = App::new("");
        let size = app.size(1.0, 240, 60);
        // Read by a twin that never draws, so that the glyphs are not loaded.
        let twin = Terminal::new(&app, &fixture.context, 1.0, None, size);
        let mut text = String::new();
        for y in 0..60u32 {
            text.extend((0..100).map(|x| char::from_u32(0x4e00 + y * 100 + x).unwrap()));
            text.extend((0..15).map(|x| char::from_u32(0x1f300 + (y * 15 + x) % 0x300).unwrap()));
            text += if y < 59 { "\r\n" } else { "" };
        }
        twin.write(text.as_bytes());
        let page = twin.page();
        let mut grid = Grid::new(app.0, &fixture.context, 1.0, None, size).unwrap();
        for what in ["first draw", "again"] {
            grid.renderer.shown = None;
            settle(fixture);
            let time = show(&mut grid, page.clone());
            println!("240x60 with 6000 Chinese characters and 900 emoji, {what}: {:.2} ms", time.as_secs_f64() * 1000.0);
        }
    });
}

struct OnThread(Terminal);
// Ghostty draws a surface on a thread of its own too.
unsafe impl Send for OnThread {}

#[test]
#[ignore = "measures"]
fn beside_a_terminal_that_is_flooded() {
    on_app_thread(|fixture| {
        let app = App::new("");
        let cells = SIZES[1];
        let size = app.size(1.0, cells[0], cells[1]);
        let mut grid = Grid::new(app.0, &fixture.context, 1.0, None, size).unwrap();
        let twin = Terminal::new(&app, &fixture.context, 1.0, None, size);
        let pages = [1, 2].map(|seed| {
            twin.write(screen(seed, cells).as_bytes());
            twin.page()
        });
        let flooded = OnThread(twin);
        let (stop, frames) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicU64::new(0)));
        let thread = std::thread::spawn({
            let (stop, frames) = (stop.clone(), frames.clone());
            move || {
                let flooded = flooded;
                let mut seed = 3;
                while !stop.load(Ordering::Relaxed) {
                    // New characters too, which the font has yet to load.
                    let new: String = (0..50).filter_map(|i| char::from_u32(0x4e00 + (seed * 50 + i) % 20_000)).collect();
                    flooded.0.write((screen(seed, cells) + &new).as_bytes());
                    let mut frame = GpuFrame::default();
                    unsafe {
                        assert!(ghostty_grid_twin_draw(flooded.0.raw, true, true) && ghostty_grid_twin_take_frame(flooded.0.raw, &mut frame));
                        flooded.0.context.release(frame.texture);
                    }
                    frames.fetch_add(1, Ordering::Relaxed);
                    seed += 1;
                }
                flooded
            }
        });
        show(&mut grid, pages[0].clone());
        let mut full = Vec::new();
        for i in 1..=100 {
            let page = pages[i % 2].clone();
            full.push(show(&mut grid, page));
        }
        stop.store(true, Ordering::Relaxed);
        let flooded = thread.join().unwrap();
        report("426x108 whole screen beside a flooded terminal", full);
        println!("the terminal drew {} frames meanwhile", frames.load(Ordering::Relaxed));
        drop((grid, flooded));
    });
}

/// What an image costs the thread that draws: to give it, which copies it, to
/// draw with it the first time, which uploads it, and once it is there. And
/// what the GPU then does, which a software adapter does on the CPU.
#[test]
#[ignore = "measures"]
fn images_given_and_drawn() {
    use crate::grid::images::{Image, Images, Layer, Placement};
    on_app_thread(|fixture| {
        println!("adapter: {}, debug build: {}", fixture.gpu.adapter.get_info().name, cfg!(debug_assertions));
        let app = App::new("");
        let size = app.size(1.5, 179, 44);
        let twin = Terminal::new(&app, &fixture.context, 1.5, None, size);
        twin.write(screen(1, [179, 44]).as_bytes());
        let mut grid = Grid::new(app.0, &fixture.context, 1.5, None, size).unwrap();
        show(&mut grid, twin.page());
        let gpu = || timed(|| settle(fixture));
        let mut none = Vec::new();
        for i in 0..40 {
            show(&mut grid, twin.page());
            grid.draw(i % 2 == 0, true).unwrap();
            none.push(gpu());
        }
        report("no image: the GPU", none);
        for size in [[600, 300], [900, 450], [900, 700], [1350, 1050], [2700, 2100]] {
            let rgba: Vec<u8> = (0..size[0] * size[1] * 4).map(|i| i as u8 | 0x80).collect();
            let mut times: [Vec<Duration>; 5] = Default::default();
            for id in 1..=20 {
                let images = [Image { id, generation: 1, size, rgba: &rgba }];
                let place = |y| [Placement { image: id, cell: [2, y], offset: [0, 0], size, source: [[0, 0], size], layer: Layer::UnderText }];
                settle(fixture);
                times[0].push(timed(|| grid.renderer.set_images(&Images { images: &images, placements: &place(3) }).unwrap()));
                times[1].push(timed(|| grid.draw(true, true).unwrap()));
                times[2].push(gpu());
                times[3].push(timed(|| {
                    grid.renderer.set_images(&Images { images: &images, placements: &place(2) }).unwrap();
                    grid.draw(true, true).unwrap();
                }));
                times[4].push(gpu());
            }
            for (what, times) in ["given", "drawn for the first time", "the GPU then", "moved and drawn", "the GPU then"].into_iter().zip(times) {
                report(&format!("{}x{}, {what}", size[0], size[1]), times);
            }
        }
    });
}
