//! What a web pane shows on Windows: its page, drawn by a WebView2 under
//! what nterm draws of the window.
//!
//! The page is a bundle of files held in memory, which the pane's daemon
//! sent: see `nterm_session::web`. Every request the browser
//! makes comes here first: one for a file of the bundle is answered with
//! it, and any other is refused, so the page reaches nothing but itself.
//! The page has an origin of its own that it shares with no other page
//! and no storage, cannot open windows, start downloads or be granted a
//! permission, and has no way to call into nterm.
//!
//! The page has no window of its own: Windows composes it under the image
//! nterm draws, which is left clear where the page is, so whatever nterm
//! draws there is over the page. See `crate::composition`. The mouse is
//! the nterm window's, which passes on to the page what is the page's; the
//! keyboard is the page's own while it has it.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use nterm_session::web::Bundle;

use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{
    AcceleratorKeyPressedEventHandler, AddScriptToExecuteOnDocumentCreatedCompletedHandler,
    CoreWebView2EnvironmentOptions, CreateCoreWebView2CompositionControllerCompletedHandler,
    CreateCoreWebView2EnvironmentCompletedHandler, CursorChangedEventHandler,
    DownloadStartingEventHandler, FocusChangedEventHandler, LaunchingExternalUriSchemeEventHandler,
    NavigationStartingEventHandler, NewWindowRequestedEventHandler, PermissionRequestedEventHandler,
    ProcessFailedEventHandler, WebResourceRequestedEventHandler, take_pwstr,
};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetFocus, GetKeyState, SetFocus, VK_CONTROL, VK_MENU, VK_RMENU, VK_SHIFT};
use windows::Win32::UI::Shell::SHCreateMemStream;
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_KEYDOWN, WM_SYSKEYDOWN};
use windows::core::{HSTRING, Interface, PCWSTR, PWSTR};

/// What the browser is started with, so that it has no network of its
/// own to fall back on if a request were ever to get past
/// `WebResourceRequested`: no name resolves, the proxy for every address
/// is one that is not there, and WebRTC, which asks no proxy, sends
/// nothing that does not go through one.
const BROWSER_ARGUMENTS: &str = concat!(
    "--host-resolver-rules=\"MAP * ~NOTFOUND\" ",
    "--proxy-server=\"http://127.0.0.1:1\" ",
    "--proxy-bypass-list=\"<-loopback>\" ",
    "--force-webrtc-ip-handling-policy=disable_non_proxied_udp ",
    "--disable-background-networking ",
    "--disable-component-update ",
    "--no-pings",
);

/// Sent with every file of a bundle. `sandbox` without `allow-same-origin`
/// gives the page an origin that is no other page's and has no storage;
/// the rest names the only places it may load from, which are itself.
const CONTENT_SECURITY_POLICY: &str = concat!(
    "sandbox allow-scripts; ",
    "default-src 'self' 'unsafe-inline' 'unsafe-eval' data: blob:; ",
    "connect-src 'self' data: blob:; ",
    "frame-src 'self' data: blob:; ",
    "object-src 'none'; base-uri 'self'; form-action 'none'; ",
    "webrtc 'block'",
);

/// Run in every document of a page, and of its frames, before any script
/// of the page's own. No request is made for a WebRTC or WebTransport
/// connection, so `WebResourceRequested` never hears of one, and the
/// policy above does not stop WebRTC: what makes them is taken away.
const FIRST_SCRIPT: &str = "for (const name of Object.getOwnPropertyNames(globalThis)) \
    if (/^(webkit)?RTC|^WebTransport/.test(name)) delete globalThis[name];";

/// How long nterm keeps the keyboard after the page gave it a key of
/// nterm's, whatever pane the keys go to: the key is acted on a frame
/// later, and may open what takes the keys.
const YIELDED: Duration = Duration::from_millis(400);

/// Where a page is in its window, in pixels from the window's corner:
/// left, top, right, bottom.
pub(crate) type Place = [i32; 4];

/// What the mouse does over a page, for the page to be told.
pub(crate) enum Mouse {
    Move,
    /// A button goes down, for the `clicks`th time in a row, or up.
    Button { button: egui::PointerButton, pressed: bool, clicks: u32 },
    /// The wheel turns by so many notches: up, or to the right.
    Wheel { notches: f32, sideways: bool },
    /// The mouse is over the page no more.
    Leave,
}

pub(crate) struct WebPane {
    state: Rc<State>,
}

struct State {
    /// The nterm window, which the page is drawn in.
    parent: HWND,
    /// Where the page's files are, as the page sees it: a host that is no
    /// machine's. Each page has its own.
    origin: String,
    bundle: RefCell<Bundle>,
    /// The page has been loaded once: other files in its place are loaded
    /// as they come. Before, they are what is loaded first.
    loaded: Cell<bool>,
    ctx: egui::Context,
    /// Where Windows composes what the browser draws of the page.
    visual: crate::composition::PageVisual,
    controller: RefCell<Option<ICoreWebView2Controller>>,
    /// The same, as what is told of the mouse.
    composed: RefCell<Option<ICoreWebView2CompositionController>>,
    /// Where the page is to show once the browser is ready: none while
    /// it is to be hidden.
    wanted: Cell<Option<Place>>,
    /// Where it is, and whether it shows.
    placed: Cell<Option<Place>>,
    visible: Cell<bool>,
    /// The pointer the page asks for where the mouse is, as Windows
    /// numbers its own: none for one of the page's making.
    cursor: Cell<u32>,
    /// Whether the page has the keyboard, and not nterm.
    focused: Cell<bool>,
    /// When the page last gave nterm a key that is nterm's, and with it
    /// the keyboard: it is not given back at once.
    yielded: Cell<Option<Instant>>,
    /// What went wrong, once something has: the pane is then of no use.
    failed: RefCell<Option<String>>,
}

/// Counts the pages of this process, so that each has an origin of its own.
static PAGES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

impl WebPane {
    /// Start a browser for `bundle` that draws under the window `parent`. It
    /// shows nothing until `place` says where; what goes wrong while it
    /// starts is in `failed`.
    pub(crate) fn open(parent: *mut std::ffi::c_void, bundle: Bundle, ctx: &egui::Context) -> Result<Self, String> {
        if parent.is_null() {
            return Err("the window has no native handle".into());
        }
        let composition = crate::composition::of(parent).ok_or("this window is not composed, and shows no page")?;
        let visual = composition.page().map_err(|error| format!("the window has no place for the page: {error}"))?;
        let page = PAGES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let state = Rc::new(State {
            parent: HWND(parent),
            origin: format!("https://nterm-page-{}-{page}.invalid", std::process::id()),
            bundle: RefCell::new(bundle),
            loaded: Cell::new(false),
            ctx: ctx.clone(),
            visual,
            controller: RefCell::new(None),
            composed: RefCell::new(None),
            wanted: Cell::new(None),
            placed: Cell::new(None),
            visible: Cell::new(false),
            cursor: Cell::new(0),
            focused: Cell::new(false),
            yielded: Cell::new(None),
            failed: RefCell::new(None),
        });
        let folder = std::env::var_os("LOCALAPPDATA")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
            .join("nterm")
            .join("webview");
        let options = CoreWebView2EnvironmentOptions::default();
        unsafe {
            options.set_additional_browser_arguments(BROWSER_ARGUMENTS.to_owned());
            // No sign-in with the Windows account, which is the default.
            options.set_allow_single_sign_on_using_os_primary_account(false);
        }
        let options: ICoreWebView2EnvironmentOptions = options.into();
        let weak = Rc::downgrade(&state);
        let made = CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(move |result, environment| {
            let Some(state) = weak.upgrade() else { return Ok(()) };
            let started = result.and_then(|()| {
                let environment = environment.ok_or_else(windows::core::Error::empty)?;
                State::start_controller(&state, environment)
            });
            if let Err(error) = started {
                state.fail(format!("the browser could not be started: {error}"));
            }
            Ok(())
        }));
        unsafe {
            CreateCoreWebView2EnvironmentWithOptions(
                PCWSTR::null(),
                &HSTRING::from(folder.as_os_str()),
                &options,
                &made,
            )
        }
        .map_err(|error| format!("WebView2 is not available: {error}"))?;
        Ok(Self { state })
    }

    /// What went wrong, if the pane is of no use any more.
    pub(crate) fn failed(&self) -> Option<String> {
        self.state.failed.borrow().clone()
    }

    /// Whether the page has the keyboard.
    pub(crate) fn focused(&self) -> bool {
        self.state.focused.get()
    }

    /// Show `bundle` in place of the files the page has.
    pub(crate) fn load(&mut self, bundle: Bundle) {
        let state = &self.state;
        *state.bundle.borrow_mut() = bundle;
        if !state.loaded.get() {
            return;
        }
        let Some(controller) = state.controller.borrow().clone() else { return };
        let loaded = unsafe {
            controller.CoreWebView2().and_then(|view| view.Navigate(&HSTRING::from(format!("{}/index.html", state.origin))))
        };
        if let Err(error) = loaded {
            state.fail(format!("the page could not be loaded: {error}"));
        }
    }

    /// Give the page the keyboard, if nterm's window has it and the page
    /// shows: the pane it is in is the one the keys go to. Not just after
    /// the page gave nterm a key of nterm's, which nterm has yet to act
    /// on. Called every frame that is so.
    pub(crate) fn take_focus(&self) {
        let state = &self.state;
        if state.focused.get() || !state.visible.get() || state.yielded.get().is_some_and(|at| at.elapsed() < YIELDED) {
            return;
        }
        let Some(controller) = state.controller.borrow().clone() else { return };
        unsafe {
            if GetFocus() != state.parent {
                return;
            }
            let _ = controller.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC);
        }
    }

    /// Give the keyboard back to nterm.
    pub(crate) fn release_focus(&self) {
        if self.state.focused.get() {
            unsafe {
                let _ = SetFocus(Some(self.state.parent));
            }
        }
    }

    /// Say where the page is this frame, and whether it is a float's;
    /// called every frame. With no place, the pane it is in is not on
    /// screen, and the page is hidden. True once the page is there to
    /// show through what nterm leaves clear.
    pub(crate) fn place(&mut self, place: Option<Place>, floating: bool) -> bool {
        let state = &self.state;
        state.wanted.set(place);
        let Some(controller) = state.controller.borrow().clone() else { return false };
        match place {
            Some(place) => state.show(&controller, place, floating),
            None => state.hide(&controller),
        }
        place.is_some()
    }

    /// Tell the page what the mouse does, `at` pixels from the window's
    /// corner, with `buttons` held and `modifiers`.
    pub(crate) fn mouse(&self, mouse: Mouse, at: [i32; 2], buttons: [bool; 3], modifiers: egui::Modifiers) {
        let state = &self.state;
        let (Some(composed), Some([left, top, ..])) = (state.composed.borrow().clone(), state.placed.get()) else { return };
        use egui::PointerButton::{Middle, Primary, Secondary};
        let (kind, data) = match mouse {
            Mouse::Move => (COREWEBVIEW2_MOUSE_EVENT_KIND_MOVE, 0),
            Mouse::Leave => (COREWEBVIEW2_MOUSE_EVENT_KIND_LEAVE, 0),
            Mouse::Wheel { notches, sideways } => {
                let kind = if sideways { COREWEBVIEW2_MOUSE_EVENT_KIND_HORIZONTAL_WHEEL } else { COREWEBVIEW2_MOUSE_EVENT_KIND_WHEEL };
                (kind, ((notches * 120.0).round() as i32) as u32)
            }
            Mouse::Button { button, pressed, clicks } => {
                let again = pressed && clicks % 2 == 0;
                let kind = match (button, pressed, again) {
                    (Primary, true, false) => COREWEBVIEW2_MOUSE_EVENT_KIND_LEFT_BUTTON_DOWN,
                    (Primary, true, true) => COREWEBVIEW2_MOUSE_EVENT_KIND_LEFT_BUTTON_DOUBLE_CLICK,
                    (Primary, false, _) => COREWEBVIEW2_MOUSE_EVENT_KIND_LEFT_BUTTON_UP,
                    (Secondary, true, false) => COREWEBVIEW2_MOUSE_EVENT_KIND_RIGHT_BUTTON_DOWN,
                    (Secondary, true, true) => COREWEBVIEW2_MOUSE_EVENT_KIND_RIGHT_BUTTON_DOUBLE_CLICK,
                    (Secondary, false, _) => COREWEBVIEW2_MOUSE_EVENT_KIND_RIGHT_BUTTON_UP,
                    (Middle, true, false) => COREWEBVIEW2_MOUSE_EVENT_KIND_MIDDLE_BUTTON_DOWN,
                    (Middle, true, true) => COREWEBVIEW2_MOUSE_EVENT_KIND_MIDDLE_BUTTON_DOUBLE_CLICK,
                    (Middle, false, _) => COREWEBVIEW2_MOUSE_EVENT_KIND_MIDDLE_BUTTON_UP,
                    // The buttons at the side go back and forward, and a
                    // page stays where it is.
                    _ => return,
                };
                (kind, 0)
            }
        };
        let mut keys = COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS_NONE;
        let held = [
            (buttons[0], COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS_LEFT_BUTTON),
            (buttons[1], COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS_RIGHT_BUTTON),
            (buttons[2], COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS_MIDDLE_BUTTON),
            (modifiers.shift, COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS_SHIFT),
            (modifiers.ctrl, COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS_CONTROL),
        ];
        for (_, key) in held.iter().filter(|(held, _)| *held) {
            keys.0 |= key.0;
        }
        // A leave is told with nothing else.
        let (keys, point) = match kind {
            COREWEBVIEW2_MOUSE_EVENT_KIND_LEAVE => (COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS_NONE, POINT::default()),
            _ => (keys, POINT { x: at[0] - left, y: at[1] - top }),
        };
        unsafe {
            let _ = composed.SendMouseInput(kind, keys, data, point);
        }
    }

    /// The pointer the page asks for where the mouse is.
    pub(crate) fn cursor(&self) -> egui::CursorIcon {
        use egui::CursorIcon::*;
        // As Windows numbers its pointers: IDC_ARROW and the rest.
        match self.state.cursor.get() {
            32513 => Text,
            32514 => Wait,
            32515 => Crosshair,
            32642 => ResizeNwSe,
            32643 => ResizeNeSw,
            32644 => ResizeHorizontal,
            32645 => ResizeVertical,
            32646 => Move,
            32648 => NotAllowed,
            32649 => PointingHand,
            32650 => Progress,
            32651 => Help,
            _ => Default,
        }
    }
}

impl Drop for WebPane {
    fn drop(&mut self) {
        self.release_focus();
        if let Some(controller) = self.state.controller.borrow_mut().take() {
            unsafe {
                let _ = controller.Close();
            }
        }
    }
}

impl State {
    fn fail(&self, message: String) {
        *self.failed.borrow_mut() = Some(message);
        crate::app::wake(&self.ctx);
    }

    fn show(&self, controller: &ICoreWebView2Controller, place: Place, floating: bool) {
        let [left, top, right, bottom] = place;
        self.visual.place([left, top], floating);
        unsafe {
            if self.placed.get() != Some(place) {
                let _ = controller.SetBounds(RECT { left, top, right, bottom });
                self.placed.set(Some(place));
            }
            if !self.visible.get() {
                let _ = controller.SetIsVisible(true);
                self.visible.set(true);
            }
        }
    }

    fn hide(&self, controller: &ICoreWebView2Controller) {
        if !self.visible.get() {
            return;
        }
        unsafe {
            // A page that is hidden while it has the keyboard leaves it
            // with nothing.
            if self.focused.get() {
                let _ = SetFocus(Some(self.parent));
            }
            let _ = controller.SetIsVisible(false);
        }
        self.visible.set(false);
    }

    /// Make the page's window in the browser `environment` started, which
    /// answers later: see `started`.
    fn start_controller(state: &Rc<Self>, environment: ICoreWebView2Environment) -> windows::core::Result<()> {
        let weak = Rc::downgrade(state);
        let serves = environment.clone();
        let made = CreateCoreWebView2CompositionControllerCompletedHandler::create(Box::new(move |result, controller| {
            let Some(state) = weak.upgrade() else { return Ok(()) };
            let started = result.and_then(|()| {
                let controller = controller.ok_or_else(windows::core::Error::empty)?;
                State::started(&state, &serves, controller)
            });
            if let Err(error) = started {
                state.fail(format!("the page could not be shown: {error}"));
            }
            Ok(())
        }));
        unsafe {
            // A profile that keeps nothing once the page is gone.
            let options = environment.cast::<ICoreWebView2Environment10>()?.CreateCoreWebView2ControllerOptions()?;
            options.SetIsInPrivateModeEnabled(true)?;
            environment
                .cast::<ICoreWebView2Environment10>()?
                .CreateCoreWebView2CompositionControllerWithOptions(state.parent, &options, &made)
        }
    }

    /// The page's window is made: say what the page may not do, answer its
    /// requests, and load it.
    fn started(
        state: &Rc<Self>,
        environment: &ICoreWebView2Environment,
        composed: ICoreWebView2CompositionController,
    ) -> windows::core::Result<()> {
        let controller = composed.cast::<ICoreWebView2Controller>()?;
        let devtools = std::env::var_os("NTERM_WEB_DEVTOOLS").is_some();
        let mut token = 0i64;
        unsafe {
            controller.SetIsVisible(false)?;
            // What the browser draws of the page goes where Windows
            // composes it under what nterm draws.
            composed.SetRootVisualTarget(state.visual.target())?;
            state.visual.commit();
            let weak = Rc::downgrade(state);
            let pointing = CursorChangedEventHandler::create(Box::new(move |composed, _| {
                let (Some(state), Some(composed)) = (weak.upgrade(), composed) else { return Ok(()) };
                let mut cursor = 0u32;
                composed.SystemCursorId(&mut cursor)?;
                state.cursor.set(cursor);
                crate::app::wake(&state.ctx);
                Ok(())
            }));
            composed.add_CursorChanged(&pointing, &mut token)?;
            let view = controller.CoreWebView2()?;
            let settings = view.Settings()?;
            settings.SetAreHostObjectsAllowed(false)?;
            settings.SetIsWebMessageEnabled(false)?;
            settings.SetAreDefaultScriptDialogsEnabled(false)?;
            settings.SetIsStatusBarEnabled(false)?;
            settings.SetIsBuiltInErrorPageEnabled(false)?;
            settings.SetAreDevToolsEnabled(devtools)?;
            settings.SetAreDefaultContextMenusEnabled(devtools)?;
            // What the page must do without is not worth failing for on a
            // browser too old to be told.
            if let Ok(settings) = settings.cast::<ICoreWebView2Settings3>() {
                // Print, find, reload, the browser's own zoom keys.
                settings.SetAreBrowserAcceleratorKeysEnabled(devtools)?;
            }
            if let Ok(settings) = settings.cast::<ICoreWebView2Settings4>() {
                settings.SetIsPasswordAutosaveEnabled(false)?;
                settings.SetIsGeneralAutofillEnabled(false)?;
            }
            if let Ok(settings) = settings.cast::<ICoreWebView2Settings6>() {
                settings.SetIsSwipeNavigationEnabled(false)?;
            }
            if let Ok(settings) = settings.cast::<ICoreWebView2Settings8>() {
                // SmartScreen asks a server about each page.
                settings.SetIsReputationCheckingRequired(false)?;
            }
            if let Ok(controller) = controller.cast::<ICoreWebView2Controller2>() {
                let [r, g, b, _] = crate::colors::palette().background.to_array();
                controller.SetDefaultBackgroundColor(COREWEBVIEW2_COLOR { A: 255, R: r, G: g, B: b })?;
            }

            // Every request, of the page and of its frames and workers.
            match view.cast::<ICoreWebView2_22>() {
                Ok(view) => view.AddWebResourceRequestedFilterWithRequestSourceKinds(
                    &HSTRING::from("*"),
                    COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
                    COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL,
                )?,
                Err(_) => view.AddWebResourceRequestedFilter(&HSTRING::from("*"), COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL)?,
            }
            let (weak, serves) = (Rc::downgrade(state), environment.clone());
            let requested = WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
                let (Some(state), Some(args)) = (weak.upgrade(), args) else { return Ok(()) };
                let mut uri = PWSTR::null();
                args.Request()?.Uri(&mut uri)?;
                let uri = take_pwstr(uri);
                args.SetResponse(&state.answer(&serves, &uri)?)
            }));
            view.add_WebResourceRequested(&requested, &mut token)?;

            // The page stays on its own files: no other page in its place
            // or in a frame of it, no other window, nothing handed to
            // another program, nothing saved, nothing granted.
            let weak = Rc::downgrade(state);
            let navigating = NavigationStartingEventHandler::create(Box::new(move |_, args| {
                let (Some(state), Some(args)) = (weak.upgrade(), args) else { return Ok(()) };
                let mut uri = PWSTR::null();
                args.Uri(&mut uri)?;
                let uri = take_pwstr(uri);
                if !state.own(&uri) && !["about:blank", "about:srcdoc"].contains(&uri.as_str()) {
                    args.SetCancel(true)?;
                }
                Ok(())
            }));
            view.add_NavigationStarting(&navigating, &mut token)?;
            view.add_FrameNavigationStarting(&navigating, &mut token)?;
            let opening = NewWindowRequestedEventHandler::create(Box::new(move |_, args| {
                args.map_or(Ok(()), |args| args.SetHandled(true))
            }));
            view.add_NewWindowRequested(&opening, &mut token)?;
            let asking = PermissionRequestedEventHandler::create(Box::new(|_, args| {
                args.map_or(Ok(()), |args| args.SetState(COREWEBVIEW2_PERMISSION_STATE_DENY))
            }));
            view.add_PermissionRequested(&asking, &mut token)?;
            if let Ok(view) = view.cast::<ICoreWebView2_4>() {
                let saving = DownloadStartingEventHandler::create(Box::new(|_, args| {
                    args.map_or(Ok(()), |args| args.SetCancel(true))
                }));
                view.add_DownloadStarting(&saving, &mut token)?;
            }
            if let Ok(view) = view.cast::<ICoreWebView2_18>() {
                let launching = LaunchingExternalUriSchemeEventHandler::create(Box::new(|_, args| {
                    args.map_or(Ok(()), |args| args.SetCancel(true))
                }));
                view.add_LaunchingExternalUriScheme(&launching, &mut token)?;
            }
            let weak = Rc::downgrade(state);
            let gone = ProcessFailedEventHandler::create(Box::new(move |_, _| {
                if let Some(state) = weak.upgrade() {
                    state.fail("the browser showing the page ended".into());
                }
                Ok(())
            }));
            view.add_ProcessFailed(&gone, &mut token)?;

            // Who has the keyboard, and the keys that are nterm's though
            // the page has it.
            for has in [true, false] {
                let weak = Rc::downgrade(state);
                let changed = FocusChangedEventHandler::create(Box::new(move |_, _| {
                    if let Some(state) = weak.upgrade() {
                        state.focused.set(has);
                        crate::app::wake(&state.ctx);
                    }
                    Ok(())
                }));
                if has {
                    controller.add_GotFocus(&changed, &mut token)?;
                } else {
                    controller.add_LostFocus(&changed, &mut token)?;
                }
            }
            let (parent, weak) = (state.parent, Rc::downgrade(state));
            let pressed = AcceleratorKeyPressedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let mut kind = COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN;
                let (mut key, mut lparam) = (0u32, 0i32);
                args.KeyEventKind(&mut kind)?;
                args.VirtualKey(&mut key)?;
                args.KeyEventLParam(&mut lparam)?;
                let system = kind == COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN;
                if (kind == COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN || system) && is_nterms(key) {
                    // nterm has the keyboard from here on, and the key
                    // that said so is its first.
                    args.SetHandled(true)?;
                    if let Some(state) = weak.upgrade() {
                        state.yielded.set(Some(Instant::now()));
                    }
                    let _ = SetFocus(Some(parent));
                    let message = if system { WM_SYSKEYDOWN } else { WM_KEYDOWN };
                    let _ = PostMessageW(Some(parent), message, WPARAM(key as usize), LPARAM(lparam as isize));
                }
                Ok(())
            }));
            controller.add_AcceleratorKeyPressed(&pressed, &mut token)?;

            // The page is loaded once the script every document of it
            // starts with is in place.
            let (weak, loads) = (Rc::downgrade(state), view.clone());
            let ready = AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(move |result, _| {
                let Some(state) = weak.upgrade() else { return Ok(()) };
                let loaded = result
                    .and_then(|()| loads.Navigate(&HSTRING::from(format!("{}/index.html", state.origin))));
                state.loaded.set(loaded.is_ok());
                if let Err(error) = loaded {
                    state.fail(format!("the page could not be loaded: {error}"));
                }
                Ok(())
            }));
            view.AddScriptToExecuteOnDocumentCreated(&HSTRING::from(FIRST_SCRIPT), &ready)?;
        }
        *state.controller.borrow_mut() = Some(controller);
        *state.composed.borrow_mut() = Some(composed);
        crate::app::wake(&state.ctx);
        Ok(())
    }

    /// Whether `uri` is one of the page's own files.
    fn own(&self, uri: &str) -> bool {
        uri.strip_prefix(self.origin.as_str()).is_some_and(|path| path.is_empty() || path.starts_with('/'))
    }

    /// The answer to a request for `uri`: the file of the bundle it names,
    /// or a refusal. No request is passed on.
    fn answer(
        &self,
        environment: &ICoreWebView2Environment,
        uri: &str,
    ) -> windows::core::Result<ICoreWebView2WebResourceResponse> {
        let path = uri.strip_prefix(self.origin.as_str()).filter(|path| path.is_empty() || path.starts_with('/'));
        let bundle = self.bundle.borrow();
        let (status, reason, body, kind): (i32, &str, &[u8], &str) = match path.map(|path| bundle.file(path)) {
            Some(Some((bytes, kind))) => (200, "OK", bytes, kind),
            Some(None) => (404, "Not Found", b"not in the bundle", "text/plain"),
            None => (403, "Forbidden", b"a web pane reaches nothing but its own files", "text/plain"),
        };
        let headers = format!(
            "Content-Type: {kind}\nContent-Security-Policy: {CONTENT_SECURITY_POLICY}\n\
             Access-Control-Allow-Origin: *\nCache-Control: no-store\nX-Content-Type-Options: nosniff"
        );
        unsafe {
            let stream = SHCreateMemStream(Some(body));
            environment.CreateWebResourceResponse(
                stream.as_ref(),
                status,
                &HSTRING::from(reason),
                &HSTRING::from(headers),
            )
        }
    }
}

/// Whether a key pressed while the page has the keyboard is nterm's: one
/// with Ctrl or Alt held, which is how nterm's keys are bound, other than
/// those a page edits text with. Arrows, Escape, Tab and the like stay
/// with the page.
fn is_nterms(key: u32) -> bool {
    let held = |key: windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY| unsafe { GetKeyState(key.0.into()) < 0 };
    let (ctrl, alt, shift) = (held(VK_CONTROL), held(VK_MENU), held(VK_SHIFT));
    // The modifiers themselves, as they go down.
    if matches!(key, 0x10..=0x12 | 0x5B | 0x5C | 0xA0..=0xA5) {
        return false;
    }
    // AltGr is both, and types a character.
    if ctrl && alt && held(VK_RMENU) {
        return false;
    }
    let edits = ctrl && !alt && !shift && matches!(u8::try_from(key).unwrap_or(0), b'A' | b'C' | b'V' | b'X' | b'Z' | b'Y');
    (ctrl || alt) && !edits
}

