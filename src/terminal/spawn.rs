//! Starting a shell: what a daemon is asked to start one with, and where
//! one started beside a pane's shell starts.
use super::surface::Terminal;

/// What a daemon is asked to start a shell with. Omitted fields use the
/// terminal defaults.
#[derive(Clone, Debug, Default)]
pub(crate) struct SpawnOptions {
    pub command: Option<String>,
    pub cwd: Option<String>,
    /// Where the shell runs. `None` is the current workspace's place, which
    /// the window fills in.
    pub place: Option<crate::session::Place>,
    /// On a remote, the folder there the shell starts in, as that remote's
    /// daemon listed it. Without it, the remote's `directory`.
    pub there: Option<String>,
    /// The daemon's pane, where the shell runs, whose folder the shell
    /// starts in: that daemon knows where that pane's shell is. Without
    /// it, or where that shell has reported no folder there, `cwd`.
    pub beside: Option<nterm_session::protocol::PaneId>,
}

/// `spawn` for a shell where `place` is, beside `terminal`'s: started in
/// the folder that shell is in, unless `spawn` names one. The shell is
/// started by its pane's number, and that daemon looks the folder up: a
/// window names no folder for a shell on another machine, and has not seen
/// one a shell it has just taken over reports until it next does. A pane
/// whose connection to its daemon is lost has no number there, and goes
/// with its workspace: nothing is named for a shell beside it.
pub(super) fn beside(
    terminal: Option<&Terminal>,
    spawn: SpawnOptions,
    place: &crate::session::Place,
) -> SpawnOptions {
    let Some(terminal) = terminal else { return spawn };
    let daemon = terminal.session_pane().map(|id| (id, terminal.place()));
    start_beside(spawn, place, daemon)
}

/// `beside`, for a pane that is `daemon`'s pane and place, if its
/// connection is not lost.
fn start_beside(
    mut spawn: SpawnOptions,
    place: &crate::session::Place,
    daemon: Option<(nterm_session::protocol::PaneId, crate::session::Place)>,
) -> SpawnOptions {
    if spawn.cwd.is_some() || spawn.there.is_some() {
        return spawn;
    }
    // Another daemon's pane is not one of this one's.
    if let Some((id, _)) = daemon.filter(|(_, of)| of == place) {
        spawn.beside = Some(id);
    }
    spawn
}
impl SpawnOptions {
    pub fn validate(&self) -> Result<(), String> {
        for (label, value) in [("command", &self.command), ("cwd", &self.cwd)] {
            if value
                .as_ref()
                .is_some_and(|v| v.is_empty() || v.contains('\0'))
            {
                return Err(format!("pane {label} must be nonempty and contain no NUL"));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod beside_tests {
    use super::{SpawnOptions, start_beside};
    use crate::session::Place;

    #[test]
    fn a_shell_beside_a_pane_starts_where_that_pane_s_daemon_says() {
        let vm = Place::Remote("vm".into());
        let here = Place::Here;
        let start = |place: &Place, daemon: Option<(u32, Place)>| {
            let spawn = start_beside(SpawnOptions::default(), place, daemon);
            (spawn.beside, spawn.cwd)
        };
        // In a daemon, by the pane's number, on either machine: no folder is
        // named, and the daemon looks it up.
        assert_eq!(start(&vm, Some((12, vm.clone()))), (Some(12), None));
        assert_eq!(start(&here, Some((3, here.clone()))), (Some(3), None));
        // Another daemon's pane is no pane of this one.
        assert_eq!(start(&vm, Some((3, here.clone()))), (None, None));
        // One whose connection is lost names nothing.
        assert_eq!((start(&here, None), start(&vm, None)), ((None, None), (None, None)));
        // A folder named, or one of a remote's, is kept.
        let named = SpawnOptions { cwd: Some(r"C:\src".into()), ..Default::default() };
        let named = start_beside(named, &here, Some((3, here.clone())));
        assert_eq!((named.beside, named.cwd.as_deref()), (None, Some(r"C:\src")));
        let listed = SpawnOptions { there: Some(r"C:\work".into()), ..Default::default() };
        assert_eq!(start_beside(listed, &vm, Some((12, vm.clone()))).beside, None);
    }
}
