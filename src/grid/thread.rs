//! The thread that draws a page, and what it and the main thread hand each
//! other: pages one way, of which only the latest is drawn, and frames the
//! other.
//!
//! A page has a thread of its own, from the first time it is drawn until it is
//! closed. Nothing waits for one that is closed: it ends once it has drawn
//! what it is drawing, and hands its grid to `Threads`, which frees it on the
//! app's thread.
use super::page::Asked;
use super::{Renderer, cells, images::{self, Recent}};
use crate::painter::Frame;
use std::cell::RefCell;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Every thread that draws a page of the app's, and the grids that they are
/// done with. It is the app's thread's.
#[derive(Default)]
pub(crate) struct Threads {
    running: RefCell<Vec<JoinHandle<()>>>,
    returned: Arc<Mutex<Vec<Renderer>>>,
}

impl Threads {
    /// Free the grids that were handed back. A thread that hands one back
    /// wakes the windows, so that this is called.
    pub(crate) fn collect(&self) {
        let returned = std::mem::take(&mut *self.returned.lock().unwrap_or_else(|error| error.into_inner()));
        drop(returned);
        self.running.borrow_mut().retain(|thread| !thread.is_finished());
    }

    /// Wait for the threads to end, once every page is closed, and free their
    /// grids: the app may be freed after that.
    pub(crate) fn finish(&self) {
        for thread in self.running.take() {
            let _ = thread.join();
        }
        self.collect();
    }

    #[cfg(test)]
    pub(crate) fn running(&self) -> usize {
        self.collect();
        self.running.borrow().len()
    }
}

/// The main thread's end of a thread that draws a page.
pub(super) struct Drawing {
    shared: Arc<Shared>,
}

#[derive(Default)]
struct Shared {
    slot: Mutex<Slot>,
    /// Something is asked of the thread.
    asked: Condvar,
    /// The thread has an answer.
    answered: Condvar,
    #[cfg(test)]
    test: Test,
}

#[derive(Default)]
struct Slot {
    /// The page to draw next. One it takes the place of is never drawn.
    next: Option<Job>,
    /// What to draw it and the following ones with, in place of what there is.
    renderer: Option<Renderer>,
    /// The frame drawn last, until it is taken. One that is not is released.
    drawn: Option<Drawn>,
    /// The turn that could not be drawn, and why. The thread has nothing to
    /// draw with after that, until it is given something.
    failed: Option<(u64, String)>,
    /// A frame of an earlier turn is not wanted.
    wanted_from: u64,
    /// Wake the window with the next answer: not while the main thread waits.
    wake: bool,
    closing: bool,
}

/// A page to draw. Turns only go up.
pub(super) struct Job {
    pub(super) turn: u64,
    pub(super) asked: Asked,
}

/// The frame of a page, and what it was made from.
pub(super) struct Drawn {
    pub(super) turn: u64,
    pub(super) asked: Asked,
    pub(super) frame: Frame,
}

/// What there is of the thread's since it was last asked.
#[derive(Default)]
pub(super) struct Answer {
    pub(super) drawn: Option<Drawn>,
    pub(super) failed: Option<(u64, String)>,
}

impl Shared {
    fn slot(&self) -> MutexGuard<'_, Slot> {
        self.slot.lock().unwrap_or_else(|error| error.into_inner())
    }
}

impl Drawing {
    /// `ctx` is woken for what the thread has when nothing waits for it.
    pub(super) fn start(threads: &Threads, ctx: &egui::Context) -> Result<Self, String> {
        let shared = Arc::new(Shared::default());
        let (theirs, returned, ctx) = (shared.clone(), threads.returned.clone(), ctx.clone());
        let thread = std::thread::Builder::new()
            .name("page".into())
            // As much as Ghostty gives the threads that draw its surfaces: see
            // host_thread.zig.
            .stack_size(2 << 20)
            .spawn(move || run(&theirs, &returned, &ctx))
            .map_err(|error| format!("start a thread to draw a page: {error}"))?;
        threads.running.borrow_mut().push(thread);
        Ok(Self { shared })
    }

    /// Draw `job` next, and with `renderer` from it on if there is one. The two
    /// go together: an earlier page is never drawn with a later one's.
    pub(super) fn ask(&self, job: Job, renderer: Option<Renderer>) {
        let mut slot = self.shared.slot();
        slot.next = Some(job);
        let unused = renderer.and_then(|renderer| slot.renderer.replace(renderer));
        drop(slot);
        self.shared.asked.notify_one();
        // One that was never taken is freed here, as it was made here.
        drop(unused);
    }

    /// Draw nothing that was asked for up to `turn`, and leave what is being
    /// drawn of it.
    pub(super) fn forget(&self, turn: u64) {
        let mut slot = self.shared.slot();
        slot.wanted_from = turn + 1;
        slot.wake = false;
        (slot.next, slot.drawn) = (None, None);
    }

    /// What it has drawn, once it is done with `turn`, or after `limit`. If it
    /// is not done by then it wakes the window when it is.
    pub(super) fn answer(&self, turn: u64, limit: Duration) -> Answer {
        let until = Instant::now() + limit;
        let _precise = (!limit.is_zero()).then(PreciseWaits::new);
        let mut slot = self.shared.slot();
        slot.wake = false;
        loop {
            // After a failure there is nothing more to wait for: it may have
            // to be given what to draw `turn` with.
            let done = slot.failed.is_some() || slot.drawn.as_ref().is_some_and(|drawn| drawn.turn >= turn);
            let left = until.saturating_duration_since(Instant::now());
            if done || left.is_zero() {
                slot.wake = !done;
                return Answer { drawn: slot.drawn.take(), failed: slot.failed.take() };
            }
            slot = self.shared.answered.wait_timeout(slot, left).unwrap_or_else(|error| error.into_inner()).0;
        }
    }
}

/// While there is one, a wait with a limit ends a millisecond after that at the
/// most. Windows ends waits at a tick of its clock, which comes 64 times a
/// second otherwise: one of 4 ms takes up to 16.
struct PreciseWaits;

impl PreciseWaits {
    fn new() -> Self {
        #[cfg(windows)]
        unsafe {
            windows_sys::Win32::Media::timeBeginPeriod(1);
        }
        Self
    }
}

impl Drop for PreciseWaits {
    fn drop(&mut self) {
        #[cfg(windows)]
        unsafe {
            windows_sys::Win32::Media::timeEndPeriod(1);
        }
    }
}

impl Drop for Drawing {
    /// The page is closed. The thread is not waited for.
    fn drop(&mut self) {
        let mut slot = self.shared.slot();
        slot.closing = true;
        (slot.next, slot.drawn) = (None, None);
        drop(slot);
        self.shared.asked.notify_one();
    }
}

/// What the thread does.
fn run(shared: &Shared, returned: &Mutex<Vec<Renderer>>, ctx: &egui::Context) {
    let give_back = |renderer: Renderer| {
        returned.lock().unwrap_or_else(|error| error.into_inner()).push(renderer);
        crate::app::wake(ctx);
    };
    let mut renderer: Option<Renderer> = None;
    let mut recent = Recent::default();
    loop {
        let (job, new) = {
            let mut slot = shared.slot();
            loop {
                if slot.closing {
                    let unused = slot.renderer.take();
                    drop(slot);
                    renderer.into_iter().chain(unused).for_each(give_back);
                    return;
                }
                if let Some(job) = slot.next.take() {
                    break (job, slot.renderer.take());
                }
                slot = shared.asked.wait(slot).unwrap_or_else(|error| error.into_inner());
            }
        };
        if let Some(new) = new {
            // It has none of them on the GPU.
            recent = Recent::default();
            renderer.replace(new).into_iter().for_each(give_back);
        }
        // It could not draw with what it had. The main thread asks again once
        // it has read so.
        let Some(with) = &mut renderer else { continue };
        #[cfg(test)]
        shared.test.before_drawing();
        let drawn = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| draw(shared, with, &mut recent, &job)))
            .unwrap_or_else(|panic| Err(crate::native_error::panic_detail(panic.as_ref())));

        let mut slot = shared.slot();
        match drawn {
            // A frame that is not wanted is released here, as one is that
            // nobody has taken: no egui frame has sampled either.
            Ok((frame, refused)) if !slot.closing && job.turn >= slot.wanted_from => {
                slot.drawn = Some(Drawn { turn: job.turn, asked: job.asked, frame });
                // Also when the main thread waits for this one: the page is to
                // be made again.
                slot.wake |= refused;
            }
            Ok(_) => {}
            Err(error) => slot.failed = Some((job.turn, error)),
        }
        let failed = slot.failed.is_some();
        let wake = std::mem::take(&mut slot.wake);
        drop(slot);
        shared.answered.notify_one();
        if wake {
            crate::app::wake(ctx);
        }
        if failed && let Some(renderer) = renderer.take() {
            give_back(renderer);
        }
    }
}

/// Draw a page. A picture that cannot be drawn is refused, for the next page to
/// say so in its place, and the page is drawn without it: true if it has one.
fn draw(shared: &Shared, renderer: &mut Renderer, recent: &mut Recent, job: &Job) -> Result<(Frame, bool), String> {
    #[cfg(test)]
    shared.test.fails()?;
    let _ = shared;
    let page = &job.asked.page;
    renderer.resize(page.size);
    renderer.show(cells::rows(page))?;
    let pictures = || images::pictures(&page.marks);
    let largest = renderer.largest_side() as usize;
    for picture in pictures().filter(|picture| picture.size().iter().any(|side| *side > largest)) {
        picture.refuse(format!("it is over {largest} pixels wide or tall"));
    }
    let kept = recent.beside(&page.marks);
    loop {
        images::with(&page.marks, &kept, job.asked.cell(), |images| renderer.set_images(images))?;
        let error = match renderer.draw(true, true) {
            // One that another page had may have been refused there.
            Ok(frame) => return Ok((frame, pictures().any(|picture| picture.refused().is_some()))),
            Err(error) => error,
        };
        // Once for each picture there is, at the most.
        let missing = renderer.missing_image();
        let Some(picture) = pictures().find(|picture| Some(picture.id()) == missing) else { return Err(error) };
        crate::error_log::error("page", "A picture is left out of a page", &error);
        picture.refuse("the graphics card did not take it");
    }
}

/// What a test has the thread do, and hears of it.
#[cfg(test)]
#[derive(Default)]
struct Test {
    drawn: std::sync::atomic::AtomicUsize,
    fails: Mutex<Option<String>>,
    held: Mutex<bool>,
    let_go: Condvar,
}

#[cfg(test)]
impl Test {
    fn before_drawing(&self) {
        self.drawn.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        drop(self.let_go.wait_while(self.held.lock().unwrap(), |held| *held).unwrap());
    }

    fn fails(&self) -> Result<(), String> {
        self.fails.lock().unwrap().clone().map_or(Ok(()), Err)
    }
}

#[cfg(test)]
impl Drawing {
    /// How many pages it has begun to draw.
    pub(super) fn drawn(&self) -> usize {
        self.shared.test.drawn.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Have it fail with this from the next page on, or no longer.
    pub(super) fn fail(&self, error: Option<String>) {
        *self.shared.test.fails.lock().unwrap() = error;
    }

    /// Whether there is a failure that has yet to be read.
    pub(super) fn has_failed(&self) -> bool {
        self.shared.slot().failed.is_some()
    }

    /// What holds it before it draws its next page, until that is told to let
    /// go. It does so also once the page is closed.
    pub(super) fn holder(&self) -> Holder {
        *self.shared.test.held.lock().unwrap() = true;
        Holder(self.shared.clone())
    }

    /// Wait until it has answered `turn`, and leave the answer.
    pub(super) fn settle(&self, turn: u64) {
        let slot = self.shared.slot();
        let waits = |slot: &mut Slot| slot.failed.is_none() && slot.drawn.as_ref().is_none_or(|drawn| drawn.turn < turn);
        let (_slot, late) = self.shared.answered.wait_timeout_while(slot, Duration::from_secs(20), waits).unwrap();
        assert!(!late.timed_out(), "a page is never drawn");
    }
}

#[cfg(test)]
pub(crate) struct Holder(Arc<Shared>);

#[cfg(test)]
impl Drop for Holder {
    fn drop(&mut self) {
        *self.0.test.held.lock().unwrap() = false;
        self.0.test.let_go.notify_all();
    }
}
