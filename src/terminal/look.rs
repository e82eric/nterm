//! What is seen of a pane: its shell is watched, what that shows is drawn on a
//! thread of its own, and the last picture of it is kept. A pane of the window is
//! looked at so, as large as it is or small, and so is one of a waiting session
//! for a miniature: see `Terminal` and `miniature`. It does nothing to the shell,
//! and its daemon does not count it as showing the shell's session.
use crate::app::UserEvent;
use crate::grid::PainterFactory;
use crate::grid::live::{Feeder, Live};
use crate::session::Watch;
use nfm_page_renderer::{FramePainter, PaintCallback, Shrunk};
use std::cell::{Cell, RefCell};
use std::sync::Arc;

/// Let go of only after the frame whose paint may still draw it.
pub(super) struct Look {
    pub(super) live: Live,
    /// While the pane is seen.
    watch: RefCell<Option<Watch>>,
    /// It has been seen since the last frame began.
    seen: Cell<bool>,
    painter: Arc<egui::mutex::Mutex<FramePainter>>,
    /// The same for every picture: the window is told of each by `FrameReady`, and
    /// presents what it shows again only for that or once a shape in it is another.
    callback: PaintCallback,
    /// And what painted it small last, which is the same while the pane is.
    small: RefCell<Option<(Shrunk, PaintCallback)>>,
}

impl Look {
    /// For `window`, which is told whenever there is a picture to `acquire`.
    pub(super) fn new(painters: &PainterFactory, window: egui_winit::winit::window::WindowId) -> Result<Self, String> {
        // The next is drawn once this one is taken, so there is no more than one to tell of.
        let live = painters.live(move || {
            crate::app::tell(UserEvent::FrameReady(window));
        })?;
        let painter = Arc::new(egui::mutex::Mutex::new(painters.frame_painter()));
        let callback = nfm_page_renderer::callback(painter.clone());
        Ok(Self { live, watch: RefCell::default(), seen: Cell::new(false), painter, callback, small: RefCell::default() })
    }

    /// The pane is seen: what its shell shows is sent from now on, if it is not.
    /// `start` has it sent. False if that could not be.
    pub(super) fn see(&self, start: impl FnOnce(Feeder) -> Option<Watch>) -> bool {
        self.seen.set(true);
        let mut watch = self.watch.borrow_mut();
        if watch.is_none() {
            *watch = start(self.live.feeder());
        }
        watch.is_some()
    }

    /// Before the window draws a frame: stop watching the shell if the frame
    /// before did not show it.
    pub(super) fn before_frame(&self) {
        if !self.seen.take() && self.watch.take().is_some() {
            self.live.rest();
        }
    }

    /// Take the newest picture. Whether there was one to show.
    pub(super) fn acquire(&self) -> bool {
        let Some(frame) = self.live.take() else { return false };
        self.painter.lock().show(frame);
        // One that was still drawn when it was no longer seen: that before it goes.
        if self.watch.borrow().is_none() {
            self.live.rest();
        }
        true
    }

    /// Whether the picture of it that the window has, if any, is of before it was
    /// watched, and another is on its way.
    pub(super) fn awaits_picture(&self) -> bool {
        self.watch.borrow().is_some() && !self.live.is_current()
    }

    pub(super) fn set_corner_radius(&self, radius: f32) {
        self.painter.lock().set_corner_radius(radius);
    }

    /// What paints its picture pixel for pixel.
    pub(super) fn paint_callback(&self) -> PaintCallback {
        self.fill();
        self.callback.clone()
    }

    /// What paints `pane`, with its picture in it, scaled to a smaller rectangle.
    pub(super) fn small(&self, pane: Shrunk) -> PaintCallback {
        self.fill();
        let mut small = self.small.borrow_mut();
        let same = small.take().filter(|(of, _)| *of == pane);
        let (_, callback) = small.insert(same.unwrap_or_else(|| (pane, nfm_page_renderer::miniature(self.painter.clone(), pane))));
        callback.clone()
    }

    /// Have the terminals' background where its picture is smaller than its place.
    fn fill(&self) {
        self.painter.lock().set_fill(crate::colors::palette().background);
    }
}

impl Drop for Look {
    fn drop(&mut self) {
        // A callback that has yet to go may still hold the painter.
        self.painter.lock().destroy();
    }
}
