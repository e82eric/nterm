# Architecture

How nterm is put together, for working on its code.

## Source layout

The Rust source is divided by responsibility: `app.rs` owns the native window
and event loop, `terminal.rs` handles pane layout, `terminal/pane.rs`
coordinates one of them, `terminal/surface.rs` shows its shell's terminal,
`grid.rs` draws rows of cells, `session.rs` talks to the session
daemon, `gpu.rs` owns the shared device,
`picker.rs` and its `picker/` support modules implement the fuzzy picker,
`input.rs` translates egui input, and `search.rs` owns search state and
matching. `presentation.rs` owns presentation pacing and detects changes to
egui's drawing commands. `main.rs`
loads Lua settings through `config.rs`, collects process arguments, and starts the app.

## Windows and rendering

Windows also share one egui context, font atlas, and GPU device. Each window
has its own swapchain, while input, focus, DPI, and presentation timing remain
per window.

Terminals and pages are drawn by two crates of npicker's, which know nothing of
terminals, windows or egui. `nfm-lines` has what is drawn: rows of styled text, their
colors, the cursor and the pictures among them. The session and the daemon use it too. `nfm-line-renderer` builds what is drawn for each row
that changed, and draws all rows with wgpu into a texture. It asks a `Fonts` for the glyphs:
nterm's is Ghostty's (`src/grid/fonts.rs`), of the submodule's crate `ghostty-fonts`, which
finds the fonts, shapes text and draws the glyphs into a texture that all who draw with one
font share. The font's settings and the theme are nterm's own (`src/grid/style.rs`).
Each pane and each page is drawn on a thread of its own: `src/grid/live.rs` has what a
pane's does, and npicker's crate `nfm-page-renderer` a page's, and the `Threads` that both
are started with. The daemon's terminals are of the crate `ghostty-terminal`.

A line can have a `Form`: a height of its own, larger text, a thin line under that, or a
figure, which is a picture that is a line. A terminal's have none, and all rows of such a
page are drawn at once, by one size of a cell. A page with forms is drawn line by line,
each with the size of its cells and the font opened at that size (`Fonts::sized`). A page
can start inside its first line, by whole cells (`Page::above`).

A pane's painter owns the current frame, whose texture returns to the pool of what
drew it when the next frame replaces it.

Input updates run promptly, independently of presentation pacing. Completed
terminal frame notifications are coalesced, and the host acquires the newest
frame when a presentation is due. The terminal paint callback has a stable
identity and draws the painter's current texture. UI changes (including search
and caret blinking) are detected by comparing egui drawing commands, without
copying or comparing terminal pixels. A separate cleanup deadline polls GPU
fences and returns old textures without running egui or swapping buffers.

## A live pane

The session daemon has the only terminal of a pane. A window that shows the pane
watches it, and so does one that shows a miniature of it: both have a `Look` at it
(`src/terminal/look.rs`), which watches it, has it drawn and keeps the last picture.
The daemon sends each watcher the whole screen once (a `Change` that has all of it), then only
what is another (`crates/nterm-session/src/screen.rs`): rows of `nfm-lines`, where rows
moved to, the cursor, the colors, the modes the window goes by, and where pictures are. It sends the next
change once the watcher has said that it took the last one, and makes it from the
screen as it is then: screens in between are skipped, and nothing queues up
behind a slow window (`crates/nterm-daemon/src/watch.rs`). A pane that is not
seen is not watched, and keeps the one picture that it was last seen by. A program
that holds its screen back (synchronized output) is waited for, and for no longer than
a second.

In the window, `src/grid/live.rs` keeps the screen it was sent and draws it on
a thread of the pane's own. The thread that runs the window waits for none
of it. When changes come faster than pictures, pictures are skipped, and the last
state is always drawn. The pixels of a picture (Kitty graphics) are sent once for
each connection and pane, in pieces, beside the changes.

Input goes the other way (`crates/nterm-session/src/input.rs`): what the window
does not take for itself is sent to the daemon in the order it was done, as keys,
text, pastes, focus and the mouse, and the daemon's terminal makes of it what the
program expects. The daemon also selects with the mouse, and the marks come back
with the screen; what is selected is asked for before a Lua action reads it.
Links, what an input method composes and the clipboard are the window's.

## Shared NFM components

All nterm pickers now embed the shared `nfm-egui` control used by
SimpleWindowManager. It owns result rows, query input, streaming search, structured
headers, `/` completion, keybinding help, and preview drawing. Ghostty supplies
its existing Lua sources/actions, preview documents,
theme colors, and exported terminal fonts and cell metrics. Main and floating
pane bounds determine compact sizing and placement; inactive pane pickers cannot
consume input or steal focus. Ctrl+P/Ctrl+Space toggle previews, Ctrl+Page Up/Down page previews,
Ctrl+C copies the selected row, and Ctrl+Shift+/ opens keybinding help.

The sample uses `nfm_search_core` and the other NFM crates from
[npicker](https://github.com/e82eric/npicker), at the revision pinned in
`Cargo.toml`.

The text renderer and preview-plan provider come directly from the pinned NFM
revision; no local NFM checkout or copied preview crates are required.

The picker imports Ghostty's resolved primary regular and bold fonts and uses the current
terminal cell dimensions to size its text and rows, including zoom and DPI changes.
Matched positions use bold text in the `picker_match_highlight` color (see
[UI colors](ui-colors.md)); selection uses a background highlight.
Unsupported non-SFNT font formats use egui's monospace fallback.

Copy mode uses the shared `nfm-copy-mode` engine, in the session daemon for a
pane and in the window for a preview. nterm supplies the held rows, their drawing,
clipboard operations, and terminal-specific actions such as hint yank and line
splits.

## Search

Terminal and preview search share NFM's `document_search` logical-line scanner,
pattern compiler, and match navigation. Literal matching ignores case; regex
matching honors case unless inline flags override it. Soft wraps remain part of
the same logical line, and UTF-8 matches retain their display-cell coordinates.
Both paths limit a logical line to 4 MiB and search results to 200,000 matches;
exceeding either bound reports a search error. NFM's `SearchSession` handles
copy-mode query revisions and navigation queued while a search is pending.
NFM's `SearchService` owns the reusable worker, superseded-query cancellation,
stale-result filtering, completion notifications, and worker recovery. For a pane
all of it is in the session daemon, which supplies the held rows through
`SearchDocument::visit_text`; the search bar is the window's, and what is found
comes back with the screen.

Scrollback picker previews also support Ctrl+W copy-mode focus. NFM reads the
rows around the selected one that the window has, so motions, wide-cell
resolution, search, and yanks can extend beyond the displayed page.

Search matching runs on a dedicated Rust worker thread. It is given the held
rows a logical line at a time, with the terminal cell of every UTF-8 byte, so the
worker can return cell ranges directly. The rows never change, and the worker
keeps those it searches: nothing waits for it when search closes, the pane is
resized or the copy is let go. The number of the held copy and per-query
revisions prevent completed work for an older copy or query from replacing
current results.

## The held copy

What copy mode, search, quick select and the scrollback pickers read of a pane is
in the session daemon: `HeldRows` (`crates/nterm-session/src/held.rs`), every row
of the history and the screen, as plain data. Lines are kept whole, with a list of
where each row starts. A window asks for a copy of its own, which other windows on
the pane do not see, and the daemon reads the rows from the terminal then.

`HeldRows::laid_out` makes them from a document of lines that are not alike
(`nfm_lines::document`), whose rows end between words and have heights. Copy mode is the
same for both: its `View` starts at a row and so many cells into it, and `Heights` says how
high each row is. The wheel goes by cells and `j` and `k` by rows, of which a figure is
one. A motion by a page or half of one goes as many cells down, to the row that is there.

A thread for each copy (`crates/nterm-daemon/src/copying.rs`) runs copy mode on it.
The window sends what is done and not what it means: keys, turns of the wheel, what
the search bar says, the patterns of a quick select
(`crates/nterm-session/src/copying.rs`). It is done in that order, also what came
before the rows were read. The rows in view, with the marks on them, go to the
window as its screen of the pane, by the same changes as a live one
(`crates/nterm-session/src/screen.rs`), and are drawn as that is. The window makes marks of what the
daemon says is marked, in its own colors (`src/terminal/marks.rs`), and draws quick
select's labels, which it also lets the user type.

The window hears of what a key opened or left a trip later. Each key has a number,
which the daemon says with what came of it. What was typed after one that opened a
picker is given to that; what was done after one that left copy mode is done by
the daemon as if the window had known, by the program or by copy mode that was
started again.

A scrollback picker runs in the daemon as its other pickers do, on the copy
(`copying/listing.rs`), and the window is sent the rows it shows. With the preview of
one come the rows around it. Each has its range in the copy, which the window gives
back for copy mode to land there.

## A page in place of a shell

A pane can show markdown and have no shell (`crates/nterm-daemon/src/page.rs`). The program
that asks for it reads the files, and the daemon keeps them. `nfm-markdown` makes a document
of lines and a list of figures of it, in the theme's colors, and the pane is a held copy of
that document, which copy mode is always on in. So it is read, searched, resized and sent as
a terminal's copy is, and miniatures are sent the same rows. A theme of other colors or
another page makes the document anew, and the reader stays at the line where they were.

A figure is an `nfm_figure::Figure`: an SVG with the page's colors written into it, or a
picture's file. It is sent once to each window, in pieces as a terminal's picture is, with
the number that its line has. Its height in rows comes from its own size, the width of the
pane and the size of a cell, so no window has to be asked. The window makes its pixels on
the pane's thread, at the size it is drawn at, once what is new has been drawn without it.
An SVG is parsed with nothing that could load a file, an address or a picture, and without
its filters. A page can be anyone's, so the daemon, which every shell ends with, draws
nothing, and ends a page that is too large as it is laid out. What an SVG takes to draw is
not known before. The window draws it, and one that takes too much memory ends the window:
`src/memory.rs` limits that on Windows, for the window alone. The daemon and what else it
starts are in no job of its.

## Drawing previews and pages

A picker's preview and an `Output` page are drawn as terminals are, each on
a thread of its own, by npicker's crate `nfm-page-renderer`, which any program can use that
has egui with wgpu. nterm gives it the font, the colors and the place where its threads are
started (`Host`, in `src/grid/style.rs`), and has the crate paint the frames of its panes too.
NFM lays the page out and hands over its
cells, with a preview's line numbers as the first columns and all that is marked in
them, so that one frame has all of a page. It is painted pixel for pixel. A frame
that is not there within 4 ms is painted when it comes, and the last one stands
until then. What draws is made with the first page of a picker and ends with
the picker. A page that cannot be drawn so is drawn by NFM with egui, and so are lists,
prompts and previews of pictures.

## Preview documents

Text and ANSI picker previews now use NFM's complete-document byte API.
Scrollback previews use NFM's compact `styled_document`, of the rows around the
selected one (`src/picker/copied.rs`).
NFM builds one row-layout map per width, then renders only the requested viewport as
a styled grid. A result near the last one selected has the same rows, for others the
daemon is asked; copy navigation, search, and yank use them too. No preview terminal
is cloned or reflowed, and selection changes wait for no terminal.

A pane resize leaves loaded pickers with their rows and results. Old
immutable documents can safely outlive the host. Command/Lua previews resolve an owned
command specification on a dedicated Lua worker. NFM's shared command executor runs
it with concurrent bounded stdout/stderr reads and cancellation, then retains
the output through the complete-document API. Ghostty owns the Lua resolver worker;
NFM owns ANSI parsing, document caching and scrolling.

Command picker candidates use `nfm_picker_sources::command`, backed by the same
shared command executor in streaming mode. NFM handles pipe reads, newline and
continuation records, deduplication, accepted values, cancellation, exit codes
and incremental snapshot publication. Ghostty's `picker/command.rs` only
resolves config/request parameters and connects repaint/error reporting.
Completed records appear while the command is still running. Total candidate
output is not subject to preview byte limits; individual physical lines and
joined continuation records are limited to 4 MiB, and retained stderr to 16 KiB.

## Resizing a held copy

A pane that is resized wraps its held rows at the new width, which makes a new
list of where rows start and shares the text. A cell is carried by its line and
how many cells of the line are before it, which are the same at every width; so
are the cursor, the selection and the first row in view. The rows are wrapped as
Ghostty wraps a terminal's, and a test compares them (`src/terminal/rows/tests.rs`).

The daemon then updates copy-mode dimensions and saved search-origin state, clears
prompt caches and yank flashes, restarts search, and finds what a quick select
hints again; the window empties what was typed of a label. Scrollback pickers and
line splitters retain their query, results, and selected item. Preview copy mode
resets and the preview wraps at its new width. Candidates keep the cells of the rows
they were listed from; navigation, positional callbacks, and splitting a selected
line say how wide those rows were, and the daemon carries the cells to the rows as
they are now. No per-candidate position table is added.

Selections retain their exact copied text through repeated resizes. Block
selections translate one range per selected row, so their highlights can become
disjoint after reflow. Characterwise and linewise endpoints translate too.
Moving a retained selection starts ordinary characterwise selection in the
new layout; yanking an unchanged selection uses its captured text.

## Errors and diagnostics

Invalid startup arguments and unrecoverable UI/internal failures use the native
fatal-error path. Rust callbacks catch panics before returning across the C API.

An input method composes at a pane: the window draws what is composed at the
cursor and sends what comes of it. Windows is told of the cursor's place only
while something is composed, as telling it with each key would hold up typing.
In a picker native IME composition is disabled for that reason.
