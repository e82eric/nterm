//! What a window on Windows is made of, as Windows composes it: the pages
//! of its web panes, and over them everything nterm draws.
//!
//! nterm draws a window into one image. A page is drawn by its browser,
//! not by nterm, and is under that image: where a web pane is, nterm
//! leaves the image clear, and the page shows through. Whatever nterm
//! draws there is over the page as it is over anything else: a picker, a
//! toast, a float, a border. See `crate::web_pane`.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::DirectComposition::{
    DCompositionCreateDevice2, IDCompositionDesktopDevice, IDCompositionTarget, IDCompositionVisual, IDCompositionVisual2,
};
use windows::core::{Interface, Result};

pub(crate) struct Composition {
    device: IDCompositionDesktopDevice,
    /// What ties the rest to the window, for as long as it is kept.
    _target: IDCompositionTarget,
    _root: IDCompositionVisual2,
    /// The pages of tiled panes, and over them those of floats.
    tiled: IDCompositionVisual2,
    floating: IDCompositionVisual2,
    /// What nterm draws, over both.
    ui: IDCompositionVisual2,
}

thread_local! {
    /// The windows of this process that are composed, by their handles.
    static WINDOWS: RefCell<HashMap<isize, Rc<Composition>>> = RefCell::default();
}

/// What the window `window` is made of, if it is composed.
pub(crate) fn of(window: *mut std::ffi::c_void) -> Option<Rc<Composition>> {
    WINDOWS.with_borrow(|windows| windows.get(&(window as isize)).cloned())
}

/// The window `window` is no more.
pub(crate) fn forget(window: *mut std::ffi::c_void) {
    WINDOWS.with_borrow_mut(|windows| windows.remove(&(window as isize)));
}

impl Composition {
    /// Compose the window `window`: nothing shows in it until nterm draws
    /// to `ui`.
    pub(crate) fn new(window: *mut std::ffi::c_void) -> Result<Rc<Self>> {
        let none = None::<&IDCompositionVisual>;
        let composition = unsafe {
            let device: IDCompositionDesktopDevice = DCompositionCreateDevice2(None)?;
            let target = device.CreateTargetForHwnd(HWND(window), true)?;
            let (root, tiled, floating, ui) =
                (device.CreateVisual()?, device.CreateVisual()?, device.CreateVisual()?, device.CreateVisual()?);
            root.AddVisual(&tiled, false, none)?;
            root.AddVisual(&floating, true, &tiled)?;
            root.AddVisual(&ui, true, &floating)?;
            target.SetRoot(&root)?;
            device.Commit()?;
            Rc::new(Self { device, _target: target, _root: root, tiled, floating, ui })
        };
        WINDOWS.with_borrow_mut(|windows| windows.insert(window as isize, composition.clone()));
        Ok(composition)
    }

    /// What nterm draws the window to, as wgpu takes it: an
    /// `IDCompositionVisual`.
    pub(crate) fn ui(&self) -> *mut std::ffi::c_void {
        self.ui.cast::<IDCompositionVisual>().map_or(std::ptr::null_mut(), |visual| visual.as_raw())
    }

    /// Have what was changed show.
    pub(crate) fn commit(&self) {
        unsafe {
            let _ = self.device.Commit();
        }
    }

    /// A place for a page, which shows nothing until a browser draws to it.
    pub(crate) fn page(self: &Rc<Self>) -> Result<PageVisual> {
        let visual = unsafe { self.device.CreateVisual()? };
        Ok(PageVisual { composition: self.clone(), visual, floating: Cell::new(None), at: Cell::new(None) })
    }
}

/// Where a page is drawn in its window.
pub(crate) struct PageVisual {
    composition: Rc<Composition>,
    visual: IDCompositionVisual2,
    /// Whether it is among the pages of floats, once it is among any.
    floating: Cell<Option<bool>>,
    at: Cell<Option<[i32; 2]>>,
}

impl PageVisual {
    /// What a browser is given to draw to.
    pub(crate) fn target(&self) -> &IDCompositionVisual2 {
        &self.visual
    }

    pub(crate) fn commit(&self) {
        self.composition.commit();
    }

    /// Put the page's corner `at` pixels from the window's, among the
    /// pages of floats or under them.
    pub(crate) fn place(&self, at: [i32; 2], floating: bool) {
        let mut changed = false;
        unsafe {
            if self.floating.get() != Some(floating) {
                self.leave();
                let among = if floating { &self.composition.floating } else { &self.composition.tiled };
                let _ = among.AddVisual(&self.visual, true, None::<&IDCompositionVisual>);
                self.floating.set(Some(floating));
                changed = true;
            }
            if self.at.get() != Some(at) {
                let _ = self.visual.SetOffsetX2(at[0] as f32);
                let _ = self.visual.SetOffsetY2(at[1] as f32);
                self.at.set(Some(at));
                changed = true;
            }
        }
        if changed {
            self.commit();
        }
    }

    fn leave(&self) {
        let among = match self.floating.take() {
            Some(true) => &self.composition.floating,
            Some(false) => &self.composition.tiled,
            None => return,
        };
        unsafe {
            let _ = among.RemoveVisual(&self.visual);
        }
    }
}

impl Drop for PageVisual {
    fn drop(&mut self) {
        self.leave();
        self.commit();
    }
}
