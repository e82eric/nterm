//! The pixels of the pictures in a pane, and the figures of a page, sent to each client that shows it, or
//! has a copy of its rows: once, as long as the pane or the copy has them.
//!
//! They go beside the changes of the screen, a few pieces on their way at a
//! time, each picture packed and sent by a thread of its own: what is typed and
//! printed in the meantime waits for a piece at the most.
use crate::server::{Outbox, Shell, State};
use crate::vt::Pixels;
use bincode::Options as _;
use nterm_session::form;
use nterm_session::lines::pictures::Pictures;
use nterm_session::screen::Piece;
use nterm_session::protocol::{Control, Frame, PaneId};
use std::sync::{Arc, Condvar, Mutex};

const PIECE: usize = 64 << 10;
/// How many pieces are on their way to a client at a time, for a pane.
const AT_ONCE: usize = 4;

/// What one client has of a pane's pictures.
pub(crate) struct Gallery {
    pane: PaneId,
    client: u64,
    outbox: Outbox,
    has: Vec<Has>,
    /// Those of a copy that it has of the pane's rows, and whose screen's they
    /// are. It keeps them as long as it has that.
    held: Vec<Picture>,
    held_alternate: bool,
    /// The pixels being sent, which it `has`.
    sending: Option<u64>,
    way: Arc<Way>,
}

/// A picture by its program's number, and which pixels: see `Placed`.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Picture {
    image: u32,
    pixels: u64,
}

struct Has {
    picture: Picture,
    /// It is the alternate screen's. The two know nothing of each other's.
    alternate: bool,
}

/// The pictures of `pictures`, each once.
pub(crate) fn of(pictures: &Pictures) -> Vec<Picture> {
    let mut all: Vec<Picture> = Vec::new();
    for placed in &pictures.placed {
        let picture = Picture { image: placed.image, pixels: placed.pixels };
        if !all.contains(&picture) {
            all.push(picture);
        }
    }
    all
}

/// Lets so many pieces on their way.
struct Way {
    /// How many more, or none once the client has gone.
    free: Mutex<Option<usize>>,
    freed: Condvar,
}

impl Way {
    /// Wait until another can go, and send it. False if none can any more: none
    /// comes after its picture was said to be gone.
    fn send(&self, outbox: &Outbox, piece: Vec<u8>) -> bool {
        let mut free = self.freed.wait_while(self.free.lock().unwrap(), |free| *free == Some(0)).unwrap();
        let Some(free) = &mut *free else { return false };
        *free -= 1;
        outbox.send(piece).is_ok()
    }
}

impl Gallery {
    pub(crate) fn new(pane: PaneId, client: u64, outbox: Outbox) -> Self {
        let way = Way { free: Mutex::new(Some(AT_ONCE)), freed: Condvar::new() };
        Self { pane, client, outbox, has: Vec::new(), held: Vec::new(), held_alternate: false, sending: None, way: Arc::new(way) }
    }

    pub(crate) fn of(&self, client: u64) -> bool {
        self.client == client
    }

    /// A piece has come to it.
    pub(crate) fn piece_taken(&self) {
        if let Some(free) = &mut *self.way.free.lock().unwrap() {
            *free += 1;
        }
        self.way.freed.notify_one();
    }

    /// It is to have these of a copy, seen or not.
    pub(crate) fn hold(&mut self, pictures: Vec<Picture>, alternate: bool) {
        (self.held, self.held_alternate) = (pictures, alternate);
    }

    fn has(&self, pixels: u64) -> bool {
        self.has.iter().any(|has| has.picture.pixels == pixels)
    }

    fn tell_gone(&self, gone: &[Has]) {
        if !gone.is_empty() {
            let pixels = gone.iter().map(|has| has.picture.pixels).collect();
            let _ = self.outbox.send(Frame::Control(Control::PicturesGone { pane: self.pane, pixels }).encode());
        }
    }

    /// Send it `has`, whose file `pack` makes, on a thread of its own.
    fn give(&mut self, shell: &Arc<Shell>, has: Has, figure: bool, pack: impl FnOnce() -> Vec<u8> + Send + 'static) {
        let Picture { image, pixels } = has.picture;
        // The pane may go meanwhile, and wakes this then: see `Gallery::drop`.
        let (pane, shell, outbox, way, client) = (self.pane, Arc::downgrade(shell), self.outbox.clone(), self.way.clone(), self.client);
        let work = move || {
            let file = pack();
            for (bytes, at) in file.chunks(PIECE).zip(0..) {
                let from = (at * PIECE) as u32;
                let piece = Piece { figure, image, pixels, length: file.len() as u32, from, bytes: bytes.to_vec() };
                if !way.send(&outbox, Frame::Picture { pane, bytes: piece.encode() }.encode()) {
                    return;
                }
            }
            let Some(shell) = shell.upgrade() else { return };
            let state = &mut *shell.state.lock().unwrap();
            for gallery in state.galleries.iter_mut().filter(|gallery| gallery.of(client)) {
                gallery.sending = None;
            }
            send(&shell, state);
        };
        if let Err(error) = std::thread::Builder::new().name(format!("pane {pane} picture")).spawn(work) {
            crate::log::log(format_args!("pane {pane}: a picture is not sent: {error}"));
            return;
        }
        self.sending = Some(pixels);
        self.has.push(has);
    }
}

impl Drop for Gallery {
    /// The client has gone, or the pane.
    fn drop(&mut self) {
        *self.way.free.lock().unwrap() = None;
        self.way.freed.notify_one();
        self.tell_gone(&self.has);
    }
}

/// Send each client what it lacks of what it sees, one picture at a time, and
/// tell it what is gone.
pub(crate) fn send(shell: &Arc<Shell>, state: &mut State) {
    if shell.is_page() {
        return send_figures(shell, state);
    }
    let State { galleries, watchers, copies, shows, terminal, .. } = state;
    let alternate = terminal.is_alternate();
    for gallery in galleries {
        // The pixels of a picture stay until others of it have been sent whole:
        // they are drawn until then. Those need not be what it has now, which
        // for one that moves may never be.
        let is_gone = |has: &Has| {
            let newer = |other: &Has| {
                (other.picture.image, other.alternate) == (has.picture.image, has.alternate)
                    && other.picture.pixels > has.picture.pixels
                    && gallery.sending != Some(other.picture.pixels)
            };
            gallery.sending != Some(has.picture.pixels)
                && !gallery.held.contains(&has.picture)
                && (gallery.has.iter().any(newer) || has.alternate == alternate && terminal.picture(has.picture.image).is_none())
        };
        let is_gone: Vec<bool> = gallery.has.iter().map(is_gone).collect();
        let mut is_gone = is_gone.into_iter();
        let gone: Vec<Has> = gallery.has.extract_if(.., |_| is_gone.next() == Some(true)).collect();
        gallery.tell_gone(&gone);
        if gallery.sending.is_some() {
            continue;
        }
        let watches = watchers.iter().any(|watcher| watcher.sees_terminal(gallery.client, copies));
        let seen: &[Picture] = if watches { shows } else { &[] };
        let lacks = |picture: &&Picture| !gallery.has(picture.pixels) && terminal.picture(picture.image) == Some(picture.pixels);
        // One that moves may have other pixels already than in the copy.
        let of_held = |held: &Picture| {
            let now = Picture { image: held.image, pixels: terminal.picture(held.image)? };
            let has_none = !gallery.has.iter().any(|has| (has.picture.image, has.alternate) == (now.image, alternate));
            (has_none || now == *held && !gallery.has(now.pixels)).then_some(now)
        };
        let held = || gallery.held.iter().filter(|_| gallery.held_alternate == alternate).find_map(of_held);
        let next = seen.iter().find(lacks).copied().or_else(held);
        let Some((picture, pixels)) = next.and_then(|next| Some((next, terminal.pixels(next.image)?))) else { continue };
        gallery.give(shell, Has { picture, alternate }, false, move || pack(&pixels));
    }
}

/// As `send`, of a page's figures: a client has each as long as the page.
fn send_figures(shell: &Arc<Shell>, state: &mut State) {
    let State { galleries, figures, .. } = state;
    for gallery in galleries {
        let sending = gallery.sending;
        let is_gone = |has: &mut Has| sending != Some(has.picture.pixels) && !figures.iter().any(|(number, _)| *number == has.picture.pixels);
        let gone: Vec<Has> = gallery.has.extract_if(.., is_gone).collect();
        gallery.tell_gone(&gone);
        if gallery.sending.is_some() {
            continue;
        }
        let Some((number, figure)) = figures.iter().find(|(number, _)| !gallery.has(*number)).cloned() else { continue };
        let has = Has { picture: Picture { image: 0, pixels: number }, alternate: false };
        gallery.give(shell, has, true, move || form().serialize(&*figure).expect("a figure serializes"));
    }
}

/// The picture as a PNG, made quickly rather than small.
fn pack(pixels: &Pixels) -> Vec<u8> {
    let mut file = Vec::new();
    let mut encoder = png::Encoder::new(&mut file, pixels.size[0], pixels.size[1]);
    encoder.set_color(pixels.color);
    encoder.set_compression(png::Compression::Fastest);
    let written = encoder.write_header().and_then(|mut writer| writer.write_image_data(&pixels.bytes));
    written.expect("a picture packs");
    file
}
