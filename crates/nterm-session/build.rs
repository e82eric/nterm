//! Records the ghostty revision this build parses and encodes with. The two
//! ends of a session tell it to each other and log it. What decides whether
//! they can work together is the snapshot format version each one's library
//! reports, not this.
//!
//! Records nterm's own commit too: what `nterm-daemon --version` prints and
//! a window's About shows, for itself and for the daemon it reached.
use std::{path::PathBuf, process::Command};

fn main() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let git = |folder: &PathBuf, args: &[&str]| {
        Command::new("git")
            .arg("-C")
            .arg(folder)
            .args(args)
            .output()
            .ok()
            .filter(|output| output.status.success())
            .and_then(|output| String::from_utf8(output.stdout).ok())
            .map(|text| text.trim().to_owned())
            .filter(|text| !text.is_empty())
    };
    let revision = git(&root.join("ghostty"), &["rev-parse", "HEAD"]).unwrap_or_else(|| "unknown".into());
    println!("cargo:rustc-env=NTERM_GHOSTTY_REVISION={revision}");
    // The submodule's HEAD moves when its commit changes.
    let head = root.join(".git/modules/ghostty/HEAD");
    println!("cargo:rerun-if-changed={}", head.display());
    println!("cargo:rerun-if-changed={}", root.join(".git/modules/ghostty/logs/HEAD").display());

    // The commit checked out, and the day it was made. Not whether there
    // were changes on top of it: nothing here runs again when a file is
    // edited, so that would be said of the tree as it was at the commit.
    let commit = git(&root, &["log", "-1", "--format=%h %cs"]).unwrap_or_else(|| "unknown".into());
    println!("cargo:rustc-env=NTERM_REVISION={commit}");
    // HEAD's log has a line for every commit and checkout. Git says where it
    // is, which in a worktree is not under the folder's own `.git`.
    for file in ["HEAD", "logs/HEAD"] {
        if let Some(path) = git(&root, &["rev-parse", "--path-format=absolute", "--git-path", file]) {
            println!("cargo:rerun-if-changed={path}");
        }
    }
}
