//! What a picker's previews cost when a grid draws them, and when egui does.
//! As the numbers of `crate::grid::tests::timing`, these are without what the
//! GPU then does.
//!
//! ```text
//! cargo test --release --bin nterm drawn_tests::timing -- --ignored --nocapture --test-threads 1
//! ```
use super::*;

fn say(what: &str, mut times: Vec<Duration>) {
    times.sort();
    let at = |part: usize| times[(times.len() - 1) * part / 100].as_secs_f64() * 1000.0;
    println!("{what}: median {:.2} ms, 95th {:.2}, worst {:.2}, of {}", at(50), at(95), at(100), times.len());
}

/// The first line of a preview, which says which it is.
fn marker(row: usize) -> String {
    format!("@{row}@\n")
}

/// Previews of code, which differ in all of their text.
fn code(row: usize) -> Preview {
    const FILES: [&str; 5] = [
        include_str!("../../picker.rs"),
        include_str!("../config.rs"),
        include_str!("../fed.rs"),
        include_str!("../../grid/page.rs"),
        include_str!("../../painter.rs"),
    ];
    let lines = FILES[row % FILES.len()].lines().skip(row * 7 % 200).take(200);
    Preview::Text(marker(row) + &lines.collect::<Vec<_>>().join("\n"))
}

/// Previews of Chinese characters, new ones in each.
fn chinese(row: usize) -> Preview {
    let characters: Vec<char> = (0x4e00 + row as u32 * 360..).filter_map(char::from_u32).take(360).collect();
    let lines = characters.chunks(30).map(|line| line.iter().collect::<String>());
    Preview::Text(marker(row) + &lines.collect::<Vec<_>>().join("\n"))
}

/// Previews of pictures, each of another width. egui draws them where there is
/// no grid, as it did for all pickers before grids had them.
fn pictures(row: usize) -> Preview {
    let size = [wide(row), 500];
    let rgba = (0..size[0] * size[1]).flat_map(|at| [at as u8, (at >> 8) as u8, (at * 7) as u8, 255]).collect();
    Preview::Image(Arc::new(nfm_egui::preview::PreviewImage::new(size, rgba)))
}

fn wide(row: usize) -> usize {
    600 + row * 10
}

impl Shown {
    /// A pass, and what egui then makes of its shapes.
    fn whole_pass(&mut self, keys: &[(Key, Modifiers)]) {
        self.pass(keys);
        drop(self.ctx.tessellate(self.shapes.clone(), self.ctx.pixels_per_point()));
    }

    /// Whether the preview of the selected row is what is seen.
    fn is_there(&self) -> bool {
        let Some(row) = self.picker.shared.selection().map(|selected| selected.index) else { return false };
        let marker = marker(row);
        if let Some(painter) = &self.picker.painter {
            let page = painter.shown();
            let picture = page.as_ref().and_then(|page| page.marks.iter().find_map(|mark| match &mark.paint {
                nfm_egui::Paint::Picture(picture) => Some(picture.size()[0]),
                nfm_egui::Paint::Color(_) => None,
            }));
            return picture.map_or_else(|| says(page.as_deref(), marker.trim_end()), |picture| picture == wide(row));
        }
        let picture = self.shapes.iter().find_map(|shape| match &shape.shape {
            Shape::Mesh(mesh) if mesh.texture_id != egui::TextureId::default() => Some(mesh.calc_bounds()),
            Shape::Rect(rect) if rect.brush.is_some() => Some(rect.rect),
            _ => None,
        });
        if let Some(rect) = picture {
            return (rect.width() / rect.height() * 500.0 - wide(row) as f32).abs() < 4.0;
        }
        // egui lays each of its cells out alone.
        let texts = self.shapes.iter().filter_map(|shape| match &shape.shape {
            Shape::Text(text) => Some((text.pos.y as i32, text.pos.x as i32, text.galley.text())),
            _ => None,
        });
        let mut texts: Vec<_> = texts.collect();
        texts.sort();
        texts.into_iter().map(|(_, _, text)| text).collect::<String>().contains(marker.trim_end())
    }

    /// Passes until it is, each of which `pass` does.
    fn until_there(&mut self, mut pass: impl FnMut(&mut Self)) {
        let end = Instant::now() + Duration::from_secs(5);
        while !self.is_there() {
            assert!(Instant::now() < end, "the preview never comes");
            pass(self);
        }
    }

    /// Whether the grid shows an earlier page than the picker has.
    fn is_late(&self) -> bool {
        let pages = self.picker.painter.as_ref().and_then(|painter| painter.page().zip(painter.shown()));
        pages.is_some_and(|(page, shown)| page.cells != shown.cells || page.marks != shown.marks)
    }
}

#[test]
#[ignore = "measures"]
fn opening_a_picker_and_going_through_its_list() {
    on_app_thread(|fixture| {
        println!("adapter: {}, debug build: {}", fixture.gpu.adapter.get_info().name, cfg!(debug_assertions));
        let (app, painter_factory) = painter_factory(fixture);
        for (name, preview) in [("code", code as Previews), ("Chinese", chinese as Previews), ("pictures", pictures as Previews)] {
            for scale in [1.0, 1.5] {
                // As a terminal does, it keeps the font open while pickers
                // come and go: loading it again takes over 100 ms.
                let mut beside = Shown::new(Some(&painter_factory), 1, scale, |_| Preview::Text("a terminal".into()));
                beside.until_shows("a terminal");
                for painter_factory in [None, Some(&painter_factory)] {
                    let what = format!("{name} at {scale}, {}", if painter_factory.is_some() { "a grid" } else { "egui" });
                    let mut times: [Vec<Duration>; 5] = Default::default();
                    for _ in 0..20 {
                        let start = Instant::now();
                        let mut shown = Shown::new(painter_factory, 40, scale, preview);
                        times[0].push(start.elapsed());
                        shown.until_there(|shown| shown.whole_pass(&[]));
                        times[1].push(start.elapsed());
                    }
                    let mut shown = Shown::new(painter_factory, 40, scale, preview);
                    shown.until_there(|shown| shown.whole_pass(&[]));
                    let (mut late, steps) = (0, 76);
                    for step in 0..steps {
                        let key = if step / 38 % 2 == 0 { UP } else { DOWN };
                        let start = Instant::now();
                        shown.whole_pass(&[key]);
                        times[2].push(start.elapsed());
                        let mut was_late = false;
                        shown.until_there(|shown| {
                            let pass = Instant::now();
                            shown.whole_pass(&[]);
                            times[3].push(pass.elapsed());
                            was_late |= shown.is_late();
                        });
                        times[4].push(start.elapsed());
                        late += usize::from(was_late);
                    }
                    let whats = ["opened, to the end of its second pass", "to its first preview", "the pass with the key", "a pass after it", "from the key to the preview"];
                    for (part, times) in whats.into_iter().zip(times).filter(|(_, times)| !times.is_empty()) {
                        say(&format!("{what}, {part}"), times);
                    }
                    if painter_factory.is_some() {
                        println!("{what}: {late} of {steps} previews were not drawn in the pass that asked for them");
                    }
                }
                drop(beside);
                while app.1.running() > 0 {
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
        }
    });
}
