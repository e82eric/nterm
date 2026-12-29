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
    pub fn spawn(&self) -> super::spawn::SpawnOptions {
        super::spawn::SpawnOptions {
            command: self.command.clone(),
            cwd: self.cwd.clone(),
            ..Default::default()
        }
    }
}
/// What a script asks of floats. A float is said by the number its daemon
/// knows its group by, and which float that is is `TerminalView::whose_float`'s
/// to say; with none said it is the current workspace's that shows or showed
/// last. `Get` and `List` can be of one workspace.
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
    /// Turns a float into a tiled pane after the focused pane, or the first of
    /// a deck.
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
