//! The terminal's rows as the scrollback pickers list them: asked of the
//! session daemon, waited for and let go here, and nowhere else.
use super::Terminal;
use crate::terminal::rows::{Held, HeldRows};
use std::sync::Arc;

#[derive(Default)]
pub(super) enum Holding {
    #[default]
    Live,
    /// Asked of the session daemon; it comes to `held_came`.
    Asked(u64),
    At(Held, u32),
    /// It could not be had, and why.
    Failed(String),
}

impl Terminal {
    pub(in crate::terminal) fn held_copy(&self) -> Option<&Held> {
        match &self.holding {
            Holding::At(held, _) => Some(held),
            _ => None,
        }
    }

    pub(in crate::terminal) fn asked(&self) -> Option<u64> {
        match self.holding {
            Holding::Asked(ask) => Some(ask),
            _ => None,
        }
    }

    /// The rows, or why they could not be had; None while they are asked for.
    /// The daemon's copy of them is as they are.
    pub(in crate::terminal) fn read_held(&mut self) -> Option<Result<Held, String>> {
        self.keep();
        if let Holding::Live = self.holding {
            self.holding = match self.session.ask_history() {
                Ok(ask) => Holding::Asked(ask),
                Err(why) => Holding::Failed(why.to_owned()),
            };
        }
        match &self.holding {
            Holding::At(held, _) => Some(Ok(held.clone())),
            Holding::Failed(why) => Some(Err(why.clone())),
            Holding::Live | Holding::Asked(_) => None,
        }
    }

    pub(in crate::terminal) fn held_came(&mut self, ask: u64, rows: Result<HeldRows, String>) {
        let Some(number) = self.kept().filter(|_| self.asked() == Some(ask)) else { return };
        let (columns, height) = self.grid_size();
        self.holding = match rows {
            Ok(rows) => {
                let rows = rows.rewrapped(columns.into()).ending(rows.blank(), height.into());
                Holding::At(Held { generation: number.into(), rows: Arc::new(rows) }, height.into())
            }
            Err(why) => Holding::Failed(why),
        };
        self.context().request_repaint();
    }

    pub(in crate::terminal) fn release_held(&mut self) {
        self.holding = Holding::Live;
    }

    /// Lay the rows out again for the pane as large as it is now. Whether they
    /// were not.
    pub(in crate::terminal) fn fit_held(&mut self) -> bool {
        let (columns, rows) = self.grid_size();
        let (columns, rows) = (u32::from(columns), u32::from(rows));
        let Holding::At(held, height) = &mut self.holding else { return false };
        if (held.rows.columns(), *height) == (columns, rows) {
            return false;
        }
        held.rows = Arc::new(held.rows.resized(columns, *height as usize, rows as usize));
        *height = rows;
        true
    }
}
