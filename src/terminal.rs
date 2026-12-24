use crate::actions::AppAction;
use crate::app::UserEvent;
use crate::graphics as glow;
use ghostty_app::GhosttyApp;

mod empty;
pub(crate) mod floating;
pub(crate) mod ghostty_app;
mod layout;
mod miniature;
mod later;
mod apply;
mod copy;
mod pages;
mod stack;
mod pane;
mod quick_select;
mod spawn;
mod surface;
pub(crate) use surface::wake_from_session as wake_pane_from_session;
mod move_keys;
mod shown;
pub(crate) mod trial;
mod markdown;
mod web;
pub(crate) mod workspace;
pub(crate) mod workspace_picker;
pub(crate) mod workspace_ui;
use pane::PaneController;
use surface::Terminal;
pub(crate) use surface::HeldCopies;

pub(crate) struct TerminalView {
    /// The window's workspaces, and what it has asked of the daemons
    /// that keep them: see `shown`.
    workspaces: shown::ShownWorkspaces,
    messages: crate::messages::Messages,
    /// The window's own notices and errors, shown over the workspace.
    toasts: crate::toast::Toasts,
    context: egui::Context,

    command_label: String,
    reload_source: crate::config::ReloadSource,
    /// Shared so per-frame borrows can clone it cheaply; copy-on-write edits.
    picker_bindings: std::rc::Rc<crate::picker::config::Bindings>,
    floating_padding: Option<crate::config::FloatingPadding>,
    /// How many windows the app is to open after this window's frame; see
    /// `post_requests`. A frame cannot open one itself: that needs the
    /// event loop, which the app holds.
    new_windows: usize,
    /// Whether a `UserEvent::WindowRequests` is on its way to the app.
    requests_posted: bool,
    proxy: egui_winit::winit::event_loop::EventLoopProxy<UserEvent>,
    window: crate::graphics::PaneWindow,
    /// None unless `NTERM_RENDERER_TRIAL` is set. Its grids are let go of
    /// before the application.
    trial: Option<trial::Trial>,
    /// The ghostty application, which every window shares.
    app: std::rc::Rc<GhosttyApp>,
    /// Set by the status bar's close button; the app then closes this window.
    close_requested: bool,
    /// The waiting session whose row the picker has selected, and the
    /// panes that look at it.
    miniature: miniature::Miniature,
    /// The `key_tables` entry whose keys are active, if any.
    key_table: Option<String>,
    /// The pages the window holds rather than a pane: about no pane, and
    /// shown in a window with no terminal too. The picker of workspaces
    /// and sessions, the pages its rows and their actions show on top of
    /// it, and the command palette, the theme picker or the messages
    /// picker. Each has kept with it which of those it is: see `Kept`.
    pages: stack::Stack<Kept>,
    /// What Lua functions that ran for no pane asked for that answers
    /// later: a pane keeps its own.
    later: later::Laters,
}

/// Which of the window's pages a page is, kept with it: what its answer
/// does depends on it, and nothing else says.
#[derive(Default)]
enum Kept {
    /// A page of the picker of workspaces and sessions, with what it
    /// lists: it is given its rows as it shows, a row can be done to with
    /// it left open, and its rows run no Lua.
    Workspaces(Listing),
    /// The command palette, the theme picker or the messages picker: gone
    /// with whatever it answers, and it runs no Lua.
    Builtin,
    /// A picker of the configuration, opened by name: its actions are Lua,
    /// run as they are over a pane.
    #[default]
    Named,
}

/// What a page of the picker of workspaces and sessions lists.
struct Listing {
    /// Its page: a remote's, or none for the first, with the window's
    /// workspaces and this machine's sessions and folders.
    page: Option<crate::session::Place>,
    /// What it lists when it is a page of folders alone, on top of a page
    /// of the picker: none of the picker's own rows are on it.
    browse: Option<Browse>,
    /// The folders it lists after its rows, and the search for them
    /// that a daemon does, once one has been asked.
    folders: Option<(std::sync::Arc<crate::picker::FolderRows>, Option<std::sync::Arc<crate::session::Folders>>)>,
}

/// What a page of folders lists: a place's drives, or a folder of it and
/// the folders in that one.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Browse {
    Drives,
    Folder(String),
}

impl TerminalView {
    pub(crate) fn apply_theme(&mut self, name: &str) -> Result<(), String> {
        self.app.apply_theme(name)?;
        self.context.request_repaint();
        Ok(())
    }

    /// What the keys are read against: the active pane's state, if there
    /// is one, and the window's picker, which takes the keys a pane's
    /// would.
    pub(super) fn action_context(&self) -> crate::actions::ActionContext {
        let mut context = self.workspaces.active_pane().and_then(|at| self.workspaces.terminal(at)).map_or_else(Default::default, |pane| pane.action_context());
        context.picker |= !self.pages.is_empty();
        // Its rows are every action: none is run by a key over it.
        context.palette |= self.pages.top().and_then(crate::picker::Page::picker).is_some_and(|picker| picker.is_command_palette());
        context
    }
    fn show_error(&mut self, title: &str, error: String) {
        self.toasts.error(title, error);
    }
    fn show_notice(&mut self, title: &str, message: String) {
        self.toasts.push(title.into(), message, 3000);
    }

    pub(crate) fn new(
        app: std::rc::Rc<GhosttyApp>,
        egui_ctx: &egui::Context,
        proxy: egui_winit::winit::event_loop::EventLoopProxy<UserEvent>,
        window: crate::graphics::PaneWindow,
        command_label: String,
        picker_bindings: crate::picker::config::Bindings,
        floating_padding: Option<crate::config::FloatingPadding>,
        mut issues: Vec<String>,
        reload_source: crate::config::ReloadSource,
    ) -> Result<Self, crate::native_error::FatalError> {
        issues.extend(app.take_config_issues());
        // The window starts with no terminal: what it shows first depends on
        // what the session daemon holds, and the daemon is reached while the
        // window is already up.
        crate::session::connect(&crate::session::Place::Here);
        Ok(Self::without_panes(
            app,
            egui_ctx,
            proxy,
            window,
            issues,
            command_label,
            reload_source,
            std::rc::Rc::new(picker_bindings),
            floating_padding,
        ))
    }

    /// A view for another window, sharing this window's settings. As a
    /// window just started, it has no terminal and asks what to show: see
    /// `empty`.
    pub(crate) fn new_window(&self, window: crate::graphics::PaneWindow) -> Self {
        Self::without_panes(
            self.app.clone(),
            &self.context,
            self.proxy.clone(),
            window,
            Vec::new(),
            self.command_label.clone(),
            self.reload_source.clone(),
            self.picker_bindings.clone(),
            self.floating_padding,
        )
    }

    /// A view of no workspace: the window is given them by their daemons.
    fn without_panes(
        app: std::rc::Rc<GhosttyApp>,
        context: &egui::Context,
        proxy: egui_winit::winit::event_loop::EventLoopProxy<UserEvent>,
        window: crate::graphics::PaneWindow,
        issues: Vec<String>,
        command_label: String,
        reload_source: crate::config::ReloadSource,
        picker_bindings: std::rc::Rc<crate::picker::config::Bindings>,
        floating_padding: Option<crate::config::FloatingPadding>,
    ) -> Self {
        Self {
            messages: crate::messages::Messages::new(issues),
            toasts: Default::default(),
            context: context.clone(),
            workspaces: shown::ShownWorkspaces::new(app.clone()),
            command_label,
            reload_source,
            close_requested: false,
            miniature: Default::default(),
            key_table: None,
            pages: Default::default(),
            later: Default::default(),
            picker_bindings,
            floating_padding,
            new_windows: 0,
            requests_posted: false,
            proxy,
            window,
            trial: trial::Trial::new(),
            app,
        }
    }

    /// `spawn` for a new shell, which starts where the active pane's shell
    /// is unless it names a directory: see `spawn::beside`.
    fn beside_active(&self, spawn: spawn::SpawnOptions) -> spawn::SpawnOptions {
        let place = spawn.place.clone().unwrap_or_else(|| self.workspaces.current_place());
        let terminal = self.workspaces.active_pane().and_then(|at| self.workspaces.terminal(at)).map(pane::PaneController::terminal);
        spawn::beside(terminal, spawn, &place)
    }

    /// How many windows were asked for since the last call, for the app to
    /// open.
    pub(crate) fn take_requests(&mut self) -> usize {
        self.requests_posted = false;
        std::mem::take(&mut self.new_windows)
    }

    /// Asks the app, by a posted event, to handle this window's requests, and
    /// to close the window once it has been asked to close. Called after a frame or
    /// a Lua callback; the app handles the event after the current one, so
    /// never in the middle of a frame.
    fn post_requests(&mut self) {
        if self.requests_posted || (self.new_windows == 0 && !self.should_close()) {
            return;
        }
        self.requests_posted = self
            .proxy
            .send_event(UserEvent::WindowRequests(self.window.id))
            .is_ok();
    }

    pub(crate) fn window_error(&mut self, error: String) {
        self.show_error("Could not open terminal window", error);
    }

    /// Shows failures of the ghostty application's own work, which belong
    /// to no terminal, as (operation, cause).
    pub(crate) fn show_app_issues(&mut self, issues: Vec<(String, String)>) {
        for (operation, cause) in issues {
            self.toasts.push_error(
                "Terminal operation failed".into(),
                format!("{operation}: {cause}"),
                10000,
            );
        }
    }

    pub(crate) fn acquire_frames(&mut self) -> bool {
        let mut acquired = false;
        for pane in self.workspaces.terminals_mut() {
            acquired |= pane.acquire_frame();
        }
        acquired |= self.miniature.acquire_frames();
        acquired
    }

    fn run_picker_callback(&mut self, origin: workspace::PaneAt, gl: &glow::Context, ctx: &egui::Context) {
        let Some(pane) = self.workspaces.terminal_mut(origin) else {
            return;
        };
        // It stays in the pane while it runs, and the copy it reads with it.
        let Some(pane::PendingCallback { action, generation }) = pane.pending_callback.clone() else {
            return;
        };
        let selection = pane.selected_text();
        let result =
            action
                .callback
                .with_host(&mut |request| self.host_request(request, gl), || {
                    action.callback.call_with_selection(
                        &action.text,
                        &action.value,
                        action.filesystem,
                        generation,
                        action.range,
                        &action.params,
                        selection,
                    )
                });
        let from = apply::Origin::Page { accepted: action.accepted, generation };
        self.apply_lua(apply::Host::Pane(origin), Some(origin), from, result, ctx);
    }
    fn floating_request(
        &mut self,
        request: floating::Request,
        gl: &glow::Context,
    ) -> Result<serde_json::Value, String> {
        use floating::{CreateOptions, Description, Request};
        use workspace::FloatAt;
        const NO_FLOAT: &str = "floating pane does not exist";
        // The float a script means: by its number, see `whose_float`, or
        // with none the one of the current workspace that shows or
        // showed last.
        let meant = |view: &Self, target: Option<u64>| -> Result<Option<FloatAt>, String> {
            match target {
                Some(target) => view.workspaces.whose_float(target).map(Some).ok_or_else(|| NO_FLOAT.into()),
                None => Ok(view.workspaces.current().and_then(|w| Some(FloatAt { workspace: w.id, float: w.layout.shown_last()? }))),
            }
        };
        // `focused` when it shows in the workspace the window shows, so
        // that it is where what is typed goes.
        let describe = |view: &Self, at: FloatAt| -> Option<Description> {
            let owner = view.workspaces.iter().find(|w| w.id == at.workspace)?;
            owner.float(at.float)?;
            let visible = owner.layout.visible == Some(at.float);
            let focused = visible && Some(at.workspace) == view.workspaces.current_id();
            Some(Description { id: at.float.0.into(), workspace: at.workspace, visible, focused })
        };
        let result = match request {
            Request::Create(options) => {
                if self.workspaces.current().is_none() {
                    return Err(workspace_ui::NO_WORKSPACE.into());
                }
                options.validate()?;
                // By the daemon that keeps the workspace: the float is
                // here when it says so, and until then is not to describe.
                let spawn = self.beside_active(options.spawn());
                if !self.workspaces.ask_for_new_float(&spawn) {
                    return Err(workspace_ui::NOT_ASKED.into());
                }
                serde_json::Value::Null
            }
            Request::Toggle => {
                let Some(shown) = self.workspaces.current() else {
                    return Err(workspace_ui::NO_WORKSPACE.into());
                };
                let (id, last) = (shown.id, shown.layout.shown_last());
                match (shown.layout.visible, last) {
                    (Some(_), _) => self.workspaces.show_float(id, None),
                    (None, Some(last)) => self.workspaces.show_float(id, Some(last)),
                    (None, None) => return self.floating_request(Request::Create(CreateOptions::default()), gl),
                }
                serde_json::Value::Null
            }
            Request::Restore(target) => {
                let at = meant(self, Some(target))?.ok_or(NO_FLOAT)?;
                self.workspaces.show_float(at.workspace, Some(at.float));
                serde_json::to_value(describe(self, at)).unwrap()
            }
            Request::Get { target, workspace } => {
                let at = match workspace {
                    // In the workspace that is said, and no other.
                    Some(workspace) => {
                        let owner = self.workspaces.by_id(workspace).ok_or("workspace does not exist")?;
                        let float = match target {
                            Some(target) => {
                                let float = u32::try_from(target).ok().map(nterm_session::layout::GroupId);
                                float.filter(|float| owner.float(*float).is_some())
                            }
                            None => owner.layout.shown_last(),
                        };
                        float.map(|float| FloatAt { workspace, float })
                    }
                    None => meant(self, target).ok().flatten(),
                };
                serde_json::to_value(at.and_then(|at| describe(self, at))).unwrap()
            }
            Request::List { workspace } => {
                let Some(workspace) = workspace.or(self.workspaces.current_id()) else {
                    return Ok(serde_json::json!([]));
                };
                let owner = self.workspaces.by_id(workspace).ok_or("workspace does not exist")?;
                // In the order they were made.
                let floats = owner.layout.made_first().into_iter();
                let described: Vec<Description> =
                    floats.filter_map(|float| describe(self, FloatAt { workspace, float: float.id })).collect();
                serde_json::to_value(described).unwrap()
            }
            Request::Close(target) => {
                if let Some(at) = meant(self, target)? {
                    if !self.workspaces.close_float(at) {
                        return Err(workspace_ui::NOT_ASKED.into());
                    }
                }
                serde_json::Value::Null
            }
            Request::Float(pane) => {
                // The pane a script means by its number: see `whose`. The
                // float is not here to describe until its daemon says it
                // is.
                let at = u32::try_from(pane).ok().and_then(|pane| self.workspaces.whose(pane)).ok_or("pane does not exist")?;
                self.workspaces.float_tiled(at)?;
                serde_json::Value::Null
            }
            Request::Tile(target) => {
                let at = meant(self, target)?.ok_or(NO_FLOAT)?;
                let pane = self.workspaces.tile_float(at)?;
                serde_json::json!({"id": pane, "workspace": at.workspace})
            }
        };
        self.context.request_repaint();
        Ok(result)
    }
    fn execute_action(
        &mut self,
        action: AppAction,
        floating_target: bool,
        ctx: &egui::Context,
        gl: &glow::Context,
    ) {
        // A window with no workspace does what is its own and what its
        // picker's rows ask, and nothing else: there is nothing for the
        // rest to be done to, and nothing is said of it.
        if self.workspaces.is_empty() && !action.without_workspace() {
            return;
        }
        match action {
            AppAction::Workspace(action) => self.workspace_action(action, ctx, gl),
            AppAction::EnterKeyTable(name) => self.key_table = Some(name),
            AppAction::ExitKeyTable => self.key_table = None,
            AppAction::SelectWorkspaceId(id) => {
                if let Err(error) = self.select_workspace(id) {
                    self.show_error("Workspace action failed", error);
                }
            }
            AppAction::RenameWorkspace { id, name } => self.workspaces.rename_workspace(id, &name),
            AppAction::CreateWorkspaceIn(place, cwd) => {
                if let Err(error) = self.create_workspace_in(place, cwd, None) {
                    self.show_error("Workspace action failed", error);
                }
            }
            AppAction::SwapWorkspace { id, index } => {
                if let Err(error) = self.swap_workspace(id, &index) {
                    self.show_error("Workspace action failed", error);
                }
            }
            AppAction::OpenOnNumber { what, index } => {
                if let Err(error) = self.open_on_number(*what, index) {
                    self.show_error("Workspace action failed", error);
                }
            }
            AppAction::DetachWorkspaceId(id) => {
                if let Err(error) = self.detach_workspace(id) {
                    self.show_error("Workspace action failed", error);
                }
            }
            AppAction::EndWorkspaceId(id) => {
                if let Err(error) = self.workspaces.end_workspace(id) {
                    self.show_error("Workspace action failed", error);
                }
            }
            AppAction::EndSession(held) => self.workspaces.end_session(&held),
            AppAction::AttachSession(held) => {
                if let Err(error) = self.attach_session(&held, None) {
                    self.show_error("Session could not be shown", error);
                }
            }
            // The page of what a remote has, which fills in once it is
            // connected to.
            AppAction::PlacePage(place) => {
                crate::session::connect(&place);
                // This machine's are on the first page.
                let page = (place != crate::session::Place::Here).then_some(place);
                self.open_workspace_picker(ctx, page);
            }
            AppAction::FolderPage(place, folder) => {
                self.open_folder_page(ctx, place, folder.map_or(Browse::Drives, Browse::Folder));
            }
            AppAction::FolderUp => {
                let above = match self.pages.top_with() {
                    Some((_, Kept::Workspaces(listing))) => {
                        let above = match &listing.browse {
                            Some(Browse::Drives) => None,
                            Some(Browse::Folder(folder)) => {
                                Some(workspace_picker::folder_above(folder).map_or(Browse::Drives, Browse::Folder))
                            }
                            None => Some(Browse::Drives),
                        };
                        above.map(|above| (listing.page.clone().unwrap_or_default(), above))
                    }
                    _ => None,
                };
                if let Some((place, above)) = above {
                    self.open_folder_page(ctx, place, above);
                }
            }
            AppAction::ReloadConfig => match self.reload_source.reload() {
                Ok(config) => {
                    if config.theme.is_some()
                        || config.font_family.is_some()
                        || config.font_size.is_some()
                    {
                        if let Err(error) = self.app.apply_settings(&config) {
                            self.show_error("Could not reload configuration", error);
                            return;
                        }
                    }
                    if config.font_family.is_some() || config.font_size.is_some() {
                        for pane in self.workspaces.terminals_mut() {
                            pane.refresh_picker_font(ctx);
                        }
                    }
                    self.picker_bindings = std::rc::Rc::new(config.bindings);
                    self.floating_padding = config.padding;
                    // The reloaded tables may not include the active one.
                    self.key_table = None;
                    crate::colors::COLORS.reload(ctx, config.colors);
                    self.show_notice("", "Configuration reloaded".into());
                }
                Err(error) => self.show_error("Could not reload configuration", error),
            },
            AppAction::OpenThemePicker => self.open_window_picker(ctx, "builtin.themes"),
            AppAction::OpenWindowPicker(name) => self.open_window_picker(ctx, &name),
            // As a page's own `app:push_picker` is done: on the window's
            // pages, on top of the one showing, which stays.
            AppAction::WindowPage(name) => {
                let push = crate::lua_callbacks::Command::PushPicker { name, params: Default::default() };
                let from = apply::Origin::Page { accepted: false, generation: None };
                self.apply_lua(apply::Host::Window, self.workspaces.active_pane(), from, Ok(vec![push]), ctx);
            }
            AppAction::ApplyTheme(name) => match self.apply_theme(&name) {
                Ok(()) => self.show_notice("Theme applied", name),
                Err(error) => self.show_error("Could not apply theme", error),
            },
            AppAction::ShowMessages | AppAction::OpenErrorLog => self.show_messages(ctx),
            AppAction::ShowAbout => self.open_over(ctx, crate::about::picker_options()),
            AppAction::NewWindow => {
                self.new_windows += 1;
            }
            AppAction::RestoreFloatingPane(at) => {
                if self.workspaces.float(at).is_some() {
                    self.workspaces.show_float(at.workspace, Some(at.float));
                } else {
                    self.show_notice(
                        "Floating pane closed",
                        format!("Pane {} is no longer available", at.float),
                    );
                }
            }
            AppAction::CreateFloatingPane | AppAction::ToggleFloatingPane => {
                let request = if action == AppAction::CreateFloatingPane {
                    floating::Request::Create(Default::default())
                } else {
                    floating::Request::Toggle
                };
                if let Err(error) = self.floating_request(request, gl) {
                    self.show_error("Floating pane action failed", error);
                }
            }
            _ => {
                let lua_action = if let AppAction::Lua(name) = &action {
                    self.picker_bindings.lua_action(name)
                } else {
                    None
                };
                let entry = if let AppAction::OpenPicker(name) = &action {
                    self.picker_bindings.named(name)
                } else {
                    None
                };
                let quick_select = if let AppAction::OpenQuickSelect(name) = &action {
                    Some(self.picker_bindings.quick_select(name.as_deref()))
                } else {
                    None
                };
                let origin = if floating_target {
                    self.workspaces.active_pane()
                } else {
                    // The tiled pane with focus, also behind a float.
                    let tiled = self.workspaces.current_id().zip(self.workspaces.focused_id());
                    tiled.map(|(workspace, pane)| workspace::PaneAt { workspace, pane })
                };
                if let Some(lua_action) = lua_action {
                    let selection = origin
                        .and_then(|o| self.workspaces.terminal_mut(o))
                        .map(|p| p.selected_text())
                        .unwrap_or_default();
                    let callback = lua_action.callback.clone();
                    let result = callback
                        .with_host(&mut |request| self.host_request(request, gl), || {
                            callback.call_action(selection)
                        });
                    // With no pane it is the window's to do, as far as it
                    // can be done there.
                    let host = origin.map_or(apply::Host::Window, apply::Host::Pane);
                    self.apply_lua(host, origin, apply::Origin::Action, result, ctx);
                } else if let Some(pane) = origin.and_then(|o| self.workspaces.terminal_mut(o)) {
                    if let Some(entry) = entry {
                        pane.open_picker(entry);
                    } else if let Some(definition) = quick_select {
                        pane.toggle_quick_select(definition);
                    } else {
                        pane.execute_action(&action, ctx);
                    }
                }
            }
        }
        ctx.request_repaint();
    }

    /// Where the current workspace's floating pane goes: the configured
    /// padding, or else the default size.
    fn floating_rect_for(&self, content: egui::Rect) -> egui::Rect {
        Self::floating_rect(content, self.floating_padding)
    }

    fn floating_rect(
        content: egui::Rect,
        padding: Option<crate::config::FloatingPadding>,
    ) -> egui::Rect {
        if let Some(padding) = padding {
            return egui::Rect::from_min_max(
                egui::pos2(
                    content.left() + content.width() * padding.left / 100.0,
                    content.top() + content.height() * padding.top / 100.0,
                ),
                egui::pos2(
                    content.right() - content.width() * padding.right / 100.0,
                    content.bottom() - content.height() * padding.bottom / 100.0,
                ),
            );
        }
        let size = egui::vec2(
            (content.width() * 0.8).min(1000.0),
            (content.height() * 0.7).min(700.0),
        );
        egui::Rect::from_center_size(content.center(), size)
    }

    /// Shows where the visible pane sits among panes the layout hides:
    /// pagination dots set into the right of its top border, the current one
    /// in the accent colour. Past `MAX_DOTS` panes it shows "N / M" instead.
    pub(super) fn paint_pane_dots(
        painter: &egui::Painter,
        rect: egui::Rect,
        position: usize,
        count: usize,
    ) {
        const MAX_DOTS: usize = 9;
        const RADIUS: f32 = 3.0;
        const SPACING: f32 = 11.0;
        let palette = crate::colors::palette();
        let y = rect.top();
        let galley = (count > MAX_DOTS).then(|| {
            painter.layout_no_wrap(
                format!("{position} / {count}"),
                egui::FontId::monospace(11.0),
                palette.accent,
            )
        });
        let width = galley
            .as_ref()
            .map_or(SPACING * (count - 1) as f32 + RADIUS * 2.0, |galley| {
                galley.size().x
            });
        // Cut the border behind the indicator so it sits in the line, clear
        // of the rounded corner.
        let size = egui::vec2(width + 14.0, RADIUS * 2.0 + 4.0);
        let gap =
            egui::Rect::from_center_size(egui::pos2(rect.right() - 18.0 - size.x / 2.0, y), size);
        painter.rect_filled(gap, 0.0, palette.background);
        if let Some(galley) = galley {
            let at = gap.center() - galley.size() / 2.0;
            painter.galley(at, galley, palette.accent);
            return;
        }
        let first = gap.center().x - SPACING * (count - 1) as f32 / 2.0;
        for index in 0..count {
            let center = egui::pos2(first + SPACING * index as f32, y);
            if index + 1 == position {
                painter.circle_filled(center, RADIUS, palette.accent);
            } else {
                painter.circle_filled(center, RADIUS - 0.5, palette.muted_text);
            }
        }
    }

    /// Draws the shown float over the tiled panes: its frame at `rect`, and
    /// each of its panes at its place in `panes`. `focus` is the pane with
    /// focus, which is framed when there are several; the float or that pane
    /// is highlighted only when `marked`.
    #[allow(clippy::too_many_arguments)]
    fn show_floating(
        &self,
        ui: &egui::Ui,
        content: egui::Rect,
        rect: egui::Rect,
        style: &workspace::Appearance,
        overlay: &move_keys::KeyOverlay,
        panes: &[(nterm_session::protocol::PaneId, egui::Rect)],
        focus: Option<nterm_session::protocol::PaneId>,
        marked: bool,
        webs: &[web::WebShown],
    ) {
        let Some(floating) = self.workspaces.visible_float() else {
            return;
        };
        // Also when its layout shows one of them at a time.
        let (shown, floating) = (floating.id, &floating.arranged);
        let Some(workspace) = self.workspaces.current_id() else { return };
        let several = floating.panes.len() > 1;
        let hides_panes = match floating.layout {
            workspace::Layout::Monocle => floating.panes.len() > 1,
            workspace::Layout::Deck => floating.panes.len() > 2,
            _ => false,
        };
        let inside = Self::float_group_style(style);
        let layer_id = egui::LayerId::new(egui::Order::Middle, egui::Id::new("floating-terminal"));
        egui::Area::new(layer_id.id)
            .order(layer_id.order)
            .fade_in(false)
            .fixed_pos(content.min)
            .interactable(false)
            .show(ui.ctx(), |floating_ui| {
                floating_ui.set_min_size(content.size());
                let painter = &floating_ui.painter().clone();
                let palette = crate::colors::palette();
                // Move mode darkens what is behind the float further.
                let dim = if overlay.is_none() {
                    90.0 / 255.0
                } else {
                    move_keys::DIM
                };
                painter.rect_filled(content, 0.0, palette.background.gamma_multiply(dim));
                // The overlay replaces the focus highlight while shown. With
                // several panes the highlight is on the one with focus.
                style.paint_frame(painter, rect, marked && !several);
                painter.rect_filled(rect, style.corner_radius, palette.background);
                for (id, pane_rect) in panes {
                    if pane_rect.width() < 1.0 || pane_rect.height() < 1.0 {
                        continue;
                    }
                    if several {
                        let highlight = focus == Some(*id) && marked;
                        inside.paint_frame(painter, *pane_rect, highlight);
                    }
                    if let Some(terminal) = self.workspaces.terminal(workspace::PaneAt { workspace, pane: *id }) {
                        painter.add(egui::PaintCallback {
                            rect: style.content_rect(*pane_rect),
                            callback: terminal.terminal().paint_callback(),
                        });
                    }
                    if let Some(web) = webs.iter().find(|web| web.at == (workspace::PaneAt { workspace, pane: *id })) {
                        web.paint(floating_ui);
                    }
                    let waiting = self.workspaces.waiting(workspace::PaneAt { workspace, pane: *id });
                    if let Some(says) = waiting.and_then(|waiting| waiting.says()) {
                        empty::say(painter, style.content_rect(*pane_rect), &says);
                    }
                    // Where the pane sits among those the layout hides.
                    if hides_panes && focus == Some(*id) {
                        let (number, count) = (floating.pane_number(), floating.panes.len());
                        Self::paint_pane_dots(painter, *pane_rect, number, count);
                    }
                }
                // Where the float is among the workspace's, in the order
                // they were made.
                let made = self.workspaces.current().map(|w| w.layout.made_first()).unwrap_or_default();
                if made.len() > 1 {
                    let position = made.iter().position(|float| float.id == shown).unwrap_or(0) + 1;
                    Self::paint_pane_dots(painter, rect, position, made.len());
                }
                // The overlay, drawn last, over the terminal: on the float
                // when the keys act on it, or else on the pane they act on.
                let marked = panes.iter().find(|(id, _)| several && focus == Some(*id));
                let marked = marked.map_or(rect, |(_, pane_rect)| *pane_rect);
                overlay.paint(painter, marked, style.corner_radius, style.border_width);
            });
        ui.ctx().move_to_top(layer_id);
    }
    /// Take up what the daemons have changed in what this window shows,
    /// and say what there is to say of it: see `ShownWorkspaces::take_up`. Called
    /// every frame.
    fn apply_layout_changes(&mut self, gl: &glow::Context) {
        let (app, context, proxy, window) = (&self.app, &self.context, &self.proxy, self.window);
        let make = |start: &crate::session::Start, place: &crate::session::Place| {
            Terminal::create(app, context, gl, proxy.clone(), window, start, place).map_err(|e| e.to_string())
        };
        for heard in self.workspaces.take_up(&make) {
            match heard {
                shown::Heard::Note(note) => self.toasts.daemon_note(note),
                shown::Heard::Error { title, message } => self.show_error(title, message),
                shown::Heard::Changed => self.context.request_repaint(),
            }
        }
    }
    /// The row selected in the picker of workspaces, small, in the
    /// picker's preview: see `Miniature::show`. Called every frame.
    fn show_miniature(&mut self, ctx: &egui::Context, content: egui::Rect, gl: &glow::Context) {
        let selected = self.workspaces_picker().and_then(|picker| picker.previewed().cloned());
        let (app, context, proxy, window) = (&self.app, &self.context, &self.proxy, self.window);
        let make = |start: &crate::session::Start, place: &crate::session::Place| {
            Terminal::create(app, context, gl, proxy.clone(), window, start, place).map_err(|e| e.to_string())
        };
        let style = miniature::Style { configured: &self.picker_bindings.workspace_appearance, floating_padding: self.floating_padding };
        self.miniature.show(ctx, content, selected, &mut self.workspaces, &style, &make);
    }
    pub(crate) fn update(&mut self, ui: &mut egui::Ui, gl: &glow::Context) {
        self.update_workspaces(ui, gl);
        self.post_requests();
    }

    /// A window closes when it is asked to. One whose last workspace has
    /// gone stays, and asks what to show next: see `empty`.
    pub(crate) fn should_close(&self) -> bool {
        self.close_requested
    }

    /// Opens the messages picker over the window.
    fn show_messages(&mut self, ctx: &egui::Context) {
        let issues = self.messages.config_issues().to_vec();
        if issues.is_empty() && crate::error_log::snapshot().is_empty() {
            self.show_notice("Messages", "No messages.".into());
            return;
        }
        self.open_over(ctx, crate::error_log::picker_options(&issues));
    }

    /// Open over the window the picker the configuration calls `name`: a
    /// command palette, the theme picker or the messages picker, filled
    /// with what the window has now.
    fn open_window_picker(&mut self, ctx: &egui::Context, name: &str) {
        use crate::picker::config::{PickerEntry, Source};
        let mut options = match self.picker_bindings.named(name) {
            Some(PickerEntry::Static(options)) if options.source.opens_on_window() => options,
            _ => {
                self.show_error("Could not open picker", format!("{name} does not open over the window"));
                return;
            }
        };
        if matches!(options.source, Source::ErrorLog) {
            let messages = crate::error_log::picker_options(self.messages.config_issues());
            options.source = messages.source;
            options.preview = options.preview.or(messages.preview);
            options.enter_action = messages.enter_action;
            options.label = messages.label;
        } else if matches!(options.source, Source::Themes) {
            let names = match crate::themes::installed_themes() {
                Ok(names) if !names.is_empty() => names,
                Ok(_) => {
                    self.show_error("No themes found", "Check your Ghostty resources/themes directory".into());
                    return;
                }
                Err(error) => {
                    self.show_error("Could not load themes", error);
                    return;
                }
            };
            options.source = crate::themes::picker_options(names).source;
        } else {
            options.source = Source::CommandPalette(self.palette_rows());
        }
        self.open_over(ctx, options);
    }

    /// Show a picker over the window, in place of the one it holds. One
    /// placed at the cursor is under the active pane's; with no pane it
    /// is at the bottom.
    fn open_over(&mut self, ctx: &egui::Context, options: crate::picker::config::Options) {
        let cursor_row = match options.position {
            crate::picker::config::Position::Cursor => self.workspaces.active_pane().and_then(|at| self.workspaces.terminal(at)).and_then(|pane| pane.picker_cursor_row()),
            _ => None,
        };
        self.close_window_picker();
        let mut picker = crate::picker::Picker::start_replacing(
            None,
            None,
            ctx.clone(),
            options,
            &crate::config::prompts::Patterns::none(),
            None,
        );
        picker.cursor_row = cursor_row;
        picker.bind_search_wake(self.proxy.clone(), self.window.id);
        self.pages.place_with(true, picker, Kept::Builtin);
        ctx.request_repaint();
    }

    /// The status bar. While a key table is active its name fills the mode
    /// chip, `hints` follow it, and the focused terminal's size is shown.
    fn show_mode_status(
        &mut self,
        ui: &mut egui::Ui,
        rect: egui::Rect,
        hints: &[move_keys::KeyHint],
    ) {
        // Paint the background before the clickable status indicator.
        ui.painter()
            .rect_filled(rect, 0.0, crate::colors::palette().panel_background);
        // Empty bar space moves the window; registered first so the bar's own
        // controls, registered later, take their clicks. Not focusable: Tab
        // would focus it and egui would then keep keys from the terminal.
        let drag = ui.interact(
            rect,
            ui.id().with("status-drag"),
            egui::Sense::CLICK | egui::Sense::DRAG,
        );
        let maximized = ui.input(|i| i.viewport().maximized.unwrap_or(false));
        if drag.drag_started_by(egui::PointerButton::Primary) {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
        }
        if drag.double_clicked() {
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
        }
        let (messages_left, messages_clicked) =
            self.messages.status(ui, rect, self.picker_bindings.status_font_size);
        if messages_clicked {
            self.show_messages(ui.ctx());
        }
        let mut right_edge = messages_left;
        // A workspace on another machine says which, first in the label:
        // who its daemon runs as and where, as the daemon said, or else the
        // remote's name.
        let place = self.workspaces.current_place();
        let elsewhere = place
            .name()
            .map(|name| crate::session::who_at(&place).unwrap_or_else(|| name.to_owned()));
        // The folder the focused pane's shell last said it is in. One of
        // this machine is told from its home folder; another machine's home
        // is not known here.
        let folder = self
            .workspaces
            .active_pane()
            .and_then(|at| self.workspaces.terminal(at))
            .and_then(|pane| pane.terminal().pwd())
            .map(|pwd| {
                let home = std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME")).ok();
                from_home(&pwd, home.as_deref().filter(|_| elsewhere.is_none()))
            });
        // One whose shell does not run says whether it is starting or
        // could not be started.
        let active = self.workspaces.active_pane();
        let mut status = match active.and_then(|at| self.workspaces.terminal(at)) {
            Some(pane) => pane.status(&self.command_label),
            None => match active.and_then(|at| self.workspaces.waiting(at)) {
                Some(waiting) => waiting.status(),
                // With no pane: a workspace its daemon would not answer
                // for says so, as a pane whose shell did not start does.
                None if self.workspaces.current().is_some_and(|shown| shown.failed()) => {
                    pane::PaneStatus { label: "FAILED", accent: crate::colors::palette().warning, ..self.empty_status() }
                }
                // And one only just asked for says nothing yet.
                None if self.workspaces.current().is_some_and(|shown| shown.quiet().is_some()) => {
                    pane::PaneStatus { label: "", ..self.empty_status() }
                }
                None => self.empty_status(),
            },
        };
        // A web pane has no shell to say anything of: it is said to be
        // one, and what it is called.
        let web = self.workspaces.active_pane().and_then(|at| self.web(at)).map(|web| (web.is_markdown(), web.title().to_owned()));
        if let Some((markdown, title)) = web {
            status.label = if markdown { "MARKDOWN" } else { "WEB" };
            status.detail = Some(title).filter(|title| !title.is_empty());
        }
        if let Some(label) = self.pages.label() {
            status.label = label;
        }
        let foreground = crate::colors::palette().text;
        let painter = ui.painter().with_clip_rect(rect);
        let separator = status.separator;
        painter.line_segment(
            [
                rect.left_top() + egui::vec2(0.0, 0.75),
                rect.right_top() + egui::vec2(0.0, 0.75),
            ],
            egui::Stroke::new(1.5, separator),
        );
        let scale = self.picker_bindings.status_scale();
        let font = egui::FontId::monospace(self.picker_bindings.status_font_size);
        let palette = crate::colors::palette();
        // The label is a chip: filled with the accent while a mode such as
        // COPY or SEARCH is active, otherwise a subtle tint.
        let mode_active = status.accent != palette.muted_text;
        // An active key table swallows other keys, so it takes the chip.
        let table = self.key_table.as_ref().map(|name| name.to_uppercase());
        let (chip_fill, chip_text) = if table.is_some() {
            (palette.warning, palette.background)
        } else if mode_active {
            (status.accent, palette.background)
        } else {
            (egui::Color32::from_white_alpha(14), palette.text)
        };
        let chip_height = (rect.height() - 8.0 * scale).clamp(8.0, 22.0 * scale);
        let chip_top = rect.center().y + 1.0 - chip_height / 2.0;
        // A menu button at the bar's left end.
        let menu = egui::Rect::from_min_size(
            egui::pos2(rect.left() + 8.0, chip_top),
            egui::vec2(chip_height, chip_height),
        );
        // CLICK without FOCUSABLE keeps Tab with the terminal.
        let menu_response = ui.interact(menu, ui.id().with("bar-menu"), egui::Sense::CLICK);
        let menu_open =
            egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&menu_response));
        let menu_color = if menu_response.hovered() || menu_open {
            painter.rect_filled(menu, 4.0, egui::Color32::from_white_alpha(32));
            palette.text
        } else {
            palette.muted_text
        };
        let stroke = egui::Stroke::new(1.5, menu_color);
        for dy in [-4.0 * scale, 0.0, 4.0 * scale] {
            let y = menu.center().y + dy;
            painter.line_segment(
                [
                    egui::pos2(menu.center().x - 5.0 * scale, y),
                    egui::pos2(menu.center().x + 5.0 * scale, y),
                ],
                stroke,
            );
        }
        let mut close = false;
        let mut about = false;
        egui::Popup::menu(&menu_response).show(|ui| {
            if ui.button("About nterm").clicked() {
                about = true;
                ui.close();
            }
            if ui.button("Close window").clicked() {
                close = true;
                ui.close();
            }
        });
        // The machine comes first in the label, in the accent colour. While a
        // mode or key table fills the chip, it takes the chip's text colour,
        // as the accent would not show on the fill.
        let shown = table.clone().unwrap_or_else(|| status.label.to_owned());
        let mut job = egui::text::LayoutJob::default();
        if let Some(elsewhere) = elsewhere {
            let machine = if table.is_some() || mode_active {
                chip_text
            } else {
                palette.accent
            };
            job.append(&elsewhere, 0.0, egui::TextFormat::simple(font.clone(), machine));
            job.append(" \u{b7} ", 0.0, egui::TextFormat::simple(font.clone(), chip_text));
        }
        job.append(&shown, 0.0, egui::TextFormat::simple(font.clone(), chip_text));
        let label = painter.layout_job(job);
        let label_rect = egui::Rect::from_min_size(
            egui::pos2(menu.right() + 6.0, chip_top),
            egui::vec2(label.size().x + 16.0 * scale, chip_height),
        );
        painter.rect_filled(label_rect, 4.0, chip_fill);
        painter.galley(label_rect.center() - label.size() / 2.0, label, chip_text);
        // The floating panes chip has a fixed width, even at 0 or while a float
        // is shown, so the controls to its left keep their place. A visible
        // float fills it; its number is in the tooltip.
        if self.workspaces.current().is_some() {
            let count = self.workspaces.current().map_or(0, |w| w.layout.floats.len());
            let visible = self
                .workspaces
                .visible_float()
                .map(|p| p.id.to_string());
            let (fill, content) = match (&visible, count) {
                (Some(_), _) => (palette.warning, palette.background),
                (None, 0) => (egui::Color32::from_white_alpha(14), palette.muted_text),
                (None, _) => (egui::Color32::from_white_alpha(14), palette.text),
            };
            let icon_size = 11.0 * scale;
            // Room for two digits keeps the width constant up to 99 floats.
            let digits = painter
                .layout_no_wrap("99".to_owned(), font.clone(), content)
                .size()
                .x;
            let chip = egui::Rect::from_min_max(
                egui::pos2(
                    right_edge - (8.0 + icon_size + 6.0 + digits + 8.0),
                    label_rect.top(),
                ),
                egui::pos2(right_edge, label_rect.bottom()),
            );
            painter.rect_filled(chip, 4.0, fill);
            // Two overlapping windows: a pane floating over another.
            let stroke = egui::Stroke::new(1.0, content);
            let icon = egui::Rect::from_min_size(
                egui::pos2(chip.left() + 8.0, chip.center().y - icon_size / 2.0),
                egui::vec2(icon_size, icon_size),
            );
            let back = egui::Rect::from_min_size(icon.min, egui::vec2(7.0, 7.0) * scale);
            let front = egui::Rect::from_min_size(icon.min + egui::vec2(4.0, 4.0) * scale, back.size());
            painter.line_segment([back.left_top(), back.right_top()], stroke);
            painter.line_segment([back.left_top(), back.left_bottom()], stroke);
            painter.line_segment(
                [back.right_top(), egui::pos2(back.right(), front.top())],
                stroke,
            );
            painter.line_segment(
                [back.left_bottom(), egui::pos2(front.left(), back.bottom())],
                stroke,
            );
            painter.rect_stroke(front, 0.0, stroke, egui::StrokeKind::Inside);
            let text = painter.layout_no_wrap(count.to_string(), font.clone(), content);
            painter.galley(
                egui::pos2(
                    chip.right() - 8.0 - text.size().x,
                    chip.center().y - text.size().y / 2.0,
                ),
                text,
                content,
            );
            ui.interact(chip, ui.id().with("floating_status"), egui::Sense::hover())
                .on_hover_text(match visible {
                    Some(name) => format!("Floating panes: {count}\nShowing: {name}"),
                    None => format!("Floating panes: {count}"),
                });
            right_edge = chip.left() - 12.0;
        }
        // Reserve workspace controls immediately to the left of what is on the right.
        let workspace_width =
            self.workspace_bar_width(ui, (right_edge - label_rect.right() - 24.0).max(0.0));
        let workspace_rect = egui::Rect::from_min_max(
            egui::pos2(right_edge - workspace_width, rect.top()),
            egui::pos2(right_edge, rect.bottom()),
        );
        right_edge = workspace_rect.left() - 12.0;
        // While searching, the query field takes the detail text's place.
        // A key table shows the focused terminal's size instead, and its
        // hints fill the space up to it.
        let searching =
            self.workspaces.active_pane().and_then(|at| self.workspaces.terminal(at)).is_some_and(|pane| pane.search_active()) && table.is_none();
        let detail = if table.is_some() {
            let (columns, rows) = self.workspaces.active_pane().and_then(|at| self.workspaces.terminal(at)).map_or((0, 0), |pane| pane.terminal().grid_size());
            Some(format!("{columns}×{rows}"))
        } else {
            status.detail.filter(|_| !searching)
        };
        let mut hints_right = right_edge;
        if let Some(detail) = detail {
            let text = painter.layout_no_wrap(detail, font.clone(), foreground);
            let left = right_edge - text.size().x;
            if left > label_rect.right() + 8.0 {
                painter.galley(
                    egui::pos2(left, rect.center().y + 1.0 - text.size().y / 2.0),
                    text,
                    foreground,
                );
                hints_right = left - 16.0;
            }
        }
        if table.is_some() {
            move_keys::paint_hints(&painter, hints, label_rect, hints_right, scale);
        }
        // The folder follows the label, where a key table's hints or the
        // search field are otherwise. One too long for the room loses its
        // first folders, as many as it must; with no room for its last, it
        // is not shown.
        if let Some(folder) = folder.filter(|_| table.is_none() && !searching) {
            let left = label_rect.right() + 10.0 * scale;
            let muted = palette.muted_text;
            let mut shown = folder.clone();
            let mut rest = folder.as_str();
            loop {
                let text = painter.layout_no_wrap(shown, font.clone(), muted);
                if left + text.size().x <= hints_right {
                    painter.galley(
                        egui::pos2(left, rect.center().y + 1.0 - text.size().y / 2.0),
                        text,
                        muted,
                    );
                    break;
                }
                let Some((_, tail)) = rest.trim_start_matches('/').split_once('/') else {
                    break;
                };
                rest = tail;
                shown = format!("\u{2026}/{tail}");
            }
        }
        if searching {
            let search_rect = egui::Rect::from_min_max(
                egui::pos2(label_rect.right() + 8.0, rect.top()),
                egui::pos2(right_edge, rect.bottom()),
            );
            if let Some(p) = self.workspaces.active_pane().and_then(|p| self.workspaces.terminal_mut(p)) {
                p.show_search_bar(ui.ctx(), search_rect);
            }
        }
        self.workspace_bar(ui, workspace_rect);
        // Applied once `status` no longer borrows the active pane.
        self.close_requested |= close;
        if about {
            self.open_over(ui.ctx(), crate::about::picker_options());
        }
    }

    /// The window is closing. Panes that were closed lose their shells as
    /// usual; the ones still open keep theirs when the session daemon runs
    /// them.
    pub(crate) fn destroy(&mut self) {
        self.trial = None;
        self.miniature.close(&mut self.workspaces);
        self.workspaces.destroy();
    }
}

/// The folder `pwd` as the status bar shows it: with `/` between its
/// folders, and from `~` when it is `home` or in it. Windows names a folder
/// in either case and with either slash.
fn from_home(pwd: &str, home: Option<&str>) -> String {
    let plain = |path: &str| {
        let path = if cfg!(windows) { path.replace('\\', "/") } else { path.to_owned() };
        match path.trim_end_matches('/') {
            "" => path,
            trimmed => trimmed.to_owned(),
        }
    };
    let pwd = plain(pwd);
    let Some(home) = home.map(plain).filter(|home| home.trim_end_matches('/') != "") else {
        return pwd;
    };
    let same = |start: &str| if cfg!(windows) { start.eq_ignore_ascii_case(&home) } else { start == home };
    match (pwd.get(..home.len()), pwd.get(home.len()..)) {
        (Some(start), Some(rest)) if same(start) && (rest.is_empty() || rest.starts_with('/')) => format!("~{rest}"),
        _ => pwd,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_bar_shows_a_folder_from_the_home_folder_it_is_in() {
        let shown = |pwd, home| super::from_home(pwd, home);
        assert_eq!(shown("/home/eric/src/nterm", Some("/home/eric")), "~/src/nterm");
        assert_eq!(shown("/home/eric", Some("/home/eric/")), "~");
        // Not one that only starts with its name, nor with no home known.
        assert_eq!(shown("/home/erica/src", Some("/home/eric")), "/home/erica/src");
        assert_eq!(shown("/home/eric/src/", None), "/home/eric/src");
        assert_eq!(shown("/", Some("/")), "/");
        if cfg!(windows) {
            assert_eq!(shown("c:/users/Eric/src", Some("C:\\Users\\eric")), "~/src");
            assert_eq!(shown("C:\\src\\nterm", Some("C:\\Users\\eric")), "C:/src/nterm");
        }
    }

    #[test]
    fn floating_padding_positions_all_four_edges() {
        let content = egui::Rect::from_min_size(egui::pos2(20.0, 40.0), egui::vec2(1000.0, 600.0));
        let rect = super::TerminalView::floating_rect(
            content,
            Some(crate::config::FloatingPadding {
                top: 10.0,
                bottom: 20.0,
                left: 5.0,
                right: 15.0,
            }),
        );
        assert_eq!(rect.min, egui::pos2(70.0, 100.0));
        assert_eq!(rect.max, egui::pos2(870.0, 520.0));
    }
}
