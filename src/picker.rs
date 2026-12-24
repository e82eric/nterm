pub(crate) mod command;
pub(crate) mod config;
mod fed;
pub(crate) mod files;
pub(crate) mod font;
mod output;
mod page;
pub(crate) mod preview;
mod prompt;
#[cfg(test)]
mod drawn_tests;
#[cfg(test)]
mod shared_tests;
mod source;
pub(crate) mod wire;

use crate::ghostty_ffi::{self, SnapshotCell, SnapshotCellRange};
use crate::grid::{Painter, PainterFactory};
use crate::terminal::HeldCopies;
pub(crate) use fed::{Accept, Fed};
pub(crate) use output::Output;
pub(crate) use page::Page;
pub(crate) use prompt::Prompt;
use source::PickerSource;
pub(crate) use source::{FolderRows, Inside};
use std::rc::Rc;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

type Items = nfm_search_core::store::StreamingItemSnapshotWithPayload<SnapshotCellRange>;

/// The pane's terminal, frozen, which a scrollback picker reads its rows
/// from: see `Picker::give`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct TerminalCopy {
    pub(crate) generation: u64,
    /// How many rows it has, history included.
    pub(crate) rows: u64,
}
const RESULT_ROWS: usize = 7;
/// About how many rows a picker takes besides its results and its preview:
/// the query, the column headings and the gaps between the parts.
const FRAME_ROWS: usize = 4;

/// Ghostty owns source readers, terminal snapshots and Lua callbacks.
/// The shared NFM control owns query input, streaming search and picker drawing.
pub(crate) struct Picker {
    context: egui::Context,
    keys: Vec<config::PickerKey>,
    shared: nfm_egui::Picker<source::Snapshot>,
    sort: nfm_search_core::search::SearchSortMode,
    accept_on_click: bool,
    pub(crate) cursor_row: Option<u32>,
    position: config::Position,
    pub(crate) scope: config::Scope,
    anchor_bounds: Option<egui::Rect>,
    pub(crate) generation: Option<u64>,
    pub(crate) typography: font::Typography,
    /// What draws the text of its previews, once it has been shown: see
    /// `draw_with`.
    painter: Option<Rc<Painter>>,
    command_preview: Option<preview::CommandPreview>,
    resolved_preview: Option<preview::ResolvedPreview>,
    snapshot_preview: Option<Arc<preview::SnapshotPreview>>,
    /// The selected row's action and where its preview was last drawn, for
    /// rows that run actions.
    previewed: Option<(crate::actions::AppAction, egui::Rect)>,
    callback: Option<std::rc::Rc<crate::lua_callbacks::Callback>>,
    request_params: std::collections::BTreeMap<String, String>,
    enter_action: config::EnterAction,
    /// See `config::Options::accept`.
    app_accept: Option<config::AppAccept>,
    source: PickerSource,
    split_parent: Option<(PickerSource, String)>,
    split_parent_presentation: Option<(
        config::Position,
        usize,
        usize,
        bool,
        nfm_egui::PreviewLineNumbers,
    )>,
    pub(crate) builtin_pickers: config::BuiltinPickers,
    result_rows: usize,
    preview_rows: usize,
    /// See `config::Options::layout`.
    layout: Option<config::Layout>,
    /// See `config::Options::height`.
    height: Option<f32>,
    line_split: bool,
    /// Overrides the source's label; see `config::Options::label`.
    label: Option<&'static str>,
    /// Where a scrollback picker is given the pane's terminal, until it is:
    /// see `give`. None for any other picker.
    terminal: Option<std::sync::mpsc::Sender<Result<TerminalCopy, String>>>,
    /// The pane's held copies, which a scrollback picker reads; none over
    /// the window.
    copies: Option<HeldCopies>,
    #[cfg(test)]
    session_id: u64,
    error: Arc<std::sync::Mutex<Option<String>>>,
}

/// What a page reports the user did, for the pane to act on.
pub(crate) enum Action {
    Execute(crate::actions::AppAction),
    /// As `Execute`, but the pages stay as they are, as they do through a
    /// copy. Once done, the picker is given its rows again and says `said`.
    Stay { action: crate::actions::AppAction, said: Option<String> },
    /// Run a Lua action.
    Custom(CustomAction),
    /// Escape: leave this page for the one beneath.
    Cancel,
    /// A result was accepted and nothing more comes of it: end the pickers.
    Close,
    Navigate(SnapshotCell),
    SendInput(String),
}
/// A Lua action and the item it runs with.
#[derive(Clone)]
pub(crate) struct CustomAction {
    pub(crate) callback: std::rc::Rc<crate::lua_callbacks::Callback>,
    /// The item as shown.
    pub(crate) text: String,
    /// The item is a path from a file source.
    pub(crate) filesystem: bool,
    /// Where the item is in the terminal snapshot, if it came from there.
    pub(crate) range: Option<SnapshotCellRange>,
    /// The item's value, which is not always what is shown.
    pub(crate) value: String,
    pub(crate) params: std::collections::BTreeMap<String, String>,
    /// The action came of accepting a result, as opposed to a key's action
    /// or text entered at a prompt. That ends the pickers unless the action
    /// shows a page.
    pub(crate) accepted: bool,
}
impl Picker {
    /// Give a scrollback picker the pane's terminal, `copy`, or why it did
    /// not come: it lists nothing until then, and then lists its rows, or
    /// says why. Once only.
    pub(crate) fn give(&mut self, copy: Result<TerminalCopy, String>) {
        let Some(terminal) = self.terminal.take() else {
            return;
        };
        if let Ok(copy) = &copy {
            self.generation = Some(copy.generation);
        }
        let _ = terminal.send(copy);
    }
    /// Have the text of its previews drawn as a terminal's is, from now on.
    pub(crate) fn draw_with(&mut self, painter_factory: &PainterFactory) {
        if self.painter.is_none() {
            let painter = painter_factory.painter();
            self.shared.set_page_painter(Some(painter.clone()));
            self.painter = Some(painter);
        }
    }
    pub(crate) fn surrender_focus(&self) {
        self.context.memory_mut(|memory| {
            if let Some(id) = memory.focused() {
                memory.surrender_focus(id);
            }
        });
        self.context.request_repaint();
    }
    /// Give a picker of workspaces or sessions its rows again, keeping what
    /// is typed in it and where the selection is in the list, whatever row
    /// comes to be there. Rows that are what it has are left alone; returns
    /// whether they were not.
    pub(crate) fn set_entries(
        &mut self,
        ctx: &egui::Context,
        entries: Vec<crate::actions::Entry>,
    ) -> bool {
        if !self.source.set_entries(entries) {
            return false;
        }
        if self.source.members().is_some() {
            // Its rows are one member of it. The folders after them are
            // another, which is left as it is: found no further again.
            self.shared.replace_member(ctx, 0, self.source.provider());
            return true;
        }
        let query = self.shared.query().to_owned();
        self.shared.replace_source(ctx, self.source.provider(), query);
        true
    }
    /// Have a picker of workspaces list, after its rows, the folders of
    /// `place` given to what this returns, each lot in place of the last.
    /// It has had a member for them from the start, so nothing else in it
    /// changes.
    pub(crate) fn list_folders(
        &mut self,
        place: crate::session::Place,
    ) -> Option<Arc<source::FolderRows>> {
        let folders = self.source.list_folders(place)?;
        // A folder's row shows what is in the folder, as the picker's own
        // preview: it is scrolled, focused and copied from as any is. A
        // row of the picker's own has none, and the window draws there.
        let rows = folders.clone();
        let provider = move |request: nfm_egui::PreviewRequest<source::Candidate>, cancel: nfm_egui::Cancellation| {
            let selected = &request.selection;
            let searched = selected.source_snapshot::<source::Snapshot>();
            let inside = rows.preview(searched.as_deref(), selected.item.node_index, &|| cancel.is_cancelled())?;
            Ok(inside.map_or(nfm_egui::Preview::Empty, nfm_egui::Preview::Text))
        };
        self.shared.set_preview_provider(&self.context, Arc::new(provider));
        Some(folders)
    }
    /// What is typed in it.
    pub(crate) fn typed(&self) -> &str {
        self.shared.query()
    }
    /// Have the window it is shown in drawn whenever one of its searches
    /// has found something. They run on threads of their own, where asking
    /// the egui context for a repaint reaches no window (see
    /// `session::set_ui`), so what was found would wait for the next key.
    pub(crate) fn bind_search_wake(
        &self,
        proxy: egui_winit::winit::event_loop::EventLoopProxy<crate::app::UserEvent>,
        window_id: egui_winit::winit::window::WindowId,
    ) {
        self.shared.set_search_wake_callback(Arc::new(move |_| {
            let _ = proxy.send_event(crate::app::UserEvent::PickerWake { window_id });
        }));
    }
    pub(crate) fn is_command_palette(&self) -> bool {
        self.source.is_command_palette()
    }
    pub(crate) fn label(&self) -> &'static str {
        if self.line_split {
            "LINE SPLIT PICKER"
        } else {
            self.label.unwrap_or_else(|| self.source.label())
        }
    }
    /// Starts a picker with no prompt patterns, so a `prompts` source lists
    /// only OSC 133 marked commands: a line split's, and a test's. A pane
    /// and the window use `start_replacing`.
    pub(crate) fn start(
        copies: Option<HeldCopies>,
        generation: Option<u64>,
        ctx: egui::Context,
        options: config::Options,
    ) -> Self {
        Self::start_replacing(
            copies,
            generation,
            ctx,
            options,
            &crate::config::prompts::Patterns::none(),
            None,
        )
    }

    pub(crate) fn start_replacing(
        copies: Option<HeldCopies>,
        generation: Option<u64>,
        ctx: egui::Context,
        mut options: config::Options,
        prompt_patterns: &crate::config::prompts::Patterns,
        previous: Option<Self>,
    ) -> Self {
        static NEXT_ID: AtomicU64 = AtomicU64::new(1);
        let session_id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let initial_query: String = options
            .params
            .get("query")
            .map(|query| query.chars().take(4096).collect())
            .unwrap_or_default();
        // A scrollback picker reads the pane's terminal, which it is given:
        // see `give`.
        let (terminal, copy) = if options.source.reads_terminal() {
            let (terminal, copy) = std::sync::mpsc::channel();
            (Some(terminal), Some(copy))
        } else {
            (None, None)
        };
        let (source, error) = PickerSource::start(
            copies,
            copy,
            ctx.clone(),
            &mut options,
            prompt_patterns,
        );
        let preview_rows = options
            .layout
            .as_ref()
            .and_then(config::Layout::preview_rows)
            .unwrap_or_else(|| {
                options.preview.as_ref().map_or(12, |preview| match preview {
                    config::Preview::Scrollback { rows, .. } => *rows,
                    _ => 12,
                })
            });
        let sort = options.sort.mode();
        let line_numbers = options
            .preview
            .as_ref()
            .and_then(config::Preview::line_numbers)
            .unwrap_or_default()
            .style();
        let result_rows = options.result_rows;
        let label = options.label.unwrap_or_else(|| source.label());
        let accept_on_click = label == "GHOSTTY THEMES";
        let config = nfm_egui::PickerConfig {
            title: label.into(),
            initial_query: initial_query.clone(),
            result_rows,
            accept_on_click,
            preview_rows,
            preview_visible: options.preview_visible,
            preview_line_numbers: line_numbers,
            sort: options.sort.mode(),
            ..Default::default()
        };
        // A picker of more than one source, as of workspaces and the
        // folders after them, is made of them all.
        let id = ("nterm-picker", session_id);
        let mut shared = match source.members() {
            Some(members) => nfm_egui::Picker::new_union(id, &ctx, members, config),
            None => nfm_egui::Picker::new(id, &ctx, source.provider(), config),
        };
        let mut painter = None;
        if let Some(mut previous) = previous {
            // NFM's source replacement retains presented rows and rejects stale
            // selections. Recreate the control if its immutable settings differ.
            if previous.sort == sort && previous.accept_on_click == accept_on_click {
                std::mem::swap(&mut shared, &mut previous.shared);
                // Which it draws its previews with.
                painter = previous.painter.take();
                match source.members() {
                    Some(members) => shared.replace_sources(&ctx, members, initial_query),
                    None => shared.replace_source(&ctx, source.provider(), initial_query),
                }
                shared.set_presentation(result_rows, preview_rows, options.preview_visible);
                shared.set_preview_line_numbers(line_numbers);
                shared.set_external_preview(false);
                shared.set_preview_provider(
                    &ctx,
                    Arc::new(|_: nfm_egui::PreviewRequest<source::Candidate>, _| {
                        Ok(nfm_egui::Preview::Empty)
                    }),
                );
            }
        }
        let snapshot_preview =
            if matches!(options.preview, Some(config::Preview::Scrollback { .. })) {
                let reader = Arc::new(preview::SnapshotPreview::new(source.document()));
                let provider = preview::scrollback_provider(reader.clone());
                shared.set_preview_provider(&ctx, Arc::new(provider));
                Some(reader)
            } else {
                None
            };
        let complete_preview = match &options.preview {
            Some(config::Preview::Text {
                text, wrap: true, ..
            }) => Some((text.clone(), true)),
            Some(config::Preview::Ansi { text, .. }) => Some((text.clone(), false)),
            _ => None,
        };
        let nfm_preview = snapshot_preview.is_some() || complete_preview.is_some();
        if let Some((text, plain)) = complete_preview {
            let value = source.preview_value_resolver();
            shared.set_preview_provider(
                &ctx,
                Arc::new(nfm_egui::byte_preview::BytePreviewProvider::new(
                    move |selection, _| {
                        let text = text.replace("{item}", &value(selection));
                        let text = if plain {
                            text.chars()
                                .filter(|ch| *ch == '\n' || *ch == '\t' || !ch.is_control())
                                .collect::<String>()
                        } else {
                            text
                        };
                        Ok(nfm_egui::byte_preview::ByteDocument::complete(
                            text.into_bytes(),
                        ))
                    },
                )),
            );
        }
        if let Some(config::Preview::Text {
            text, wrap: false, ..
        }) = &options.preview
        {
            let text = text.clone();
            let value = source.preview_value_resolver();
            shared.set_preview_provider(
                &ctx,
                Arc::new(
                    move |request: nfm_egui::PreviewRequest<source::Candidate>, _| {
                        let text = text.replace("{item}", &value(&request.selection));
                        if text.len() > 10 * 1024 * 1024 {
                            return Err("Text preview exceeds configured byte limit".into());
                        }
                        Ok(nfm_egui::Preview::Text(
                            text.chars()
                                .filter(|ch| *ch == '\n' || *ch == '\t' || !ch.is_control())
                                .collect(),
                        ))
                    },
                ),
            );
        }
        shared.set_external_preview(
            options.preview.is_some()
                && !nfm_preview
                && !matches!(
                    options.preview,
                    Some(config::Preview::Text { .. })
                ),
        );
        let resolved_preview = match &options.preview {
            Some(source @ config::Preview::Dynamic { .. }) => {
                Some(preview::ResolvedPreview::new(source.clone()))
            }
            _ => None,
        };
        let command_preview = match options.preview {
            Some(source @ config::Preview::Command { .. }) => {
                Some(preview::CommandPreview::new(source))
            }
            _ => None,
        };
        Self {
            context: ctx.clone(),
            keys: options.keys,
            shared,
            cursor_row: None,
            position: options.position,
            layout: options.layout,
            scope: options.scope,
            anchor_bounds: None,
            generation,
            typography: font::Typography::default(),
            painter,
            snapshot_preview,
            previewed: None,
            command_preview,
            resolved_preview,
            callback: options.callback,
            sort,
            accept_on_click,
            request_params: options.params,
            enter_action: options.enter_action,
            app_accept: options.accept,
            source,
            split_parent: None,
            split_parent_presentation: None,
            builtin_pickers: config::BuiltinPickers::default(),
            result_rows,
            preview_rows,
            height: options.height,
            line_split: false,
            label: options.label,
            terminal,
            copies,
            #[cfg(test)]
            session_id,
            error,
        }
    }
    /// Returns true when resize must close an unfinished native capture.
    pub(crate) fn prepare_snapshot_resize(&mut self) -> bool {
        if !self.source.is_scrollback() {
            return false;
        }
        let loading = self.source.document().get().is_none()
            || self
                .split_parent
                .as_ref()
                .is_some_and(|(parent, _)| parent.document().get().is_none());
        if loading {
            self.source.stop_scrollback_reader();
            if let Some((parent, _)) = &mut self.split_parent {
                parent.stop_scrollback_reader();
            }
        } else {
            self.shared.reset_preview_layout(&self.context);
        }
        loading
    }

    pub(crate) fn set_cursor_scroll_padding(&mut self, rows: u32) {
        self.shared.set_cursor_scroll_padding(rows);
    }

    fn appearance(&self, ctx: &egui::Context) -> nfm_egui::Appearance {
        appearance(&self.typography, self.painter.as_deref(), ctx)
    }
    fn placement(&self, ctx: &egui::Context, bounds: egui::Rect) -> nfm_egui::Placement {
        placement(
            self.position,
            // The page that breaks a line is laid out as `line_break` says.
            self.layout.as_ref().filter(|_| !self.line_split),
            self.cursor_row,
            self.anchor_bounds,
            cell(&self.typography, ctx),
            bounds,
        )
    }
    #[cfg(test)]
    pub(crate) fn show(&mut self, ctx: &egui::Context, bottom_margin: f32) -> Option<Action> {
        let mut bounds = ctx.content_rect();
        bounds.max.y -= bottom_margin;
        self.show_in_bounds(ctx, bounds)
    }
    #[cfg(test)]
    pub(crate) fn show_in_bounds(
        &mut self,
        ctx: &egui::Context,
        bounds: egui::Rect,
    ) -> Option<Action> {
        self.show_in_bounds_mode(ctx, bounds, true)
    }
    /// The action of the row whose preview is showing, and the preview's
    /// rectangle, as of the last frame drawn.
    pub(crate) fn previewed(&self) -> Option<&(crate::actions::AppAction, egui::Rect)> {
        self.previewed.as_ref()
    }
    pub(crate) fn show_scoped(
        &mut self,
        ctx: &egui::Context,
        pane: egui::Rect,
        workspace: Option<egui::Rect>,
        interactive: bool,
    ) -> Option<Action> {
        self.anchor_bounds = Some(pane);
        let bounds = if self.scope == config::Scope::Workspace {
            workspace.unwrap_or(pane)
        } else {
            pane
        };
        self.show_in_bounds_mode(ctx, bounds, interactive)
    }
    #[cfg(test)]
    pub(crate) fn show_background_in_bounds(&mut self, ctx: &egui::Context, bounds: egui::Rect) {
        self.show_in_bounds_mode(ctx, bounds, false);
    }
    fn selected_range(&self, candidate: &source::Candidate) -> Option<SnapshotCellRange> {
        if self.source.is_scrollback() {
            let range = candidate.range?;
            let Some(logical) = self.source.logical_range(range) else {
                *self.error.lock().unwrap() = Some("Scrollback document unavailable".into());
                return None;
            };
            let generation = self.generation?;
            let resolved = self.copies.and_then(|copies| copies.resolve_logical_range(generation, logical));
            if resolved.is_some() {
                resolved
            } else {
                *self.error.lock().unwrap() = Some("Unable to resolve scrollback selection".into());
                None
            }
        } else {
            None
        }
    }
    fn show_in_bounds_mode(
        &mut self,
        ctx: &egui::Context,
        bounds: egui::Rect,
        interactive: bool,
    ) -> Option<Action> {
        let appearance = self.appearance(ctx);
        // A row command's key is bound to it as it is numbered below.
        let row_keys = self.source.row_commands().iter().enumerate().filter_map(|(at, command)| {
            let (modifiers, key) = command.key()?;
            Some(nfm_egui::PickerBinding {
                trigger: nfm_egui::PickerTrigger::Key(key),
                modifiers,
                action: nfm_egui::PickerAction::Custom(self.keys.len() + at),
                description: None,
            })
        });
        let bindings: Vec<_> = self
            .keys
            .iter()
            .enumerate()
            .map(|(action, binding)| nfm_egui::PickerBinding {
                trigger: match binding.trigger {
                    config::BindingTrigger::Key(key) => nfm_egui::PickerTrigger::Key(key),
                    config::BindingTrigger::DoubleClick => nfm_egui::PickerTrigger::DoubleClick,
                },
                modifiers: binding.mods,
                action: nfm_egui::PickerAction::Custom(action),
                description: Some(binding.description.clone()),
            })
            .chain(row_keys)
            .collect();
        self.shared.set_bindings(bindings);
        // Numbered after the keys' actions, which is how one is told from
        // the other when it is chosen. One that asks for text is a
        // question, asked among the commands: see `row_answer`.
        let (mut commands, mut questions) = (Vec::new(), Vec::new());
        for (at, command) in self.source.row_commands().iter().enumerate() {
            let action = match command.asks() {
                Some((prompt, placeholder)) => {
                    questions.push(nfm_egui::PickerQuestion {
                        prompt: prompt.into(),
                        placeholder: placeholder.into(),
                        initial: String::new(),
                    });
                    nfm_egui::PickerAction::Ask(questions.len() - 1)
                }
                None => nfm_egui::PickerAction::Custom(self.keys.len() + at),
            };
            commands.push(nfm_egui::PickerCommand {
                action,
                title: command.title().into(),
                scope: nfm_egui::CommandScope::Selection,
            });
        }
        self.shared.set_commands(commands);
        self.shared.set_questions(questions);
        if interactive && !self.shared.keybinding_help_visible() && self.source.is_scrollback() {
            if self.split_parent.is_some()
                && ctx.input_mut(|input| {
                    input.consume_key(egui::Modifiers::ALT, egui::Key::ArrowLeft)
                })
            {
                let (source, query) = self.split_parent.take().expect("line split parent");
                self.shared.replace_source(ctx, source.provider(), query);
                self.source = source;
                self.line_split = false;
                if let Some((position, results, previews, visible, line_numbers)) =
                    self.split_parent_presentation.take()
                {
                    self.position = position;
                    self.result_rows = results;
                    self.preview_rows = previews;
                    self.shared.set_presentation(results, previews, visible);
                    self.shared.set_preview_line_numbers(line_numbers);
                }
                self.refresh_scrollback_preview(ctx);
            } else if !self.line_split
                && ctx.input_mut(|input| input.consume_key(egui::Modifiers::CTRL, egui::Key::B))
            {
                if let Some(selection) = self.shared.selection() {
                    if let (Some(generation), Some(range)) =
                        (self.generation, self.selected_range(&selection.item))
                    {
                        let Some((copies, view)) =
                            self.copies.and_then(|copies| Some((copies, copies.view(generation)?)))
                        else {
                            *self.error.lock().unwrap() = Some("Snapshot unavailable".into());
                            return None;
                        };
                        match PickerSource::split_line(
                            copies,
                            generation,
                            range.start.y,
                            view.total_rows,
                            view.columns as usize,
                        ) {
                            Ok(source) => {
                                self.enter_line_split(ctx, source);
                            }
                            Err(error) => *self.error.lock().unwrap() = Some(error),
                        }
                    }
                }
            }
        }
        self.shared.set_error(self.error.lock().unwrap().clone());
        if let Some(part) = self.height {
            // The preview gets the rows the results and the picker's own
            // lines leave of that part of the bounds.
            let rows = (bounds.height() * part / self.typography.row_height.max(1.0)) as usize;
            let rows = rows.saturating_sub(self.result_rows + FRAME_ROWS).max(4);
            // Those are as tall as the list's, and a preview has more of its
            // own in as much room.
            let typography = &appearance.typography;
            let rows = (rows as f32 * typography.preview_row_height(ctx) / typography.page_row(ctx)).round() as usize;
            if rows != self.preview_rows {
                self.preview_rows = rows;
                let visible = self.shared.preview_visible();
                self.shared.set_presentation(self.result_rows, rows, visible);
            }
        }
        let output = self
            .shared
            .show(ctx, self.placement(ctx, bounds), &appearance, !interactive);
        let selection = output.selection();
        self.previewed = match (output.preview_rect, &selection) {
            (Some(rect), Some(selection)) if !self.shared.is_closed() => self
                .source
                .application_action(selection.item.node_index)
                .map(|action| (action, rect)),
            // While a new query runs the picker keeps the old rows painted
            // but names no selection. Keep what was drawn for the old one
            // until the new results say what is selected.
            (Some(rect), None) if output.busy && !self.shared.is_closed() => {
                self.previewed.take().map(|(action, _)| (action, rect))
            }
            _ => None,
        };
        if let Some(preview) = &mut self.resolved_preview {
            if output.preview_rect.is_some() && !self.shared.is_closed() {
                if let Some(selection) = selection {
                    let value = self.source.accepted_value(selection.item.node_index, &selection.text);
                    preview.prepare(
                        ctx,
                        &mut self.shared,
                        selection,
                        &value,
                        self.source.is_filesystem(),
                        &self.request_params,
                    );
                }
            }
        }
        if let Some(preview) = &mut self.command_preview {
            if output.preview_rect.is_some() && !self.shared.is_closed() {
                if let Some(selection) = selection {
                    let value = self.source.accepted_value(selection.item.node_index, &selection.text);
                    preview.prepare(
                        ctx,
                        &mut self.shared,
                        selection,
                        &value,
                        self.source.is_filesystem(),
                        &self.request_params,
                    );
                }
            }
        }
        match output.event {
            Some(nfm_egui::PickerEvent::Cancelled) => Some(Action::Cancel),
            Some(nfm_egui::PickerEvent::Accepted(selection)) => self.accept(selection),
            Some(nfm_egui::PickerEvent::CustomAction { action, selection }) => {
                match action.checked_sub(self.keys.len()) {
                    None => self
                        .keys
                        .get(action)
                        .and_then(|binding| self.invoke_callback(binding.action.clone(), selection)),
                    Some(at) => self.row_command(at, selection),
                }
            }
            Some(nfm_egui::PickerEvent::Answered { ask, text, selection }) => self.row_answer(ask, text, selection),
            None => None,
        }
    }
    /// What was typed for the question `ask`, which is the row command
    /// that asks for text and is that far among those that do: done to the
    /// row the question was about.
    fn row_answer(
        &self,
        ask: usize,
        text: String,
        selection: nfm_egui::Selection<source::Candidate>,
    ) -> Option<Action> {
        let found = selection.item.node_index;
        let command = *self.source.row_commands().iter().filter(|command| command.asks().is_some()).nth(ask)?;
        let row = self.source.entry(found)?;
        Some(Action::Execute(command.answered(&row, text)?))
    }
    /// One of the source's row commands, chosen for the selected row. One
    /// that has nothing to do with that row leaves the picker as it is.
    fn row_command(
        &self,
        at: usize,
        selection: nfm_egui::Selection<source::Candidate>,
    ) -> Option<Action> {
        let found = selection.item.node_index;
        let command = *self.source.row_commands().get(at)?;
        let row = self.source.entry(found)?;
        let action = command.of(&row)?;
        Some(match command.keeps_picker() {
            true => Action::Stay { action, said: command.done(&row) },
            false => Action::Execute(action),
        })
    }
    /// Say `text` over the results for a moment, as a copy is confirmed.
    pub(crate) fn notify(&mut self, ctx: &egui::Context, text: String) {
        self.shared.notify(ctx, text);
    }
    fn invoke_callback(
        &self,
        callback: std::rc::Rc<crate::lua_callbacks::Callback>,
        selection: nfm_egui::Selection<source::Candidate>,
    ) -> Option<Action> {
        let range = self.selected_range(&selection.item);
        if self.source.is_scrollback() && range.is_none() {
            return None;
        }
        let value = self.source.accepted_value(selection.item.node_index, &selection.text);
        Some(Action::Custom(CustomAction {
            callback,
            text: selection.text,
            filesystem: self.source.is_filesystem(),
            range,
            value,
            params: self.request_params.clone(),
            // A key's action leaves the picker as it is.
            accepted: false,
        }))
    }
    fn accept(&self, selection: nfm_egui::Selection<source::Candidate>) -> Option<Action> {
        let unmoved = selection.index == 0 && selection.member == 0;
        let found = selection.item.node_index;
        if let Some(action) = self.source.application_action(found) {
            return Some(Action::Execute(action));
        }
        let value = self.source.accepted_value(found, &selection.text);
        if let Some(make) = &self.app_accept {
            // Enter before anything is typed or selected takes what is
            // offered, which is no row.
            let offered = unmoved && self.shared.query().is_empty();
            return Some(Action::Execute(make((!offered).then_some(value))));
        }
        let needs_position =
            self.callback.is_some() || matches!(self.enter_action, config::EnterAction::Navigate);
        let range = if needs_position {
            self.selected_range(&selection.item)
        } else {
            None
        };
        if needs_position && self.source.is_scrollback() && range.is_none() {
            return None;
        }
        if let Some(callback) = &self.callback
            && !self.line_split
        {
            return Some(Action::Custom(CustomAction {
                callback: callback.clone(),
                text: selection.text,
                filesystem: self.source.is_filesystem(),
                range,
                value,
                params: self.request_params.clone(),
                accepted: true,
            }));
        }
        match if self.line_split {
            config::EnterAction::SendInput
        } else {
            self.enter_action
        } {
            config::EnterAction::Navigate => range.map(|r| Action::Navigate(r.start)),
            config::EnterAction::SendInput => Some(Action::SendInput(value)),
            config::EnterAction::Close => Some(Action::Close),
        }
    }
    fn enter_line_split(&mut self, ctx: &egui::Context, source: PickerSource) {
        self.split_parent_presentation = Some((
            self.position,
            self.result_rows,
            self.preview_rows,
            self.shared.preview_visible(),
            self.shared.preview_line_numbers(),
        ));
        let query = self.shared.query().to_owned();
        self.shared.replace_source(ctx, source.provider(), "");
        let parent = std::mem::replace(&mut self.source, source);
        self.split_parent = Some((parent, query));
        self.line_split = true;
        self.apply_line_break_presentation();
        self.refresh_scrollback_preview(ctx);
    }
    fn apply_line_break_presentation(&mut self) {
        let settings = self.builtin_pickers.line_break;
        // Built-in defaults are independent of the parent scrollback picker.
        self.position = settings.position.unwrap_or(config::Position::Bottom);
        self.result_rows = settings.result_rows.unwrap_or(RESULT_ROWS);
        self.preview_rows = settings.preview_rows.unwrap_or(12);
        self.shared.set_presentation(
            self.result_rows,
            self.preview_rows,
            settings.preview_visible.unwrap_or(true),
        );
        self.shared
            .set_preview_line_numbers(settings.preview_line_numbers.unwrap_or_default().style());
    }
    fn refresh_scrollback_preview(&mut self, ctx: &egui::Context) {
        if let Some(previous) = self.snapshot_preview.take() {
            previous.close();
        }
        // A splitter created after resize uses current native coordinates;
        // its retained parent's document may describe an older layout.
        let document = self.source.document();
        let reader = Arc::new(preview::SnapshotPreview::new(document));
        let provider = preview::scrollback_provider(reader.clone());
        self.snapshot_preview = Some(reader);
        self.shared.set_preview_provider(ctx, Arc::new(provider));
        self.shared.set_external_preview(false);
    }

    pub(crate) fn start_line_split(
        copies: HeldCopies,
        generation: u64,
        view: ghostty_ffi::SnapshotView,
        row: u64,
        ctx: egui::Context,
        builtin_pickers: config::BuiltinPickers,
    ) -> Result<Self, String> {
        let source = PickerSource::split_line(
            copies,
            generation,
            row,
            view.total_rows,
            view.columns as usize,
        )?;
        // An empty source avoids starting a whole-scrollback scan. The completed
        // split source uses the same frozen snapshot and preview lifetime.
        let mut picker = Self::start(
            Some(copies),
            Some(generation),
            ctx.clone(),
            config::Options {
                keys: Vec::new(),
                source: config::Source::CommandPalette(vec![]),
                preview: Some(config::Preview::Scrollback {
                    rows: 12,
                    line_numbers: None,
                }),
                enter_action: config::EnterAction::SendInput,
                ..Default::default()
            },
        );
        picker.shared.replace_source(&ctx, source.provider(), "");
        picker.source = source;
        picker.line_split = true;
        picker.builtin_pickers = builtin_pickers;
        picker.apply_line_break_presentation();
        Ok(picker)
    }
}

/// The terminal's colors and a page's font, as a page's look. The cells of
/// what `painter` draws are the terminal's, on whole pixels, whoever draws
/// them. A picker's list and what is typed have rows of their own height.
pub(crate) fn appearance(typography: &font::Typography, painter: Option<&Painter>, ctx: &egui::Context) -> nfm_egui::Appearance {
    let p = crate::colors::palette();
    let page_cell = painter.and_then(|painter| painter.cell(ctx.pixels_per_point()));
    nfm_egui::Appearance {
        palette: nfm_egui::Palette {
            background: p.panel_background,
            text: p.text,
            muted: p.muted_text,
            selection_background: p.selection_background,
            selection_text: p.selection_text,
            preview_selection_background: nfm_egui::Palette::default().preview_selection_background,
            match_highlight: p.picker_match_highlight.unwrap_or(p.match_highlight),
            divider: p.border,
            error: p.error,
            accent: p.accent,
            copy_cursor_background: p.copy_cursor_background,
            success: p.success,
            search_match_background: Some(p.search_match_background),
            search_match_text: Some(p.search_match_text),
            search_active_background: Some(p.match_highlight),
            search_active_text: Some(p.background),
            yank_background: p.yank_background,
            cursor_line_background: Some(p.cursor_line_background),
            cursor_line_text: Some(p.cursor_line_text),
        },
        typography: nfm_egui::Typography {
            normal: typography.font.clone(),
            bold: typography.matched_font.clone(),
            row_height: typography.row_height,
            page_row_height: page_cell.map(|cell| cell.y),
            cell_width: page_cell.unwrap_or_else(|| cell(typography, ctx)).x,
        },
    }
}
/// The size of one cell of a page's text.
fn cell(typography: &font::Typography, ctx: &egui::Context) -> egui::Vec2 {
    let advance = || ctx.fonts_mut(|fonts| fonts.glyph_width(&typography.font, 'M'));
    egui::vec2(typography.cell_width.unwrap_or_else(advance).max(1.0), typography.row_height)
}
/// Where a page goes in `bounds`. A `Cursor` position is beneath the
/// terminal row `cursor_row` of `anchor_bounds`, and at the bottom without
/// one. With a `layout`, it is inside the padding that leaves, with no
/// margin of its own, and takes all of that when the layout's preview
/// fills it. `cell` is the size of one cell of the page's text.
fn placement(
    position: config::Position,
    layout: Option<&config::Layout>,
    cursor_row: Option<u32>,
    anchor_bounds: Option<egui::Rect>,
    cell: egui::Vec2,
    bounds: egui::Rect,
) -> nfm_egui::Placement {
    let row_height = cell.y;
    let padding = layout.and_then(|layout| layout.padding);
    let mut placement =
        nfm_egui::Placement::new(padding.map_or(bounds, |padding| padding.within(bounds, cell)));
    if padding.is_some() {
        placement.margin = 0.0;
    }
    placement.position = match position {
        _ if layout.is_some_and(config::Layout::fills) => nfm_egui::Position::FullPane,
        config::Position::Top => nfm_egui::Position::Top,
        config::Position::Center => nfm_egui::Position::Center,
        config::Position::Bottom => nfm_egui::Position::Bottom,
        config::Position::FullPane => nfm_egui::Position::FullPane,
        config::Position::Cursor if cursor_row.is_some() => nfm_egui::Position::Cursor,
        config::Position::Cursor => nfm_egui::Position::Bottom,
    };
    placement.anchor = cursor_row.map(|row| {
        let anchor_bounds = anchor_bounds.unwrap_or(bounds);
        egui::pos2(
            anchor_bounds.center().x,
            anchor_bounds.top() + (row as f32 + 1.0) * row_height,
        )
    });
    placement
}

impl Drop for Picker {
    fn drop(&mut self) {
        if let Some(reader) = &self.snapshot_preview {
            reader.close();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nfm_egui::copy_mode::TextRow;
    use nfm_search_core::{
        fuzzy_search_session::FuzzySearchSession, snapshot_store::SnapshotStore,
        store::PublishingStreamingItemStoreWithPayload,
    };
    use source::{logical_item, logical_items, newest_logical_items};
    #[test]
    fn nfm_streaming_search_preserves_candidate_cell_payload() {
        let store = Arc::new(SnapshotStore::<Items>::new());
        let mut publisher = PublishingStreamingItemStoreWithPayload::new(store.clone());
        let range = SnapshotCellRange {
            start: SnapshotCell { x: 2, y: 40 },
            end: SnapshotCell { x: 18, y: 40 },
        };
        publisher.add_item(b"WindowsTerminal", range);
        publisher.publish();
        let (tx, rx) = crossbeam_channel::unbounded();
        let session = FuzzySearchSession::new(987, store.clone(), "wndtrm".into(), tx);
        session.start();
        let first = rx.recv_timeout(std::time::Duration::from_secs(5));
        session.stop();
        let first = first.expect("nfm worker publishes initial matches");
        assert_eq!(first.session_id, 987);
        assert_eq!(first.results.len(), 1);
        assert_eq!(
            *store
                .snapshot()
                .unwrap()
                .payload(first.results[0].node_index),
            range
        );
        publisher.add_item(b"Windows Terminal second", SnapshotCellRange::default());
        publisher.complete();
        let (tx, rx) = crossbeam_channel::unbounded();
        let session = FuzzySearchSession::new(988, store, "wndtrm".into(), tx);
        session.start();
        let update = rx.recv_timeout(std::time::Duration::from_secs(5));
        session.stop();
        let update = update.unwrap();
        assert_eq!(update.total, 2);
        assert_eq!(update.matched, 2);
        assert!(update.source_done);
    }
    #[test]
    fn unique_scrollback_keeps_newest_unicode_match_and_its_cell_range() {
        let regex = regex::Regex::new(r"\S+").unwrap();
        let newest = [
            (
                9,
                TextRow {
                    text: "猫 x ".into(),
                    columns: vec![0, 0, 0, 2, 3, 4],
                    wraps_to_next: true,
                },
            ),
            (
                10,
                TextRow {
                    text: "猫".into(),
                    columns: vec![0, 0, 0],
                    wraps_to_next: false,
                },
            ),
        ];
        let older = [(
            8,
            TextRow {
                text: "猫 X".into(),
                columns: vec![0, 0, 0, 2, 3],
                wraps_to_next: false,
            },
        )];
        let mut seen = Some(std::collections::HashSet::new());
        let items = newest_logical_items(&newest, &regex, &mut seen);
        assert_eq!(
            items.iter().map(|item| item.0.as_str()).collect::<Vec<_>>(),
            ["猫", "x"]
        );
        assert_eq!(items[0].1.start, SnapshotCell { x: 0, y: 10 });
        assert_eq!(items[0].1.end, SnapshotCell { x: 0, y: 10 });
        let older_items = newest_logical_items(&older, &regex, &mut seen);
        assert_eq!(older_items.len(), 1);
        assert_eq!(older_items[0].0, "X");

        let mut seen = None;
        assert_eq!(newest_logical_items(&newest, &regex, &mut seen).len(), 3);
        assert_eq!(newest_logical_items(&older, &regex, &mut seen).len(), 2);
    }

    #[test]
    fn logical_lines_preserve_unicode_cells_and_soft_wraps() {
        let rows = vec![
            (
                3,
                TextRow {
                    text: "  界".into(),
                    columns: vec![0, 1, 2, 2, 2],
                    wraps_to_next: true,
                },
            ),
            (
                4,
                TextRow {
                    text: "foo  ".into(),
                    columns: vec![0, 1, 2, 3, 4],
                    wraps_to_next: false,
                },
            ),
        ];
        let (text, range) = logical_item(&rows).unwrap();
        assert_eq!(text, "界foo");
        assert_eq!(range.start, SnapshotCell { x: 2, y: 3 });
        assert_eq!(range.end, SnapshotCell { x: 2, y: 4 });
        let matches = logical_items(&rows, &regex::Regex::new("界f|oo").unwrap());
        assert_eq!(matches.len(), 2);
        assert_eq!(matches[0].0, "界f");
        assert_eq!(matches[0].1.start, SnapshotCell { x: 2, y: 3 });
        assert_eq!(matches[0].1.end, SnapshotCell { x: 0, y: 4 });
        assert_eq!(matches[1].0, "oo");
        assert_eq!(matches[1].1.start, SnapshotCell { x: 1, y: 4 });
        assert!(
            logical_item(&[(
                0,
                TextRow {
                    text: " ".into(),
                    columns: vec![0],
                    wraps_to_next: false
                }
            )])
            .is_none()
        );
    }
}
