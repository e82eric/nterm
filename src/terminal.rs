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
mod pane;
pub(crate) use pane::wake_from_session as wake_pane_from_session;
mod move_keys;
mod restore;
pub(crate) mod workspace;
pub(crate) mod workspace_ui;
use pane::TerminalPane;

pub(crate) struct TerminalView {
    /// Terminals that are panes no more, to be destroyed after this
    /// frame's paint: a terminal is not destroyed by being dropped.
    closed_panes: Vec<TerminalPane>,
    workspaces: workspace::Workspaces,
    /// What this window is to a daemon it asks to make a workspace: sent
    /// with what it asks, and sent back with the answer. See `restore::Asked`.
    asks_as: u64,
    /// The workspaces this window has asked for, until their daemons
    /// answer: a window with no terminal says it waits for them, taking
    /// no keys, and does not close. They say nothing of the workspaces,
    /// which are their daemons' to say. See `update_empty`.
    asked: Vec<crate::session::Ticket>,
    /// Where the window last drew a workspace. Where any workspace would
    /// be shown is worked out from it: see `space_of`.
    drawn: Option<workspace::Drawn>,
    /// The size of a cell a pane has and the one its daemon was told a
    /// cell is, where they are not the same, as last written to the log:
    /// see `check_cells`.
    cells_differ: Option<[u32; 4]>,
    /// What `change_layout` gave for each close a daemon has been asked
    /// for and has not answered: one it refuses is logged and not said.
    closing: std::collections::HashSet<crate::session::Ticket>,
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
    /// The ghostty application, which every window shares.
    app: std::rc::Rc<GhosttyApp>,
    /// Set by the status bar's close button; the app then closes this window.
    close_requested: bool,
    /// The waiting session whose row the picker has selected, and the
    /// panes that look at it.
    peek: Option<miniature::Peek>,
    /// Where the selection is among the waiting sessions, and since when.
    peek_rest: miniature::Rest,
    /// The `key_tables` entry whose keys are active, if any.
    key_table: Option<String>,
    /// The picker the window holds, while one is open.
    window_picker: Option<WindowPicker>,
}

/// A picker the window holds rather than a pane: about no pane, and shown
/// in a window with no terminal too.
enum WindowPicker {
    /// The picker of workspaces and sessions, with what it lists.
    Workspaces {
        picker: Box<crate::picker::Picker>,
        /// Its page: a remote's, or none for the first, with the window's
        /// workspaces and this machine's sessions and folders.
        page: Option<crate::session::Place>,
        /// The folders it lists after its rows, and the search for them
        /// that a daemon does, once one has been asked.
        folders: Option<(std::sync::Arc<crate::picker::FolderRows>, Option<std::sync::Arc<crate::session::Folders>>)>,
    },
    /// The command palette, the theme picker or the messages picker, over
    /// the window.
    Over(Box<crate::picker::Picker>),
}

impl WindowPicker {
    fn picker(&self) -> &crate::picker::Picker {
        match self {
            Self::Workspaces { picker, .. } | Self::Over(picker) => picker,
        }
    }
    fn picker_mut(&mut self) -> &mut crate::picker::Picker {
        match self {
            Self::Workspaces { picker, .. } | Self::Over(picker) => picker,
        }
    }
}

impl TerminalView {
    pub(crate) fn apply_theme(&mut self, name: &str) -> Result<(), String> {
        self.app.apply_theme(name)?;
        self.context.request_repaint();
        Ok(())
    }

    /// The visible float, else the focused tiled pane, if the window has
    /// a terminal at all.
    fn active_pane_opt(&self) -> Option<&TerminalPane> {
        if let Some(pane) = self.visible_float_pane() {
            Some(pane)
        } else {
            self.focused_id().and_then(|id| self.here(id))
        }
    }
    /// What the keys are read against: the active pane's state, if there
    /// is one, and the window's picker, which takes the keys a pane's
    /// would.
    pub(super) fn action_context(&self) -> crate::actions::ActionContext {
        let mut context = self.active_pane_opt().map_or_else(Default::default, |pane| pane.action_context());
        context.picker |= self.window_picker.is_some();
        // Its rows are every action: none is run by a key over it.
        context.palette |= matches!(&self.window_picker, Some(WindowPicker::Over(picker)) if picker.is_command_palette());
        context
    }
    fn show_error(&mut self, title: &str, error: String) {
        crate::error_log::error("terminal", title, &error);
        self.toasts.push_error(title.into(), error, 10000);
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
            closed_panes: Vec::new(),
            asks_as: crate::session::window_opened(),
            asked: Vec::new(),
            drawn: None,
            cells_differ: None,
            closing: Default::default(),
            workspaces: workspace::Workspaces::default(),
            command_label,
            reload_source,
            close_requested: false,
            peek: None,
            peek_rest: Default::default(),
            key_table: None,
            window_picker: None,
            picker_bindings,
            floating_padding,
            new_windows: 0,
            requests_posted: false,
            proxy,
            window,
            app,
        }
    }

    /// Creates a tiled or floating pane's terminal in the window's app,
    /// for a shell the daemon of `place` runs, with the configured pipe
    /// policy applied.
    fn create_pane(
        &self,
        gl: &glow::Context,
        start: &crate::session::Start,
        place: &crate::session::Place,
    ) -> Result<TerminalPane, String> {
        let pane =
            TerminalPane::create(&self.app, &self.context, gl, self.proxy.clone(), self.window, start, place)
                .map_err(|e| e.to_string())?;
        #[cfg(any(windows, unix))]
        pane.set_pipe_policy(&self.picker_bindings.pipe_policy);
        Ok(pane)
    }

    /// Where the current workspace's shells run, which is where a new pane
    /// of it is made.
    pub(super) fn current_place(&self) -> crate::session::Place {
        self.workspaces.current().map_or(crate::session::Place::Here, |w| w.place.clone())
    }

    /// Where a workspace's shells run.
    pub(super) fn place_of(&self, workspace: u64) -> crate::session::Place {
        let found = self.workspaces.iter().find(|w| w.id == workspace);
        found.map_or(crate::session::Place::Here, |w| w.place.clone())
    }

    /// `spawn` for a new shell, which starts where the active pane's shell
    /// is unless it names a directory: see `pane::beside`.
    fn beside_active(&self, spawn: pane::SpawnOptions) -> pane::SpawnOptions {
        let place = spawn.place.clone().unwrap_or_else(|| self.current_place());
        pane::beside(self.active_pane_opt(), spawn, &place)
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
        for pane in self.workspaces.iter_mut().flat_map(|w| w.terminals.values_mut()) {
            acquired |= pane.acquire_frame();
        }
        acquired |= self.acquire_peek_frames();
        acquired
    }

    /// The pane that gets input: the one the float that shows has focus
    /// on, else the tiled pane with focus.
    fn active_pane(&self) -> Option<workspace::PaneAt> {
        let shown = self.current()?;
        let group = shown.visible_float().map_or(shown.tiled(), |float| &float.arranged);
        Some(workspace::PaneAt { workspace: shown.id, pane: group.focused? })
    }
    /// The tiled pane with focus in the workspace the window shows.
    fn focused_tiled(&self) -> Option<workspace::PaneAt> {
        let shown = self.current()?;
        Some(workspace::PaneAt { workspace: shown.id, pane: shown.tiled().focused? })
    }
    fn run_picker_callback(&mut self, origin: workspace::PaneAt, gl: &glow::Context, ctx: &egui::Context) {
        let Some(pane) = self.terminal_mut(origin) else {
            return;
        };
        let Some(pane::PendingCallback {
            action,
            generation,
            from_copy,
        }) = pane.pending_callback.take()
        else {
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
        let bindings = self.picker_bindings.clone();
        if let Some(pane) = self.terminal_mut(origin) {
            pane.finish_picker_callback(
                result,
                generation,
                from_copy,
                action.accepted,
                ctx,
                &bindings,
            );
        }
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
                Some(target) => view.whose_float(target).map(Some).ok_or_else(|| NO_FLOAT.into()),
                None => Ok(view.current().and_then(|w| Some(FloatAt { workspace: w.id, float: w.layout.floats.last()?.id }))),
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
                if !self.ask_for_new_float(&spawn) {
                    return Err(workspace_ui::NOT_ASKED.into());
                }
                serde_json::Value::Null
            }
            Request::Toggle => {
                let Some(shown) = self.workspaces.current() else {
                    return Err(workspace_ui::NO_WORKSPACE.into());
                };
                let (id, last) = (shown.id, shown.layout.floats.last().map(|float| float.id));
                match (shown.layout.visible, last) {
                    (Some(_), _) => self.show_float(id, None),
                    (None, Some(last)) => self.show_float(id, Some(last)),
                    (None, None) => return self.floating_request(Request::Create(CreateOptions::default()), gl),
                }
                serde_json::Value::Null
            }
            Request::Restore(target) => {
                let at = meant(self, Some(target))?.ok_or(NO_FLOAT)?;
                self.show_float(at.workspace, Some(at.float));
                serde_json::to_value(describe(self, at)).unwrap()
            }
            Request::Get { target, workspace } => {
                let at = match workspace {
                    // In the workspace that is said, and no other.
                    Some(workspace) => {
                        let owner = self.workspaces.iter().find(|w| w.id == workspace).ok_or("workspace does not exist")?;
                        let float = match target {
                            Some(target) => self.whose_float(target).map(|at| at.float).filter(|float| owner.float(*float).is_some()),
                            None => owner.layout.floats.last().map(|float| float.id),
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
                let owner = self.workspaces.iter().find(|w| w.id == workspace).ok_or("workspace does not exist")?;
                // In the order they were made.
                let floats = owner.layout.made_first().into_iter();
                let described: Vec<Description> =
                    floats.filter_map(|float| describe(self, FloatAt { workspace, float: float.id })).collect();
                serde_json::to_value(described).unwrap()
            }
            Request::Close(target) => {
                if let Some(at) = meant(self, target)? {
                    if !self.close_floats([at]) {
                        return Err(workspace_ui::NOT_ASKED.into());
                    }
                }
                serde_json::Value::Null
            }
            Request::Float(pane) => {
                // The pane a script means by its number: see `whose`. The
                // float is not here to describe until its daemon says it
                // is.
                let at = u32::try_from(pane).ok().and_then(|pane| self.whose(pane)).ok_or("pane does not exist")?;
                self.float_tiled(at)?;
                serde_json::Value::Null
            }
            Request::Tile(target) => {
                let at = meant(self, target)?.ok_or(NO_FLOAT)?;
                let pane = self.tile_float(at)?;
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
            AppAction::RenameWorkspace { id, name } => self.rename_workspace(id, &name),
            AppAction::CreateWorkspaceIn(place, cwd) => {
                if let Err(error) = self.create_workspace_in(place, cwd) {
                    self.show_error("Workspace action failed", error);
                }
            }
            AppAction::RenameWorkspacePrompt(id) => self.rename_workspace_prompt(id, ctx),
            AppAction::DetachWorkspaceId(id) => {
                if let Err(error) = self.detach_workspace(id) {
                    self.show_error("Workspace action failed", error);
                }
            }
            AppAction::EndWorkspaceId(id) => self.end_workspace(id),
            AppAction::EndSession(held) => self.end_session(&held),
            AppAction::AttachSession(held) => {
                if let Err(error) = self.attach_session(&held) {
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
                        for pane in self.workspaces.iter_mut().flat_map(|w| w.terminals.values_mut()) {
                            pane.refresh_picker_font(ctx);
                        }
                    }
                    self.picker_bindings = std::rc::Rc::new(config.bindings);
                    #[cfg(any(windows, unix))]
                    {
                        let policy = &self.picker_bindings.pipe_policy;
                        for pane in self.workspaces.iter().flat_map(|w| w.terminals.values()) {
                            pane.set_pipe_policy(policy);
                        }
                    }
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
            AppAction::ApplyTheme(name) => match self.apply_theme(&name) {
                Ok(()) => self.show_notice("Theme applied", name),
                Err(error) => self.show_error("Could not apply theme", error),
            },
            AppAction::ShowMessages | AppAction::OpenErrorLog => self.show_messages(ctx),
            AppAction::NewWindow => {
                self.new_windows += 1;
            }
            AppAction::RestoreFloatingPane(id) => {
                // A row of the palette: one of the floats of the workspace
                // the window shows.
                let float = u32::try_from(id).ok().map(nterm_session::layout::GroupId);
                let shown = self.current().filter(|w| float.is_some_and(|float| w.float(float).is_some()));
                if let Some(shown) = shown.map(|w| w.id) {
                    self.show_float(shown, float);
                } else {
                    self.show_notice(
                        "Floating pane closed",
                        format!("Pane {id} is no longer available"),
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
                    self.active_pane()
                } else {
                    self.focused_tiled()
                };
                if let Some(lua_action) = lua_action {
                    let selection = origin
                        .and_then(|o| self.terminal_mut(o))
                        .map(|p| p.selected_text())
                        .unwrap_or_default();
                    let callback = lua_action.callback.clone();
                    let result = callback
                        .with_host(&mut |request| self.host_request(request, gl), || {
                            callback.call_action(selection)
                        });
                    if let Some(pane) = origin.and_then(|o| self.terminal_mut(o)) {
                        pane.finish_lua_action(result, ctx);
                    }
                } else {
                    let bindings = self.picker_bindings.clone();
                    if let Some(pane) = origin.and_then(|o| self.terminal_mut(o)) {
                        if let Some(entry) = entry {
                            pane.open_picker(ctx, entry, None, &bindings);
                        } else if let Some(definition) = quick_select {
                            pane.toggle_quick_select(definition);
                        } else {
                            pane.execute_action(&action, ctx);
                        }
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
    /// focus, which is framed when there are several.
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
    ) {
        let Some(floating) = self.visible_float() else {
            return;
        };
        // Also when its layout shows one of them at a time.
        let (shown, floating) = (floating.id, &floating.arranged);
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
                let painter = floating_ui.painter();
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
                style.paint_frame(painter, rect, overlay.is_none() && !several);
                painter.rect_filled(rect, style.corner_radius, palette.background);
                for (id, pane_rect) in panes {
                    if pane_rect.width() < 1.0 || pane_rect.height() < 1.0 {
                        continue;
                    }
                    if several {
                        let highlight = focus == Some(*id) && overlay.is_none();
                        inside.paint_frame(painter, *pane_rect, highlight);
                    }
                    if let Some(terminal) = self.here(*id) {
                        painter.add(egui::PaintCallback {
                            rect: style.content_rect(*pane_rect),
                            callback: terminal.paint_callback(),
                        });
                    }
                    // Where the pane sits among those the layout hides.
                    if hides_panes && focus == Some(*id) {
                        let (number, count) = (floating.pane_number(), floating.panes.len());
                        Self::paint_pane_dots(painter, *pane_rect, number, count);
                    }
                }
                // Where the float is among the workspace's, in the order
                // they were made.
                let made = self.current().map(|w| w.layout.made_first()).unwrap_or_default();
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
            crate::picker::config::Position::Cursor => self.active_pane_opt().and_then(|pane| pane.picker_cursor_row()),
            _ => None,
        };
        self.close_window_picker();
        let mut picker = Box::new(crate::picker::Picker::start_replacing(
            std::ptr::null_mut(),
            None,
            false,
            0,
            ctx.clone(),
            options,
            &self.picker_bindings.prompt_patterns,
            None,
        ));
        picker.cursor_row = cursor_row;
        picker.bind_search_wake(self.proxy.clone(), self.window.id);
        self.window_picker = Some(WindowPicker::Over(picker));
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
        let place = self.current_place();
        let elsewhere = place
            .name()
            .map(|name| crate::session::who_at(&place).unwrap_or_else(|| name.to_owned()));
        let mut status = match self.active_pane_opt() {
            Some(pane) => pane.status(&self.command_label),
            None => self.empty_status(),
        };
        if let Some(picker) = &self.window_picker {
            status.label = picker.picker().label();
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
        egui::Popup::menu(&menu_response).show(|ui| {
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
            let count = self.current().map_or(0, |w| w.layout.floats.len());
            let visible = self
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
        if let Some(connected) = status.pipe_status {
            let palette = crate::colors::palette();
            let color = if connected {
                palette.accent
            } else {
                palette.muted_text
            };
            let left = right_edge - 26.0 * scale;
            if left > label_rect.right() + 8.0 {
                let icon = egui::Rect::from_center_size(
                    egui::pos2(left + 13.0 * scale, rect.center().y + 1.0),
                    egui::vec2(26.0, 18.0) * scale,
                );
                let point = |x, y| icon.left_top() + egui::vec2(x, y) * scale;
                let stroke = egui::Stroke::new(1.5, color);
                // Two opposing arrows indicate bidirectional picker IPC.
                painter.line_segment([point(2.0, 6.0), point(24.0, 6.0)], stroke);
                painter.add(egui::Shape::line(
                    vec![point(20.0, 3.0), point(24.0, 6.0), point(20.0, 9.0)],
                    stroke,
                ));
                painter.line_segment([point(2.0, 12.0), point(24.0, 12.0)], stroke);
                painter.add(egui::Shape::line(
                    vec![point(6.0, 9.0), point(2.0, 12.0), point(6.0, 15.0)],
                    stroke,
                ));
                ui.interact(icon, ui.id().with("pipe_status"), egui::Sense::hover())
                    .on_hover_text(if connected {
                        "Picker pipe: client connected"
                    } else {
                        "Picker pipe: no client connected"
                    });
                right_edge = left - 12.0;
            }
        }
        // Reserve workspace controls immediately to the left of the pipe icon.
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
            self.active_pane_opt().is_some_and(|pane| pane.search_active()) && table.is_none();
        let detail = if table.is_some() {
            let (columns, rows) = self.active_pane_opt().map_or((0, 0), |pane| pane.grid_size());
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
        if searching {
            let search_rect = egui::Rect::from_min_max(
                egui::pos2(label_rect.right() + 8.0, rect.top()),
                egui::pos2(right_edge, rect.bottom()),
            );
            if let Some(p) = self.active_pane().and_then(|p| self.terminal_mut(p)) {
                p.show_search_bar(ui.ctx(), search_rect);
            }
        }
        self.workspace_bar(ui, workspace_rect);
        // Applied once `status` no longer borrows the active pane.
        self.close_requested |= close;
    }

    /// The window is closing. Panes that were closed lose their shells as
    /// usual; the ones still open keep theirs when the session daemon runs
    /// them.
    pub(crate) fn destroy(&mut self) {
        self.drop_peek();
        // Its workspaces are shown no more, and their daemons are told
        // the window has closed: other windows of this program keep the
        // connection up. One it asked for and has not heard of waits too.
        crate::session::window_closed(self.asks_as);
        for mut pane in self.closed_panes.drain(..) {
            pane.destroy();
        }
        for workspace in self.workspaces.iter_mut() {
            for (_, mut pane) in std::mem::take(&mut workspace.terminals) {
                pane.destroy();
            }
        }
    }
}

#[cfg(test)]
mod tests {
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
