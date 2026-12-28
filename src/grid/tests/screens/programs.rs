//! What programs printed, which is in `cases`.
use super::super::CASES;
use super::{Screen, Stage};

pub(super) fn screens() -> Vec<Screen> {
    CASES.iter().map(|(name, printed)| Stage { printed: printed.to_vec(), ..Stage::of("") }.cells(80, 24).named(*name)).collect()
}
