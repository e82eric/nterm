#!/usr/bin/env bash
# Build the egui sample and install it with a desktop entry, so launchers such
# as awesome's menubar can start it, and link npick into ~/.local/bin. The
# Linux counterpart of deploy.ps1.
#
# Usage: deploy.sh [--skip-build] [DESTINATION]
#   DESTINATION defaults to ~/.local/opt/nterm.
set -euo pipefail

usage() {
    echo "Usage: $0 [--skip-build] [DESTINATION]" >&2
    exit 2
}

skip_build=false
destination=
for arg in "$@"; do
    case "$arg" in
        --skip-build) skip_build=true ;;
        -h | --help) usage ;;
        -*) echo "Unknown option: $arg" >&2; usage ;;
        *)
            [[ -z $destination ]] || usage
            destination=$arg
            ;;
    esac
done
destination=$(realpath -m "${destination:-$HOME/.local/opt/nterm}")

root=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
output="$root/out"

if ! $skip_build; then
    "$root/build.sh"
fi

# The binary loads libghostty.so from $ORIGIN/../lib. nterm finds the themes
# (share/ghostty/themes) in the share folder above it, and its daemon the terminfo
# that a pane's shell is given.
icon=share/icons/hicolor/128x128/apps/com.mitchellh.ghostty.png
for required in bin/nterm bin/nterm-daemon bin/npick lib/libghostty.so \
    share/ghostty/themes share/nterm/lua/nterm/git.lua share/nterm/bash/nterm.bash \
    share/ghostty/shell-integration share/terminfo/x/xterm-ghostty "$icon"; do
    if [[ ! -e $output/$required ]]; then
        echo "Missing build output: $output/$required" >&2
        exit 1
    fi
done

# Stage the complete installation, then swap it into place. Running instances
# keep the files they already opened, and a failed copy leaves the previous
# installation untouched.
parent=$(dirname "$destination")
mkdir -p "$parent"
stage=$(mktemp -d "$parent/.nterm.XXXXXX")
trap 'rm -rf "$stage"' EXIT
chmod 755 "$stage"
mkdir -p "$stage/bin" "$stage/lib" "$stage/share" "$stage/$(dirname "$icon")"
cp "$output/bin/nterm" "$output/bin/nterm-daemon" "$output/bin/npick" "$stage/bin/"
cp "$output/lib/libghostty.so" "$stage/lib/"
cp -R "$output/share/ghostty" "$output/share/terminfo" "$stage/share/"
cp "$output/$icon" "$stage/$icon"
# Lua modules for require() in nterm.lua, and what a bash shell in a pane
# sources from ~/.bashrc (bash/nterm.bash, which brings the Ctrl+Space
# completion picker). The picker is also kept where it used to be, for a
# ~/.bashrc that sources it from there.
mkdir -p "$stage/share/nterm"
cp -R "$output/share/nterm/lua" "$output/share/nterm/bash" "$output/share/nterm/claude" "$stage/share/nterm/"
cp "$root/npick-completion.bash" "$stage/share/nterm/"

if [[ -e $destination ]]; then
    previous="$stage.previous"
    mv "$destination" "$previous"
    mv "$stage" "$destination"
    rm -rf "$previous"
else
    mv "$stage" "$destination"
fi
trap - EXIT

# Desktop entry for application launchers.
applications="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
entry="$applications/nterm.desktop"
mkdir -p "$applications"
cat >"$entry.tmp" <<EOF
[Desktop Entry]
Type=Application
Name=nterm
Comment=Terminal built on libghostty
Exec="$destination/bin/nterm"
Icon=$destination/$icon
Terminal=false
Categories=System;TerminalEmulator;
EOF
mv "$entry.tmp" "$entry"
if command -v desktop-file-validate >/dev/null; then
    desktop-file-validate "$entry"
fi
if command -v update-desktop-database >/dev/null; then
    update-desktop-database "$applications" || true
fi

# npick runs inside the terminal's shell, so put it on the PATH.
bin_dir="$HOME/.local/bin"
mkdir -p "$bin_dir"
ln -sfn "$destination/bin/npick" "$bin_dir/npick"

echo "Installed $destination"
echo "Linked $bin_dir/npick"
echo "Desktop entry $entry"
echo "Restart awesome (or your launcher) once so it picks up the new entry."
