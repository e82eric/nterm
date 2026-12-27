//! The pixels of the pictures in a pane, sent to each client that shows it, or
//! asked for its history: once, as long as the pane has them.
//!
//! They go beside the changes of the screen, a few pieces on their way at a
//! time, each picture packed and sent by a thread of its own: what is typed and
//! printed in the meantime waits for a piece at the most.
use crate::server::{Outbox, Shell, State};
use crate::vt::Pixels;
use nterm_session::lines::pictures::{Pictures, Piece};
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
    /// Those of a history it asked for that it has yet to be sent.
    held: Vec<Picture>,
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
    /// Wait until another can go. False if none can any more.
    fn enter(&self) -> bool {
        let mut free = self.freed.wait_while(self.free.lock().unwrap(), |free| *free == Some(0)).unwrap();
        free.as_mut().map(|free| *free -= 1).is_some()
    }
}

impl Gallery {
    pub(crate) fn new(pane: PaneId, client: u64, outbox: Outbox) -> Self {
        let way = Way { free: Mutex::new(Some(AT_ONCE)), freed: Condvar::new() };
        Self { pane, client, outbox, has: Vec::new(), held: Vec::new(), sending: None, way: Arc::new(way) }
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

    /// It is to have these of a history, seen or not.
    pub(crate) fn hold(&mut self, pictures: Vec<Picture>) {
        self.held = pictures;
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
    let State { galleries, watchers, shows, terminal, .. } = state;
    let alternate = terminal.is_alternate();
    for gallery in galleries {
        // The pixels it had before stay until it has those there are now: they
        // are drawn until then.
        let is_gone = |has: &Has| {
            has.alternate == alternate
                && gallery.sending != Some(has.picture.pixels)
                && terminal.picture(has.picture.image).is_none_or(|now| now != has.picture.pixels && gallery.has(now))
        };
        let is_gone: Vec<bool> = gallery.has.iter().map(is_gone).collect();
        let mut is_gone = is_gone.into_iter();
        let gone: Vec<Has> = gallery.has.extract_if(.., |_| is_gone.next() == Some(true)).collect();
        gallery.tell_gone(&gone);
        if gallery.sending.is_some() {
            continue;
        }
        let watches = watchers.iter().any(|watcher| watcher.of(gallery.client));
        let seen: &[Picture] = if watches { shows } else { &[] };
        let lacks = |picture: &&Picture| !gallery.has(picture.pixels) && terminal.picture(picture.image) == Some(picture.pixels);
        let next = seen.iter().chain(&gallery.held).find(lacks).copied();
        let Some((picture, pixels)) = next.and_then(|next| Some((next, terminal.pixels(next.image)?))) else { continue };
        let (shell, outbox, way, client) = (shell.clone(), gallery.outbox.clone(), gallery.way.clone(), gallery.client);
        let work = move || {
            let file = pack(&pixels);
            for (bytes, at) in file.chunks(PIECE).zip(0..) {
                let from = (at * PIECE) as u32;
                let piece = Piece { image: picture.image, pixels: picture.pixels, length: file.len() as u32, from, bytes: bytes.to_vec() };
                if !way.enter() || outbox.send(Frame::Picture { pane: shell.id, bytes: piece.encode() }.encode()).is_err() {
                    return;
                }
            }
            let state = &mut *shell.state.lock().unwrap();
            for gallery in state.galleries.iter_mut().filter(|gallery| gallery.of(client)) {
                gallery.sending = None;
            }
            send(&shell, state);
        };
        if let Err(error) = std::thread::Builder::new().name(format!("pane {} picture", gallery.pane)).spawn(work) {
            crate::log::log(format_args!("pane {}: a picture is not sent: {error}", gallery.pane));
            continue;
        }
        gallery.sending = Some(picture.pixels);
        gallery.has.push(Has { picture, alternate });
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
