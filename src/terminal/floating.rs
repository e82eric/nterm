use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CreateOptions {
    pub command: Option<String>,
    pub cwd: Option<String>,
}
impl CreateOptions {
    pub fn validate(&self) -> Result<(), String> {
        self.spawn().validate()
    }
    pub fn spawn(&self) -> super::pane::SpawnOptions {
        super::pane::SpawnOptions {
            command: self.command.clone(),
            cwd: self.cwd.clone(),
            ..Default::default()
        }
    }
}
/// Floating pane requests act on the current workspace's floats; `Get` and
/// `List` can inspect another workspace.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "op", content = "args")]
pub(crate) enum Request {
    Create(CreateOptions),
    Toggle,
    Restore(u64),
    Get {
        target: Option<u64>,
        workspace: Option<u64>,
    },
    List {
        workspace: Option<u64>,
    },
    Close(Option<u64>),
    /// Turns a tiled pane into a float in its workspace.
    Float(u64),
    /// Turns a float into a tiled pane after the focused pane.
    Tile(Option<u64>),
}
/// What a script is told of a float. `id` is the number its daemon knows
/// the float's group by, which is what a script says a float by: see
/// `TerminalView::whose_float`.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct Description {
    pub id: u64,
    pub workspace: u64,
    pub visible: bool,
    pub focused: bool,
}
