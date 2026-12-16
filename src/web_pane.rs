//! A spike: a web page shown over a pane, in a WebView2 that is a child
//! window of the nterm window.
//!
//! The page is a bundle of files held in memory. Every request the browser
//! makes comes here first: one for a file of the bundle is answered with
//! it, and any other is refused, so the page reaches nothing but itself.
//! The page has an origin of its own that it shares with no other page
//! and no storage, cannot open windows, start downloads or be granted a
//! permission, and has no way to call into nterm.
//!
//! A child window is drawn by Windows over whatever nterm draws, so nterm
//! cannot draw over the page. While something of nterm's is to show over
//! it, the page is hidden and a picture of it, taken as it is hidden,
//! stands in for it: see `WebPane::place`.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{
    AcceleratorKeyPressedEventHandler, AddScriptToExecuteOnDocumentCreatedCompletedHandler,
    CapturePreviewCompletedHandler, CoreWebView2EnvironmentOptions,
    CreateCoreWebView2ControllerCompletedHandler, CreateCoreWebView2EnvironmentCompletedHandler,
    DownloadStartingEventHandler, FocusChangedEventHandler, LaunchingExternalUriSchemeEventHandler,
    NavigationStartingEventHandler, NewWindowRequestedEventHandler, PermissionRequestedEventHandler,
    ProcessFailedEventHandler, WebResourceRequestedEventHandler, take_pwstr,
};
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::System::Com::{IStream, STATFLAG_NONAME, STATSTG, STREAM_SEEK_SET};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, SetFocus, VK_CONTROL, VK_MENU, VK_RMENU, VK_SHIFT};
use windows::Win32::UI::Shell::SHCreateMemStream;
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_KEYDOWN, WM_SYSKEYDOWN};
use windows::core::{HSTRING, Interface, PCWSTR, PWSTR};

/// No bundle is larger than this, all its files together.
const LARGEST_BUNDLE: u64 = 32 << 20;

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

/// The files of a page, by their path from its folder, with `/` between
/// folders.
pub(crate) struct Bundle {
    files: HashMap<String, Vec<u8>>,
}

impl Bundle {
    /// The page the spike shows when it is given none: it tries what a
    /// page should not be able to do and says what came of it.
    pub(crate) fn demo() -> Self {
        let files: [(&str, &[u8]); 6] = [
            ("index.html", include_bytes!("web_pane/demo/index.html")),
            ("style.css", include_bytes!("web_pane/demo/style.css")),
            ("app.js", include_bytes!("web_pane/demo/app.js")),
            ("mod.js", include_bytes!("web_pane/demo/mod.js")),
            ("lib/said.js", include_bytes!("web_pane/demo/lib/said.js")),
            ("data.json", include_bytes!("web_pane/demo/data.json")),
        ];
        Self { files: files.into_iter().map(|(path, bytes)| (path.to_owned(), bytes.to_vec())).collect() }
    }

    /// Every file under `folder`, which has an `index.html`.
    pub(crate) fn read(folder: &std::path::Path) -> Result<Self, String> {
        let mut files = HashMap::new();
        let mut size = 0u64;
        let mut folders = vec![(folder.to_owned(), String::new())];
        while let Some((at, prefix)) = folders.pop() {
            let entries = std::fs::read_dir(&at).map_err(|error| format!("{}: {error}", at.display()))?;
            for entry in entries {
                let entry = entry.map_err(|error| format!("{}: {error}", at.display()))?;
                let Ok(name) = entry.file_name().into_string() else { continue };
                let kind = entry.file_type().map_err(|error| format!("{name}: {error}"))?;
                let path = format!("{prefix}{name}");
                if kind.is_dir() {
                    folders.push((entry.path(), format!("{path}/")));
                } else if kind.is_file() {
                    let bytes = std::fs::read(entry.path()).map_err(|error| format!("{path}: {error}"))?;
                    size += bytes.len() as u64;
                    if size > LARGEST_BUNDLE {
                        return Err(format!("{} holds more than {} MiB", folder.display(), LARGEST_BUNDLE >> 20));
                    }
                    files.insert(path, bytes);
                }
            }
        }
        if !files.contains_key("index.html") {
            return Err(format!("{} has no index.html", folder.display()));
        }
        Ok(Self { files })
    }

    /// The file a URL's path names, and what kind of file it is.
    fn file(&self, path: &str) -> Option<(&[u8], &'static str)> {
        let path = path.split(['?', '#']).next().unwrap_or("");
        let path = unescaped(path.trim_start_matches('/'));
        let path = if path.is_empty() || path.ends_with('/') { format!("{path}index.html") } else { path };
        let bytes = self.files.get(&path)?;
        let kind = match path.rsplit('.').next().unwrap_or("").to_ascii_lowercase().as_str() {
            "html" | "htm" => "text/html; charset=utf-8",
            "css" => "text/css; charset=utf-8",
            "js" | "mjs" => "text/javascript; charset=utf-8",
            "json" | "map" => "application/json",
            "svg" => "image/svg+xml",
            "png" => "image/png",
            "jpg" | "jpeg" => "image/jpeg",
            "gif" => "image/gif",
            "webp" => "image/webp",
            "ico" => "image/x-icon",
            "woff" => "font/woff",
            "woff2" => "font/woff2",
            "ttf" => "font/ttf",
            "wasm" => "application/wasm",
            "txt" | "md" => "text/plain; charset=utf-8",
            _ => "application/octet-stream",
        };
        Some((bytes, kind))
    }
}

/// `path` with what a URL escaped put back.
fn unescaped(path: &str) -> String {
    let mut bytes = Vec::with_capacity(path.len());
    let mut rest = path.as_bytes();
    while let [first, after @ ..] = rest {
        let escaped = (*first == b'%')
            .then(|| after.get(..2))
            .flatten()
            .and_then(|hex| u8::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok());
        match escaped {
            Some(byte) => {
                bytes.push(byte);
                rest = &after[2..];
            }
            None => {
                bytes.push(*first);
                rest = after;
            }
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Where a page is in its window, in pixels from the window's corner:
/// left, top, right, bottom.
pub(crate) type Place = [i32; 4];

/// What is at a web pane's place this frame, for the window to draw.
pub(crate) enum Shown {
    /// The page itself, which Windows draws.
    Live,
    /// A picture of the page as it was when it was hidden.
    Picture(egui::TextureId),
    /// Nothing yet: the browser is starting, or there is no picture.
    Nothing,
}

pub(crate) struct WebPane {
    state: Rc<State>,
    /// The picture last taken, as a texture, and which picture it is.
    texture: Option<(u64, egui::TextureHandle)>,
}

struct State {
    /// The nterm window, which the page's window is a child of.
    parent: HWND,
    /// Where the page's files are, as the page sees it: a host that is no
    /// machine's. Each page has its own.
    origin: String,
    bundle: Bundle,
    ctx: egui::Context,
    controller: RefCell<Option<ICoreWebView2Controller>>,
    /// Where the page is to show once the browser is ready, or as soon
    /// as it is uncovered: none while it is to be hidden.
    wanted: Cell<Option<Place>>,
    /// Where its window is, and whether it shows.
    placed: Cell<Option<Place>>,
    visible: Cell<bool>,
    /// A picture is being taken, after which the page is hidden unless
    /// it is wanted again by then.
    picturing: Cell<bool>,
    /// The last picture, as a PNG, and how many have been taken.
    picture: RefCell<Option<Vec<u8>>>,
    pictures: Cell<u64>,
    /// Whether the page has the keyboard, and not nterm.
    focused: Cell<bool>,
    /// What went wrong, once something has: the pane is then of no use.
    failed: RefCell<Option<String>>,
    /// How many requests for something outside the bundle were refused.
    refused: Cell<u64>,
}

/// Counts the pages of this process, so that each has an origin of its own.
static PAGES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

impl WebPane {
    /// Start a browser for `bundle` as a child of the window `parent`. It
    /// shows nothing until `place` says where; what goes wrong while it
    /// starts is in `failed`.
    pub(crate) fn open(parent: *mut std::ffi::c_void, bundle: Bundle, ctx: &egui::Context) -> Result<Self, String> {
        if parent.is_null() {
            return Err("the window has no native handle".into());
        }
        let page = PAGES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let state = Rc::new(State {
            parent: HWND(parent),
            origin: format!("https://nterm-page-{}-{page}.invalid", std::process::id()),
            bundle,
            ctx: ctx.clone(),
            controller: RefCell::new(None),
            wanted: Cell::new(None),
            placed: Cell::new(None),
            visible: Cell::new(false),
            picturing: Cell::new(false),
            picture: RefCell::new(None),
            pictures: Cell::new(0),
            focused: Cell::new(false),
            failed: RefCell::new(None),
            refused: Cell::new(0),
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
        Ok(Self { state, texture: None })
    }

    /// What went wrong, if the pane is of no use any more.
    pub(crate) fn failed(&self) -> Option<String> {
        self.state.failed.borrow().clone()
    }

    /// Whether the page has the keyboard.
    pub(crate) fn focused(&self) -> bool {
        self.state.focused.get()
    }

    /// How many requests for something outside the bundle were refused.
    pub(crate) fn refused(&self) -> u64 {
        self.state.refused.get()
    }

    /// Give the keyboard back to nterm.
    pub(crate) fn release_focus(&self) {
        if self.state.focused.get() {
            unsafe {
                let _ = SetFocus(Some(self.state.parent));
            }
        }
    }

    /// Say where the page is this frame, and whether something of nterm's
    /// is to show over that place; called every frame. With no place, the
    /// pane it is over is not on screen, and the page is hidden.
    ///
    /// A page that is covered is not hidden at once: a picture of it is
    /// asked for first, and it is hidden when that arrives, a few
    /// milliseconds later. Until then it is still what shows.
    pub(crate) fn place(&mut self, place: Option<Place>, covered: bool) -> Shown {
        let state = &self.state;
        let live = place.filter(|_| !covered);
        state.wanted.set(live);
        let Some(controller) = state.controller.borrow().clone() else {
            return Shown::Nothing;
        };
        if let Some(live) = live {
            state.show(&controller, live);
            return Shown::Live;
        }
        if state.visible.get() {
            if place.is_some() {
                State::picture_then_hide(state, &controller);
                return Shown::Live;
            }
            state.hide(&controller);
        }
        if place.is_none() {
            return Shown::Nothing;
        }
        let taken = state.pictures.get();
        if self.texture.as_ref().is_none_or(|(of, _)| *of != taken) {
            let image = state.picture.borrow().as_deref().and_then(decoded);
            self.texture = image.map(|image| {
                (taken, state.ctx.load_texture("web-pane-picture", image, egui::TextureOptions::LINEAR))
            });
        }
        match &self.texture {
            Some((_, texture)) => Shown::Picture(texture.id()),
            None => Shown::Nothing,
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

    fn show(&self, controller: &ICoreWebView2Controller, place: Place) {
        unsafe {
            if self.placed.get() != Some(place) {
                let [left, top, right, bottom] = place;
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
            // A window that is hidden while it has the keyboard leaves it
            // with nothing.
            if self.focused.get() {
                let _ = SetFocus(Some(self.parent));
            }
            let _ = controller.SetIsVisible(false);
        }
        self.visible.set(false);
    }

    /// Take a picture of the page as it is, then hide it unless it is
    /// wanted again by then.
    fn picture_then_hide(state: &Rc<Self>, controller: &ICoreWebView2Controller) {
        if state.picturing.get() {
            return;
        }
        let taken = (|| unsafe {
            let view = controller.CoreWebView2()?;
            let stream = SHCreateMemStream(None).ok_or_else(windows::core::Error::empty)?;
            let weak = Rc::downgrade(state);
            let into = stream.clone();
            let done = CapturePreviewCompletedHandler::create(Box::new(move |result| {
                let Some(state) = weak.upgrade() else { return Ok(()) };
                state.picturing.set(false);
                if let Some(png) = result.ok().and_then(|()| contents(&into)) {
                    *state.picture.borrow_mut() = Some(png);
                    state.pictures.set(state.pictures.get() + 1);
                }
                if state.wanted.get().is_none()
                    && let Some(controller) = state.controller.borrow().clone()
                {
                    state.hide(&controller);
                }
                crate::app::wake(&state.ctx);
                Ok(())
            }));
            view.CapturePreview(COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG, &stream, &done)
        })();
        match taken {
            Ok(()) => state.picturing.set(true),
            // With no picture to wait for it is hidden now.
            Err(_) => state.hide(controller),
        }
    }

    /// Make the page's window in the browser `environment` started, which
    /// answers later: see `started`.
    fn start_controller(state: &Rc<Self>, environment: ICoreWebView2Environment) -> windows::core::Result<()> {
        let weak = Rc::downgrade(state);
        let serves = environment.clone();
        let made = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(move |result, controller| {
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
                .CreateCoreWebView2ControllerWithOptions(state.parent, &options, &made)
        }
    }

    /// The page's window is made: say what the page may not do, answer its
    /// requests, and load it.
    fn started(
        state: &Rc<Self>,
        environment: &ICoreWebView2Environment,
        controller: ICoreWebView2Controller,
    ) -> windows::core::Result<()> {
        let devtools = std::env::var_os("NTERM_WEB_SPIKE_DEVTOOLS").is_some();
        let mut token = 0i64;
        unsafe {
            controller.SetIsVisible(false)?;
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
                    state.refuse();
                    args.SetCancel(true)?;
                }
                Ok(())
            }));
            view.add_NavigationStarting(&navigating, &mut token)?;
            view.add_FrameNavigationStarting(&navigating, &mut token)?;
            let weak = Rc::downgrade(state);
            let opening = NewWindowRequestedEventHandler::create(Box::new(move |_, args| {
                if let Some(state) = weak.upgrade() {
                    state.refuse();
                }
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
            let parent = state.parent;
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
                if let Err(error) = loaded {
                    state.fail(format!("the page could not be loaded: {error}"));
                }
                Ok(())
            }));
            view.AddScriptToExecuteOnDocumentCreated(&HSTRING::from(FIRST_SCRIPT), &ready)?;
        }
        *state.controller.borrow_mut() = Some(controller.clone());
        if let Some(place) = state.wanted.get() {
            state.show(&controller, place);
        }
        crate::app::wake(&state.ctx);
        Ok(())
    }

    /// Whether `uri` is one of the page's own files.
    fn own(&self, uri: &str) -> bool {
        uri.strip_prefix(self.origin.as_str()).is_some_and(|path| path.is_empty() || path.starts_with('/'))
    }

    fn refuse(&self) {
        self.refused.set(self.refused.get() + 1);
    }

    /// The answer to a request for `uri`: the file of the bundle it names,
    /// or a refusal. No request is passed on.
    fn answer(
        &self,
        environment: &ICoreWebView2Environment,
        uri: &str,
    ) -> windows::core::Result<ICoreWebView2WebResourceResponse> {
        let path = uri.strip_prefix(self.origin.as_str()).filter(|path| path.is_empty() || path.starts_with('/'));
        let (status, reason, body, kind): (i32, &str, &[u8], &str) = match path.map(|path| self.bundle.file(path)) {
            Some(Some((bytes, kind))) => (200, "OK", bytes, kind),
            Some(None) => (404, "Not Found", b"not in the bundle", "text/plain"),
            None => {
                self.refuse();
                (403, "Forbidden", b"a web pane reaches nothing but its own files", "text/plain")
            }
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

/// Everything written to `stream`.
fn contents(stream: &IStream) -> Option<Vec<u8>> {
    unsafe {
        let mut stat = STATSTG::default();
        stream.Stat(&mut stat, STATFLAG_NONAME).ok()?;
        let size = usize::try_from(stat.cbSize).ok()?;
        stream.Seek(0, STREAM_SEEK_SET, None).ok()?;
        let mut bytes = vec![0u8; size];
        let mut read = 0u32;
        stream.Read(bytes.as_mut_ptr().cast(), u32::try_from(size).ok()?, Some(&mut read)).ok().ok()?;
        bytes.truncate(read as usize);
        Some(bytes)
    }
}

/// A PNG as a picture egui draws.
fn decoded(png: &[u8]) -> Option<egui::ColorImage> {
    let mut reader = png::Decoder::new(std::io::Cursor::new(png)).read_info().ok()?;
    let mut pixels = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut pixels).ok()?;
    pixels.truncate(info.buffer_size());
    let size = [info.width as usize, info.height as usize];
    match (info.color_type, info.bit_depth) {
        (png::ColorType::Rgba, png::BitDepth::Eight) => Some(egui::ColorImage::from_rgba_unmultiplied(size, &pixels)),
        (png::ColorType::Rgb, png::BitDepth::Eight) => Some(egui::ColorImage::from_rgb(size, &pixels)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::Bundle;

    #[test]
    fn a_url_path_names_a_file_of_the_bundle() {
        let bundle = Bundle::demo();
        let kind = |path| bundle.file(path).map(|(_, kind)| kind);
        assert_eq!(kind(""), Some("text/html; charset=utf-8"));
        assert_eq!(kind("/"), Some("text/html; charset=utf-8"));
        assert_eq!(kind("/index.html?x=1#top"), Some("text/html; charset=utf-8"));
        assert_eq!(kind("/lib/said.js"), Some("text/javascript; charset=utf-8"));
        assert_eq!(kind("/lib%2Fsaid.js"), Some("text/javascript; charset=utf-8"));
        // Nothing above the bundle is in it, however it is asked for.
        assert_eq!(kind("/../Cargo.toml"), None);
        assert_eq!(kind("/missing.js"), None);
    }
}
