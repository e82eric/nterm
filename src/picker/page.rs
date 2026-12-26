//! What a pane shows over its terminal: a picker, a prompt asking for text,
//! or what a program prints. The pane keeps them in a stack and treats them alike for where they
//! were opened and what they report; what only a picker does is asked of the
//! picker.
use super::{Action, Fed, Output, Picker, Prompt, font};

#[allow(clippy::large_enum_variant)]
pub(crate) enum Page {
    Picker(Picker),
    Prompt(Prompt),
    Output(Output),
    Fed(Fed),
}
impl From<Picker> for Page {
    fn from(picker: Picker) -> Self {
        Self::Picker(picker)
    }
}
impl From<Prompt> for Page {
    fn from(prompt: Prompt) -> Self {
        Self::Prompt(prompt)
    }
}
impl From<Output> for Page {
    fn from(output: Output) -> Self {
        Self::Output(output)
    }
}
impl From<Fed> for Page {
    fn from(fed: Fed) -> Self {
        Self::Fed(fed)
    }
}

impl Page {
    pub(crate) fn picker(&self) -> Option<&Picker> {
        match self {
            Self::Picker(picker) => Some(picker),
            Self::Prompt(_) | Self::Output(_) | Self::Fed(_) => None,
        }
    }
    pub(crate) fn picker_mut(&mut self) -> Option<&mut Picker> {
        match self {
            Self::Picker(picker) => Some(picker),
            Self::Prompt(_) | Self::Output(_) | Self::Fed(_) => None,
        }
    }
    /// The page, if it is a picker the session daemon runs.
    pub(crate) fn fed(&self) -> Option<&Fed> {
        match self {
            Self::Fed(fed) => Some(fed),
            _ => None,
        }
    }
    pub(crate) fn into_picker(self) -> Option<Picker> {
        match self {
            Self::Picker(picker) => Some(picker),
            Self::Prompt(_) | Self::Output(_) | Self::Fed(_) => None,
        }
    }
    /// The terminal snapshot the page reads, if it reads one.
    pub(crate) fn generation(&self) -> Option<u64> {
        self.picker().and_then(Picker::generation)
    }
    /// Whether the page reads the terminal snapshot, or waits for it.
    pub(crate) fn reads_copy(&self) -> bool {
        self.picker().is_some_and(|picker| picker.held.is_some() || picker.terminal.is_some())
    }
    /// Whether it has yet to be given the snapshot.
    pub(crate) fn waits_for_copy(&self) -> bool {
        self.picker().is_some_and(|picker| picker.terminal.is_some())
    }
    pub(crate) fn label(&self) -> &str {
        match self {
            Self::Picker(picker) => picker.label(),
            Self::Prompt(prompt) => prompt.label(),
            Self::Output(output) => output.label(),
            Self::Fed(fed) => fed.label(),
        }
    }
    pub(crate) fn set_typography(&mut self, typography: font::Typography) {
        match self {
            Self::Picker(picker) => picker.typography = typography,
            Self::Prompt(prompt) => prompt.typography = typography,
            Self::Output(output) => output.typography = typography,
            Self::Fed(fed) => fed.typography = typography,
        }
    }
    /// Have the text of its preview, or its own, drawn by what `painter_factory`
    /// makes, unless it has one of them.
    pub(crate) fn draw_with(&mut self, painter_factory: &crate::grid::PainterFactory) {
        match self {
            Self::Picker(picker) => picker.draw_with(painter_factory),
            Self::Prompt(_) => {}
            Self::Output(output) => output.draw_with(painter_factory),
            Self::Fed(fed) => fed.draw_with(painter_factory),
        }
    }
    pub(crate) fn surrender_focus(&self) {
        match self {
            Self::Picker(picker) => picker.surrender_focus(),
            Self::Prompt(prompt) => prompt.surrender_focus(),
            Self::Output(output) => output.surrender_focus(),
            Self::Fed(fed) => fed.surrender_focus(),
        }
    }
    pub(crate) fn show_scoped(
        &mut self,
        ctx: &egui::Context,
        pane: egui::Rect,
        workspace: Option<egui::Rect>,
        interactive: bool,
    ) -> Option<Action> {
        match self {
            Self::Picker(picker) => picker.show_scoped(ctx, pane, workspace, interactive),
            Self::Prompt(prompt) => prompt.show_scoped(ctx, pane, workspace, interactive),
            Self::Output(output) => output.show_scoped(ctx, pane, workspace, interactive),
            Self::Fed(fed) => fed.show_scoped(ctx, pane, workspace, interactive),
        }
    }
}
