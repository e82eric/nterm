# Architecture

How nterm is put together, for working on its code.

## Source layout

The Rust source is divided by responsibility: `app.rs` owns the native window
and event loop, `terminal.rs` handles pane layout, `terminal/pane.rs`
coordinates one of them, `terminal/surface.rs` shows its shell's terminal,
`grid.rs` draws rows of cells, `session.rs` talks to the session
daemon, `ghostty_ffi.rs`
contains the C boundary, `painter.rs` composites their frames into egui, `gpu.rs` and
`gpu/bridge.rs` own the shared device, `gpu/cells.rs` is what rows are drawn with on it,
`picker.rs` and its `picker/` support modules implement the fuzzy picker,
`input.rs` translates egui input, and `search.rs` owns search state and
matching. `presentation.rs` owns presentation pacing and detects changes to
egui's drawing commands. `main.rs`
loads Lua settings through `config.rs`, collects process arguments, and starts the app.

## Windows and rendering

Windows also share one egui context, font atlas, and GPU device. Each window
has its own swapchain, while input, focus, DPI, and presentation timing remain
per window.

Terminals and pages are drawn by nterm itself (`src/grid/draw.rs`): it builds what
is drawn for each row that changed, and draws all rows with wgpu
(`src/gpu/cells.rs`). Ghostty's library finds the fonts, shapes text and draws the
glyphs into a texture, which all that draw with one font share
(`src/grid/draw/ghostty.rs`, `sheet.rs`). Ghostty's own renderer, on the same device
through a dispatch table (`gpu/bridge.rs`, driven by
`ghostty/src/renderer/Wgpu.zig`), is only there for tests to compare with.

A pane's painter owns the current exported frame, which returns to the texture
pool when the next frame replaces it.

Input updates run promptly, independently of presentation pacing. Completed
terminal frame notifications are coalesced, and the host acquires the newest
frame when a presentation is due. A terminal that its held copy covers wakes the
window for none: its newest frame is taken once the copy is gone. The terminal paint callback has a stable
identity and draws the painter's current texture. UI changes (including search
and caret blinking) are detected by comparing egui drawing commands, without
copying or comparing terminal pixels. A separate cleanup deadline polls GPU
fences and returns old textures without running egui or swapping buffers.

## A live pane

The session daemon has the only terminal of a pane. A window that shows the pane
watches it, and so does one that shows a miniature of it. The daemon sends each
watcher the whole screen once (`crates/nterm-session/src/lines.rs`), then only
what is another (`lines/screen.rs`): rows, where rows moved to, the cursor, the
colors, the modes the window goes by, and where pictures are. It sends the next
change once the watcher has said that it took the last one, and makes it from the
screen as it is then: screens in between are skipped, and nothing queues up
behind a slow window (`crates/nterm-daemon/src/watch.rs`). A pane that is not
seen is not watched. A program that holds its screen back (synchronized output)
is waited for, and for no longer than a second.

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
its existing Lua sources/actions, owned scrollback cell ranges, preview documents,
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

Copy mode uses the shared `nfm-egui::copy_mode` engine. nterm supplies the held
rows, their drawing, clipboard operations, and terminal-specific actions such as
hint yank and line splits.

## Search

Terminal and preview search share NFM's `document_search` logical-line scanner,
pattern compiler, and match navigation. Literal matching ignores case; regex
matching honors case unless inline flags override it. Soft wraps remain part of
the same logical line, and UTF-8 matches retain their display-cell coordinates.
Both paths limit a logical line to 4 MiB and search results to 200,000 matches;
exceeding either bound reports a search error. NFM's `SearchSession` handles
copy-mode query revisions and navigation queued while a search is pending.
NFM's `SearchService` owns the reusable worker, superseded-query cancellation,
stale-result filtering, completion notifications, and worker recovery. nterm
supplies the held rows through `SearchDocument::visit_text` and retains the
terminal search UI.

Scrollback picker previews also support Ctrl+W copy-mode focus. NFM reads the
picker's own document, so motions, wide-cell resolution, search, and yanks can
extend beyond the displayed page. Full-history preview search runs on a
cancellable worker.

Search matching runs on a dedicated Rust worker thread. It is given the held
rows a logical line at a time, with the terminal cell of every UTF-8 byte, so the
worker can return cell ranges directly. The rows never change, and the worker
keeps those it searches: nothing waits for it when search closes, the pane is
resized or the copy is let go. The number of the held copy and per-query
revisions prevent completed work for an older copy or query from replacing
current results.

## The held copy

What copy mode, search, quick select and the scrollback pickers read of a pane,
and what the pane shows meanwhile, is `HeldRows` (`src/terminal/rows.rs`): every
row of the history and the screen, as plain data. The session daemon sends them,
and they are unpacked on a thread of their own. Lines are kept whole, with a list
of where each row starts.

The window has the top of the view, and what is marked on the rows
(`src/terminal/held.rs`): the selection, the matches, the copy cursor, the
yank pulse and quick select's labels are layers and labels over the cells in view.
At the end of a pass that changed any of it, the rows in view are made into a page
(`src/terminal/rows/drawn.rs`), the marks are put on it (`src/terminal/marks.rs`,
which any page may be given to), and that is
drawn at the pane's own size on its own thread, as a picker's page is drawn. A picture always
has the rows and the marks of one moment. Nothing waits for it: the last one
stands until it is there, and of pages asked for meanwhile only the last is drawn.
The live terminal's picture stands until the first of the copy, and its newest is
shown again once the copy is let go.

## Drawing previews and pages

A picker's preview and an `Output` page are drawn as terminals are, each on
a thread of its own (`src/grid/page.rs`). NFM lays the page out and hands over its
cells, with a preview's line numbers as the first columns and all that is marked in
them, so that one frame has all of a page. It is painted pixel for pixel. A frame
that is not there within 4 ms is painted when it comes, and the last one stands
until then. What draws is made with the first page of a picker and ends with
the picker. A page that cannot be drawn so is drawn by NFM with egui, and so are lists,
prompts and previews of pictures.

## Preview documents

Text and ANSI picker previews now use NFM's complete-document byte API.
Scrollback previews use NFM's compact `styled_document::DocumentPreviewProvider`.
The source exports text and resolved style runs once, retaining hard line breaks
and joining soft wraps into logical lines. Search candidates reference byte
ranges in that same chunked text store. NFM builds one row-layout map per width,
then renders only the requested viewport as a styled grid. Selecting another
result reuses the layout; copy navigation, search, and yank use the same owned
document. No preview terminal is cloned or reflowed, and selection changes do
not acquire Ghostty's renderer mutex.

The initial document load runs on the scrollback worker before candidates are
published. A pane resize leaves it alone: loading goes on, and loaded pickers
retain their document and results. Old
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

nterm then updates copy-mode dimensions and saved search-origin state, clears prompt
caches and yank flashes, restarts search, and rebuilds quick-select hints with
an empty prefix. Loaded scrollback pickers and line splitters retain their
document, query, results, and selected item. Preview copy mode resets and the
preview wraps at its new width. Candidates keep the cells of the rows they were
listed from, which the picker holds; navigation, positional callbacks, and
splitting a selected line carry them to the rows as they are now. No
per-candidate position table is added. A picker that is still loading goes on,
over the rows it was given.

Selections retain their exact copied text through repeated resizes. Block
selections translate one range per selected row, so their highlights can become
disjoint after reflow. Characterwise and linewise endpoints translate too.
Moving a retained selection starts ordinary characterwise selection in the
new layout; yanking an unchanged selection uses its captured text.

A scrollback preview shares immutable Rust text and style runs with its search
source. Width-specific layouts contain row boundaries and retain that content;
copy mode keeps its layout fixed while focused. A pane resize exits preview
copy mode and discards its viewport while retaining the loaded source and selection.
Preview interaction and copying have no native terminal lease to drain.

## Errors and diagnostics

Invalid startup arguments and unrecoverable UI/internal failures use the native
fatal-error path. Rust callbacks catch panics before returning across the C API.

An input method composes at a pane: the window draws what is composed at the
cursor and sends what comes of it. Windows is told of the cursor's place only
while something is composed, as telling it with each key would hold up typing.
In a picker native IME composition is disabled for that reason.
