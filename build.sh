#!/usr/bin/env bash
# Build nterm, with what it takes from the ghostty submodule, and install it into
# out/ (bin, share) ready to run or deploy. The Linux counterpart of build.ps1.
set -euo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
prefix="$root/out"
if [[ ! -f $root/ghostty/build.zig ]]; then
    echo "Missing ghostty submodule. Run git submodule update --init." >&2
    exit 1
fi

# Themes, terminfo and shell integration.
(cd "$root/resources" && "${ZIG:-zig}" build --prefix "$prefix")

# It has zig build Ghostty's two libraries, which are linked into the programs. The
# session daemon, which runs every pane's shell, is a default member of the workspace.
cargo build --release --manifest-path "$root/Cargo.toml"

mkdir -p "$prefix/bin"
install -m 755 "$root/target/release/nterm" "$root/target/release/nterm-daemon" \
    "$root/target/release/npick" "$prefix/bin/"
# Lua modules a config can require, e.g. require("nterm.git").
mkdir -p "$prefix/share/nterm"
rm -rf "$prefix/share/nterm/lua"
cp -R "$root/lua" "$prefix/share/nterm/"
# The plugin for Claude Code: `nterm-daemon install claude` has it loaded.
rm -rf "$prefix/share/nterm/claude"
cp -R "$root/claude" "$prefix/share/nterm/"
# What a bash shell in a pane sources from ~/.bashrc: see bash/nterm.bash.
mkdir -p "$prefix/share/nterm/bash"
install -m 644 "$root/bash/nterm.bash" "$root/npick-completion.bash" "$prefix/share/nterm/bash/"

echo "Built $prefix/bin/nterm"
