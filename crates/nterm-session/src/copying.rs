//! The copy that a window has the daemon keep of a pane's rows, which its user
//! looks through while the shell goes on, and copy mode on it. What is done
//! with it is sent among what is done at the pane, and what is seen of it comes
//! as the pane's screens do.
use crate::held::Part;
use nfm_copy_mode::copy_mode::{CellPosition, CellRange};
use serde::{Deserialize, Serialize};

/// What a window does with its copy of a pane's rows. It has one at a time.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Copying {
    /// Copy the rows as they are now, laid out in so many columns, and so many
    /// of them in view: the last ones. Each copy of a pane has another number.
    Open { number: u32, size: [u16; 2] },
    /// Nothing reads it any more.
    Close,
    Resize([u16; 2]),
    /// The wheel was turned, `down` or up: have rows in view that are so many
    /// further down.
    Scroll { rows: i64, down: bool },
    Start(Start),
    /// To the next prompt, or the one before.
    Command { forward: bool },
    /// By one row, or as many as were typed before.
    ScrollLine { down: bool },
    Search(Search),
    /// Put copy mode's cursor there: a cell of the copy as it is, or was, laid
    /// out in so many columns.
    Land { cell: CellPosition, columns: u16 },
    /// Find what a quick select hints: see `Said::Hints`.
    Hints { patterns: Vec<String> },
    PageHints { down: bool },
    /// Yank the lines from the hints' origin to this one, and hint no more.
    YankTo(CellPosition),
    CloseHints,
    /// What a key opened has the keys now: see `Said`.
    TakenUp,
}

/// Copy mode starts, if it is not on.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Start {
    /// The window's number for it: see `Said`.
    pub number: u32,
    /// The wheel started it: scrolling back down to the end leaves.
    pub wheel: bool,
    /// How many rows it keeps between its cursor and the edge.
    pub padding: u32,
    /// What a quick select hints that a linewise yank opens.
    pub words: Vec<String>,
}

/// What is done in the search bar, which is the window's.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Search {
    /// It was opened. With `backward` it searches toward older output.
    Open { backward: bool },
    Query { text: String, regex: bool },
    Navigate { previous: bool },
    /// It was closed, with the match picked: once that is known.
    Accept,
    /// It was closed, and nothing is to come of it.
    Cancel,
}

/// What the daemon says of a copy, but for how it looks: see `Shown`.
///
/// What is typed for copy mode, and each start of it, has a number, the next one
/// a higher one. A key may open what the window has, which has the keys then: it
/// is said by its number. Those after it are for what it opened: the window types
/// them there, and the daemon takes none for copy mode until `Copying::TakenUp`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Said {
    /// Copy mode has ended, or could not start, after what has the number `after`.
    /// What was typed since is the program's, unless copy mode was started again
    /// by then: that is on the rows as they are then, and the window goes on as
    /// if it had not ended. The copy stays until the window closes it.
    Ended { after: u32 },
    /// The search bar is to be opened.
    Search { typed: u32, backward: bool },
    /// Row `row` is to be split. `rows` has those around it.
    Split { typed: u32, row: u64, rows: Part },
    Hints(Hints),
    /// They could not be looked for, or copy mode ended under them.
    NoHints,
}

/// What a quick select hints, and what else it goes by.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Hints {
    /// As in `Shown::hints`.
    pub number: u32,
    /// If a key opened it: a linewise yank.
    pub typed: Option<u32>,
    /// Where such a yank starts.
    pub origin: Option<CellPosition>,
    /// The first row in view, and the columns and rows of that.
    pub top: u64,
    pub size: [u16; 2],
    /// From the first to the last.
    pub hints: Vec<Hint>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Hint {
    pub range: CellRange,
    pub text: String,
}

/// What a screen shows that is one of a copy.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Shown {
    pub number: u32,
    /// The first row in view.
    pub top: u64,
    /// A cell is marked as the first of them that covers it.
    pub marks: Vec<(Mark, Vec<CellRange>)>,
    /// The hints it is to be marked with instead: see `Hints::number`.
    pub hints: Option<u32>,
    pub mode: Option<Mode>,
}

/// What rows are marked as.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Mark {
    /// What was just yanked, and how strongly from 0 to 1.
    Yanked(f32),
    Cursor,
    Selected,
    /// The match that the search bar picked, or that the cursor is on.
    Picked,
    Found,
}

/// Copy mode, as a status line says it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Mode {
    pub cursor: CellPosition,
    pub selects: Option<Selects>,
    /// While the search bar is open.
    pub found: Option<Found>,
}

/// What copy mode selects by.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Selects {
    Characters,
    Lines,
    Block,
}

/// What was found for the search bar.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Found {
    pub matches: u32,
    /// Which of them is picked, from the last on.
    pub picked: Option<u32>,
    pub error: Option<String>,
}
