# Opening pickers from the shell

A program in a pane's shell opens a picker by asking the session daemon that
runs the shell. The daemon lists and searches on the machine the shell is on;
the window showing the pane only draws the rows it is sent and says what is
typed and which row is chosen. So a picker works the same in a workspace on
another machine. What is chosen goes back to the program, which does what it
likes with it.

`npick`, installed beside `nterm` and `nterm-daemon`, is the client for any
shell on Windows and Linux: see [npick](#npick). In PowerShell, the NTerm
module's `Invoke-NtermPicker` does the same without starting a program: see
[PowerShell](#powershell).

The window shows these pickers only when its Lua configuration says so:

```lua
picker_pipe = { enabled = true },
```

Otherwise the picker is refused, and the program is given an error result
with code `refused` and the message `picker pipe is disabled in Lua
configuration`. `enabled` is the only key `picker_pipe` has; any other makes
the configuration an error.

## The daemon's pickers

A picker is asked for by name, with parameters that are strings:

```powershell
# A file under the current directory; returns its full path.
Invoke-NtermPicker -DaemonPicker Files -Parameters @{ cwd = $PWD.Path }

# A folder under any of several roots.
Invoke-NtermPicker -DaemonPicker Directories -Parameters @{
    roots = (ConvertTo-Json -InputObject @('C:\src', 'D:\work') -Compress)
}
```

```sh
npick Files                      # cwd is this directory unless given
npick Ripgrep pattern='fn main'
```

The daemon has two pickers of its own, `items` and `prompt`. The rest are the pickers of the
machine's file, `nterm-daemon.lua` (below), and modules that come with nterm
make the usual ones:

```lua
-- nterm-daemon.lua
local files = require("nterm.files")
local history = require("nterm.history")
local ripgrep = require("nterm.ripgrep")
return {
  pickers = {
    Files = files.files(),
    Directories = files.directories(),
    History = history.powershell(),
    Ripgrep = ripgrep.search(),
  },
}
```

For all of them `query` is the text the picker opens with, and `position =
"cursor"` shows it at the pane's cursor instead of in the middle of the pane.
A `position` that is a name of your own is one of the window's
[`picker_layouts`](pickers.md#layouts), which says where the picker goes and
how big it is; a window that has none of that name shows it as any other.
The window needs `picker_pipe.enabled`.

`files.files`, `files.directories` and `files.all` list the files, the
folders, or both, under `roots`, a JSON list of whole paths, or under `cwd`
without it. A row and the
value returned are the whole path; `files.files { relative = true }` shows rows
from the one folder looked under. `max_depth` is how many levels down to go.
Each row has a preview, hidden until Ctrl+P shows it, or shown at open with
`preview_visible = true`. A file shows its first 256 KB as text, coloured by
its name, a picture (png, jpg, jpeg, gif, bmp, webp, tif, tiff) of up to 10 MiB
shows as the picture, and a folder shows what is in it. The daemon reads them
and the window lays them out. The rest of a longer file is not shown yet.

`preview = files.preview()` shows more, in Lua: up to 10 MiB of text, and a
video (mp4, mkv, mov, avi, webm, m4v, wmv) as a frame a quarter of the way in,
made by `ffprobe.exe` and `ffmpeg.exe`, which have to be on the daemon's
`PATH`. `files.preview { ffmpeg = ..., ffprobe = ..., video_position = ... }`
names others. The same module and preview work in `nterm.lua`, for the
window's own pickers of its machine's files.

`history.powershell` lists the lines of the file `history` names, the last
first and each once, joining lines that end in a backtick to the next:
PSReadLine's history file. What matches stays in that order. The value returned
is the command as it was typed, on its own lines. It has no previews unless
given one: `history.powershell { preview = history.preview() }` shows the whole
command, coloured as PowerShell by the window, with no program run.

```powershell
Invoke-NtermPicker -DaemonPicker History -Parameters @{
    history = (Get-PSReadLineOption).HistorySavePath
    position = 'cursor'
}
```

`ripgrep.search` runs `rg` once in `cwd` for `pattern`, a regular expression,
and lists each place it is found as `path:line:column:text`. What is typed in
the picker narrows those lines; it does not search again. `rg` has to be on the
`PATH` the daemon was started with. If it cannot be run, or fails having found
nothing (a pattern it cannot read, say), the picker ends with what it said. A
row's preview is its file with the line it was found on in the middle, marked.
A file of more than 256 KB shows as the lines round that one, so line numbers
shown beside it count from the first line shown, not the file's first. The
flags rg is run with are `ripgrep.flags`; `ripgrep.search { flags = { ... } }`
gives others.

```powershell
Invoke-NtermPicker -DaemonPicker Ripgrep -Parameters @{ cwd = $PWD.Path; pattern = 'fn main' }
```

`items` lists what is piped in (see [Rows piped in](#rows-piped-in)), under
the name `label` gives it. It takes up to 100,000 rows. It has no previews.

```powershell
Get-Process | Invoke-NtermPicker -DaemonPicker items -DisplayProperty Name `
    -Parameters @{ label = 'Processes' }
```

`prompt` has no rows: it asks for a line of text, as an `Argument` of
`nterm.lua` does, and the program is given what was typed at Enter, or nothing
at Escape. `prompt` is shown before the text in place of `>`, `placeholder`
muted while nothing is typed, and `query` is the text it opens with. What is
done with the text is the program's, so a picker that first asks what to look
for is written in the shell: ask, then open the picker of the results with
what was typed.

```powershell
# Read-NtermPrompt is Invoke-NtermPicker -DaemonPicker prompt.
Set-PSReadLineKeyHandler -Chord Ctrl+g -ScriptBlock {
    $pattern = ''
    while ($true) {
        $pattern = Read-NtermPrompt -Prompt 'Grep:' -Query $pattern
        if (-not $pattern) { return }
        $match = Invoke-NtermPicker -DaemonPicker Ripgrep -Parameters @{ pattern = $pattern; cwd = $PWD.Path }
        # Escape on the matches comes back to the prompt, as it was.
        if ($null -ne $match) { break }
    }
    [Microsoft.PowerShell.PSConsoleReadLine]::Insert([string]$match)
}
```

`Set-NtermLineFromRipgrep -DaemonPicker Ripgrep -Prompt 'Grep:'` is that, with
the match put on the line as a command opening it in an editor. In bash:

```bash
__npick_grep() {
  local pattern match
  while pattern=$(npick -q "$pattern" prompt prompt=Grep:) && [[ -n $pattern ]]; do
    if match=$(npick Ripgrep pattern="$pattern"); then
      READLINE_LINE="${READLINE_LINE:0:READLINE_POINT}$match${READLINE_LINE:READLINE_POINT}"
      READLINE_POINT=$((READLINE_POINT + ${#match}))
      return
    fi
  done
}
[[ -n $NTERM_DAEMON ]] && bind -x '"\C-g": __npick_grep'
```

The prompt and the picker after it are two requests, one closing before the
next opens.

`completions.powershell()`, from `nterm.completions`, is a picker of what is
piped in that has a preview: `Complete-NtermLine -DaemonPicker Completions`
pipes PowerShell's completions into it, each with PowerShell's tooltip, and
the preview shows that tooltip at once (for a parameter its type, for a
command how it is called, for a file its whole path). `completions.powershell
{ preview = completions.help() }` shows what `Get-Help` says instead, of the
parameter of the command around the cursor or of the command itself. That
starts `pwsh.exe` for each row rested on, about half a second, and may load
the module a command is in, as running it would. The completion is given to
PowerShell as an argument, never run as script.

```lua
local completions = require("nterm.completions")
-- pickers = { Completions = completions.powershell(), ... }
```

`profile.example.ps1` binds the pickers of `nterm-daemon.example.lua`:
`Files` and `Directories` to Ctrl+T and Ctrl+O (under the current
directory), `History` to Alt+R, and PowerShell's completions to Ctrl+Space,
through `CompletionsHelp` with `Get-Help` as the preview.

### Neovim

Neovim in a pane can use the daemon's pickers in place of Telescope's. The
modules below are in `NTERM_SHARE`, so putting that folder on Neovim's
`runtimepath` is enough to load them. They reach the daemon with
`nterm.pipe`, which on Windows speaks the protocol below on the daemon's pipe
itself, so no program is started for a picker: it opens the pipe as `npick`
does (`SECURITY_IDENTIFICATION`) and checks, as `npick` does, that the
process serving it is the account's own, at its integrity and elevation.
Elsewhere it runs `npick`.

- `nterm.places` is the daemon's `Places` picker, `places.picker()`: rows
  Neovim gives, each a place in a file, shown round its line. A buffer
  Neovim has changed, or one that is not a file, is shown as it is in
  Neovim: its text is written to a file of Neovim's temporary folder, which
  the row's `description` names. `places.resume()` shows the last picker
  again, with the rows it had and what was typed: as the daemon kept it
  (see [The last picker, again](#the-last-picker-again)), or given its
  rows again where the daemon did not keep it. A row given with
  `asks = true` is one no file holds what shows for: when it is rested on,
  `places.show`'s `preview(row, answer)` is called in Neovim, and calls
  `answer { text, extension, name, line }` when it has worked it out, or
  `answer { error = why }`. A plugin that decompiles, or asks a server,
  shows what it finds that way. This is where the pipe is spoken by Neovim
  (Windows); a preview is waited for as any is, for 15 seconds.
- `nterm.lsp`: `references`, `document_symbols` and `diagnostics` open the
  picker at once, loading, and its rows come when the server answers; none
  closes it. `definitions`, `declarations`, `type_definitions` and
  `implementations` wait for the server, so as to go straight to the one
  place there is without a picker. `workspace_symbols` first asks for a
  query with the `prompt` picker, and Escape on its symbols goes back to the
  query. Symbols show in the columns Kind, Name and Where (a symbol's file
  and line, or of the buffer's own its line), in the daemon's `Symbols`
  picker, `places.picker { columns = { "Kind", "Name", "Where" } }`;
  `lsp.symbols` names another. References and the other places a server
  finds show in the columns File, Line and Text, in the daemon's
  `Locations` picker, `places.picker { columns = { "File", "Line", "Text" } }`;
  `lsp.locations` names another. A daemon with no such picker shows either
  in `Places`, each as one line.
- `nterm.find`: `files` (the daemon's `Project files`,
  `find.files_picker()`: `rg --files`, so `.gitignore` is kept), `directories`
  (`Folders`, `find.directories_picker()`; Enter changes Neovim's
  directory), `grep` and `grep_string` (`Ripgrep`, for the text as it is
  unless `regex`; with none given it is asked for), `buffers`, `oldfiles`,
  `lines` (the buffer's) and `resume`.

Each takes `{ fallback = fn }`, run instead when Neovim is not in a pane or
the window will not show the picker, and `{ position = "cursor" }`. The
defaults have the daemon's half: `Places`, `Symbols`, `Locations`,
`Project files` and `Folders`.

`nterm.pipe` also opens a float beside Neovim's pane, which is no picker:
`pipe.float({ command, cwd }, function(code, why) end)` runs `command` there,
and the function is called when what it ran has ended, the float gone with
it. `nterm.yazi` is yazi in such a float: `require("nterm.yazi").open()`
starts it at the buffer's file, and what is chosen in it is opened in Neovim
once it has gone (yazi writes it to a file with `--chooser-file`). Floats
are asked for on Windows only so far, where the pipe is spoken by Neovim:
`npick` asks for pickers only, and `open` takes a `fallback` as the others
do.

```lua
-- nterm-daemon.lua
local find = require("nterm.find")
local places = require("nterm.places")
-- pickers = { Places = places.picker(),
--             Symbols = places.picker { columns = { "Kind", "Name", "Where" } },
--             Locations = places.picker { columns = { "File", "Line", "Text" } },
--             ["Project files"] = find.files_picker(),
--             Folders = find.directories_picker(), Ripgrep = ..., ... }

-- Neovim
if vim.env.NTERM_SHARE then vim.opt.rtp:append(vim.env.NTERM_SHARE) end
local lsp = require("nterm.lsp")
local find = require("nterm.find")
vim.keymap.set("n", "grr", function()
  lsp.references { fallback = require("telescope.builtin").lsp_references }
end)
vim.keymap.set("n", "<leader>b", function()
  find.buffers { fallback = require("telescope.builtin").buffers }
end)
```

### Pickers of your own: `nterm-daemon.lua`

The daemon also runs the pickers of a file on its own machine,
`nterm-daemon.lua`. It looks for `~/nterm-daemon.lua`, then for
`nterm-daemon.lua` beside the daemon program, then for the default installed
with it in `share/nterm/lua`, and uses the first there is
(`nterm-daemon --lua-config FILE` names one in their place). The file is read
when a picker of it is first asked for, and again whenever it has changed (while
a window is connected the daemon looks every second), so there is nothing to
restart. Beside its pickers it
can list the patterns of the machine's prompts, `prompt_patterns`, which the
daemon sends to the windows: see
[Prompt patterns](configuration.md#prompt-patterns). A file that cannot be
read, or whose `prompt_patterns` are not patterns, gives no pickers and no
patterns, and each window shows a note saying why.

The default is `require("nterm.daemon").defaults()`: `Files`, `Directories`,
`Near`, `Ripgrep`, `Places`, `Symbols`, `Locations`, `Project files`, `Folders`, `Commits` and the `Git ...` pickers of `nterm.git` on every
machine, and `History` and `Completions` of PowerShell and `Claude sessions`
(below) on Windows. They work
the same on Windows and Linux, so one file serves every machine: what they
type at the prompt (going to a folder, opening a match in nvim, the names the
git pickers put in) is quoted for PowerShell on Windows and for bash on
Linux. A file of your own is in place of them, not added to them. It can
start from `defaults()` and change what it likes, as the header of
`lua/nterm/daemon.lua` shows, or name each picker itself from the modules,
as `nterm-daemon.example.lua` does for a Windows machine.

A picker there is written as one in `nterm.lua` is, under `pickers`, and is
opened by its name as the daemon's own are:

```lua
-- nterm-daemon.lua, on the machine the shell is on
return { pickers = {
  Commits = { type = "Command", sort = "SourceOrder",
              args = { "git", "log", "--oneline", "-n", "500" } },
} }
```

```lua
-- nterm.lua, on the machine the window is on
Commits = { type = "Daemon", picker = "Commits",
            action = function(app, item) app:send_text("git show " .. item.value:match("^%x+")) end },
```

```powershell
Invoke-NtermPicker -DaemonPicker Commits -Parameters @{ cwd = $PWD.Path }
```

So far it runs these types, with the fields they have in `nterm.lua`:

| Type | Fields |
| --- | --- |
| `Command` | `args`, `cwd`, `success_exit_codes`, `line_continuation`, `unique` |
| `File` | `path`, `reverse`, `line_continuation`, `unique` |
| `Items` | `items`, a list of `{ text, value }` or a function that gives the rows (below); with none, the rows the program that opens it pipes in. `columns` for rows a function gives or a program pipes in |
| `FileSystem` | `roots`, `max_depth`, `files_only`, `directories_only`, `relative` |

and of the fields every picker has: `position` (`Cursor` shows it at the
cursor, and a name that is no position is one of the window's
[`picker_layouts`](pickers.md#layouts)), `sort`, `initial_query` and
`preview_visible`.

What the picker is opened with fills in the rest. An argument of `args`, or
`path`, written as `"{name}"` is the text given under that name, as one
argument whole whatever is in it; the picker is refused if it was not given.
`cwd` is where a `Command` runs and what a relative `path` and a `FileSystem`
with no `roots` are under; a window gives the directory the shell reported.
The program a `Command` runs is always the one the file names: `args[1]`
cannot be `"{name}"`. Nothing a window or a program in a shell sends can make
the daemon run a program the file does not name.

The rows of an `Items` picker can come from a function of the file, `items =
function(params, emit) ... end`, which the daemon runs on its own machine each
time the picker opens. It calls `emit` with a row or a list of rows, as often
as it likes, and the picker shows and searches them as each call gives them,
so a large file or something slow to read holds nothing up. Each call tells
the picker of its rows, which costs the same for one row as for thousands:
what gives many rows gives them a list at a time, as here, or all at once,
and a row at a time is for what is slow to find each. A million rows given
one to a call take minutes where a list of ten thousand at a time takes
seconds:

```lua
Log = { type = "Items",
        items = function(params, emit)
          local batch = {}
          for line in io.lines(params.path) do
            batch[#batch + 1] = { text = line }
            if #batch == 10000 then emit(batch) batch = {} end
          end
          emit(batch)
        end },
```

A row is `{ text, value, columns, description, id }`, as a program gives
them: `value` is what the row is, `text` where it has none, and may be a
table, which `action` and `resolve` are then given as JSON text for
`nterm.json_parse`; `columns` is what it shows under each of the picker's
`columns`. Rows the function returns are taken as those it emits are, so one
written for a window's picker, which returns its list, works here. `params` is
what the picker was opened with, and `preview.run` and
`preview.directory_items` are there as in `resolve`.

The function runs for as long as it takes, on a thread of its own. It is
stopped when the picker closes, between any two steps of Lua and while it
waits for a program `preview.run` runs, though not while Lua itself waits to
read; `emit` raises an error once the picker has closed. It is stopped too
once it has given 1,000,000 rows, and the picker says that some were left out.
One that fails having given no rows ends the picker with why; with some
given, the picker goes on with those. Such a picker is not kept to be shown
again as it was left: its function is run afresh each time.

What shows for a row is the file's to say, as in `nterm.lua`: `preview = {
type = "Dynamic", resolve = function(item, params) ... end }`. The daemon runs
`resolve` when a row is rested on, on its own machine, so `io.open` reads that
machine's files and `preview.run { args = ..., cwd = ..., timeout_ms = ... }`
and `preview.directory_items(path)` run its programs and list its folders.
`item` has `text` and `value` (and `path`, for a `FileSystem` row, and
`description`, for a row piped in with one: `Invoke-NtermPicker
-DescriptionProperty NAME` sends that property of each); `params` is what the
picker was opened with. It returns what a window's does: `{ type =
"Text", text | lines, name, extension, syntax, center_line, highlight_line }`,
`{ type = "Ansi", bytes, center_line }`, `{ type = "Image", bytes }`, `{ type
= "Command", args, cwd, output, center_line, success_exit_codes }` for a
program the daemon then runs, or nil for nothing. The window lays it out; a
`theme` is read and not used, the colours being the window's. A picker with a
preview opens showing it unless `preview_visible = false`.

A `resolve` still running when another row is rested on, or when the picker
closes, is stopped, and so is the program it waits for. One row may take 12
seconds and show 10 MiB. `nterm.json_parse` and `nterm.json_encode_pretty`
are there as in `nterm.lua`. The daemon's file has
`nterm.process_running("<pid>:<when it started>")` besides, which says
whether that process of its machine still runs: the time is the machine's
own count of when a process started (a FILETIME on Windows), and tells the
process from a later one given its number.

What is done with the row chosen is the file's to say too: `action =
function(app, item, params) ... end`. When a window opened the picker, the
daemon runs `action` on its own machine at Enter, so it may read that
machine's files and run its programs with `preview.run`. What it asks of
`app` is done to the pane the picker is over, in the order asked, once the
function has returned: `app:send_text(text)`, `app:paste(text)`,
`app:replace_prompt(text, before, after)`, `app:show_toast(title, message,
duration_ms)` or `app:show_toast { header, message, duration_ms }`,
`app:create_floating_pane { command, cwd }`, `app:create_pane { command, cwd }`, and
`app:push_picker(name, params)` (or `app:replace_picker`), which opens another
of the daemon's pickers in place of this one. The floating pane is added by
the daemon to the workspace the pane is in, and shown there: it runs
`command` in `cwd`, or what the pane runs, in the folder the pane's shell is
in, without them. `app:create_pane` adds a pane beside the one the
picker is over instead, among the panes that one is among (the tiled panes,
or those of its float), after it and with focus there. As a window's, it gives nothing back, being made after
the function has returned. The picker is over when a row
is chosen, so `app:close_picker()` changes nothing. Anything else a window's
`app` has is refused, saying so. An `action` that fails does nothing to the
pane, and the window says why. A window entry `type = "Daemon"` whose picker
has an `action` in the daemon's file needs none of its own: the window's is
not run.

A program in a shell that opens such a picker is given the row, as of any
picker, and the `action` is not run: what is done with it is the program's.

A picker may have keys of its own, written as in `nterm.lua`: `keys = { { key
= "d", mods = "CTRL", description = "...", action = function(app, item,
params) ... end } }`. The window is told the keys when the picker opens and
tells the daemon when one is pressed on a row; the daemon runs that key's
`action` on its own machine, and what it asks of `app` is done to the pane as
above. A key leaves the picker open, so it can be pressed on row after row.
The picker closes only when the function calls `app:close_picker()` or opens
another picker. A key with no `key` has none: it is one of what the picker
lists as what can be done with the selected row (Ctrl+Enter), by its
`description`, which it has to have, and is chosen there. A key's function that fails shows why, and the picker stays.
The rows are not read again after a key. Keys work however the picker was
opened, by a window or by a program in a shell.

A picker may be a function, as in `nterm.lua`: `Name = function(context)
return { type = ..., ... } end`. It is called each time the picker is opened,
and what it keeps is what its `preview`, `action` and `keys` see. `context`
has `line`, `line_before_cursor`, `cursor_column` and `recent_lines` (the
last ten lines that are not blank, from the cursor's row and the 255 above
it: the last is the cursor's row when that is not blank), which the daemon
reads from the pane's shell itself, so they are there however the picker was
opened; `cwd`; and `copy_line` and `copy_line_before_cursor`, which only a
window knows and sends when the picker was opened from its copy mode. The
daemon reads a row of the screen as a line: one that wrapped is given as
the row the cursor is on. `line` has the spaces at its end left off;
`line_before_cursor` is the cells before the cursor with its spaces kept, a
wide character once, and, at the last column with the cursor waiting to wrap,
that column's character.
A picker of a window's own `nterm.lua` that is a function is given the same,
read the same way: the window asks the daemon.

A `Command` picker may have `columns = { "Hash", "Date", "Subject" }`, as in
`nterm.lua`: each line the program prints is split into them at a tab (or at
`delimiter`), and the rows show lined up under those names. What is typed is
read as it is for a window's own picker of columns. The row itself is still
the line as it was printed, which is what `action`, `preview` and `keys` are
given. `columns` do not go with `line_continuation` or `unique`.

An `Items` picker with no `items` may have `columns` too, for the rows its
program gives: each row says what it shows in them, as a list, `columns`,
beside its `text` and `value`. A row with fewer leaves the rest empty, and one
with none shows its `text` in the first. The row is still its `value`.
`columns` do not go with `items` written in the file.

Modules load as in `nterm.lua`: `require("nterm.git")` gives the pickers of
git that are installed with nterm (`share\nterm\lua`, beside the daemon), so
`["Git commits"] = git.commits()` in the daemon's file is that picker run where
the shell is.

Whether a picker of the file opens showing its preview is the file's to say
(`preview_visible`), whatever opened it.

Not yet: previews of types
other than `Dynamic` are refused, and so is `items` that is a function in a
picker of a type other than `Items`. A picker that cannot be one is refused
when it is opened, saying why, and the file's other pickers still open. The
names `items` and `prompt` are the daemon's own and cannot be given to a
picker of the file.

### Claude sessions

`require("nterm.claude_sessions").picker()` lists the Claude Code sessions of
the machine, the last heard of first, with the folder each was in. The
defaults have it on Windows as `Claude sessions`, and a window opens it with
`["Claude sessions"] = { type = "Daemon", picker = "Claude sessions" }`.

- **Enter** goes on with the session in the pane the picker is over: what
  goes to its folder and starts Claude (`claude --resume <session>`) is typed
  at that pane's shell, so it is for a pane at its prompt.
- **Ctrl+Enter**, the picker's list of what can be done with the selected
  row, has the other ways to open it: resumed in a pane beside this one or
  in a floating pane, or forked (`--fork-session`, which leaves the session
  itself as it was) here or in either. They have no keys of their own. A new
  pane runs Claude alone, in the session's folder.

What shows for a row is the end of the session's transcript, as Markdown:
what was asked and what was answered, in turn, with the tools an answer used
named, and shown from its last line. What Claude thought, what the tools gave
back and the turns of agents it started are left out. Only the end of the
file is read, its last two megabytes, since a transcript may be hundreds, so
a note says when more came before. The file is Claude Code's own, written its
own way: lines this does not know are passed over, and a transcript written
another way shows less. `preview = false` shows nothing, and `preview` may
be a preview of your own.

A session that still runs is not resumed, by Enter or from that list,
and a note says so: two Claudes would write the one session. It can be
forked. A session runs while the process the hook noted for it does, which
the daemon looks for: the hook's note alone outlasts a Claude that was ended
without saying so, as when its window is closed.

The sessions are those SimpleWindowManager's hook for Claude Code notes, a
file each in `%LOCALAPPDATA%\swm\mailbox\Agents`. A machine without the hook
has none and the picker is empty. A session shows once it has been asked
something, and one whose file does not say what folder it was in is left out.
Nothing a file says is run: the session's name is the file's, checked to be
one, and the folder is read out of the line the hook writes for copying, only
when that line is exactly what the hook writes for that session.

Options: `mailbox` (the folder the files are in), `preview` (above), `command` (what
starts Claude, `claude`), `quote` (how a folder is quoted where it is typed,
`nterm.git`'s for the machine without one), and `position`, `preview_visible` and `initial_query` as
of any picker.

## Rows piped in

A picker that has no rows of its own takes the program's: `items`, and a
picker of `nterm-daemon.lua` that has none, such as
`completions.powershell()` or an `Items` with no `items`. The daemon says
which when the picker opens, so a client sends rows only to one that takes
them. One given no rows is empty; until the client says there are no more, it
shows that it is still loading. A picker takes up to 100,000 rows: more are
left out and counted.

Rows piped into a picker that has rows of its own are refused: `npick` leaves
its stdin unread for one, and `Invoke-NtermPicker` throws `NAME takes no rows:
nothing can be piped into it.`

```powershell
# items: the piped objects; returns the chosen one, as it was.
$file = Get-ChildItem -File | Invoke-NtermPicker -DisplayProperty Name

# Its FullName instead.
$path = Get-ChildItem -File |
    Invoke-NtermPicker -DisplayProperty Name -ValueProperty FullName

# Into a picker of nterm-daemon.lua, which keeps its preview: each row's
# ToolTip is item.description to the preview's function.
$completions.CompletionMatches |
    Invoke-NtermPicker -DaemonPicker Completions -Parameters @{ commandName = 'Get-Item' } `
        -DisplayProperty ListItemText -ValueProperty CompletionText -DescriptionProperty ToolTip
```

```sh
git branch --format='%(refname:short)' | npick -q main
```

## npick

`npick` prints the value chosen. It exits 0 with the value on stdout, 130
when cancelled, and 2 on errors, with the reason on stderr after `npick:`, so
`sel=$(npick ...) || return` works in scripts.

```
npick [OPTIONS] NAME [KEY=VALUE...]
COMMAND | npick [OPTIONS] [NAME [KEY=VALUE...]]
```

NAME is a picker of the `nterm-daemon.lua` of the machine the shell is on, or
one of the daemon's own, `items` and `prompt`. Without a NAME it is `items`,
whose rows are stdin's lines. A picker that takes rows is given stdin's lines
whatever its name; any other leaves stdin alone, so a script, an editor or
cron may run `npick` with a stdin that holds nothing for it. `KEY=VALUE` are
the picker's parameters; `cwd` is the current directory unless one is given.

- `-q`, `--query TEXT`: what the picker opens with.
- `-d`, `--delimiter TEXT`: the field separator for `--display` and `--value`
  (a tab unless given).
- `--display N`: show field N (from 1) of each line instead of the whole line.
- `--value N`: return field N instead of the whole line.
- `--json`: each line is `{"text": ..., "value": ...}`.

The four of them say how rows are read, so they are refused for a picker that
takes none: `NAME takes no rows, so --json, --delimiter, --display and --value
do not apply`. `items` with a terminal for its stdin is refused before the
daemon is asked: `items reads its rows from stdin; pipe them in`.

For example, bind Ctrl+T in bash to insert a file:

```bash
__npick_file() {
  local file
  file=$(npick Files position=cursor) || return
  READLINE_LINE="${READLINE_LINE:0:READLINE_POINT}$file${READLINE_LINE:READLINE_POINT}"
  READLINE_POINT=$((READLINE_POINT + ${#file}))
}
[[ -n $NTERM_DAEMON ]] && bind -x '"\C-t": __npick_file'
```

[npick-completion.bash](../npick-completion.bash) is the bash counterpart of the
PowerShell profile's completion picker. Source it from `~/.bashrc`
(`deploy.sh` installs it to `share/nterm/` beside the app). In
nterm panes, Ctrl+Space lists what Tab would complete for the word at
the cursor, using bash-completion when it is installed; Enter replaces that
word, quoting file names. A key binding cannot enable readline's unquoting, so
for words containing quotes, backslashes or `~` it falls back to bash's own
file, directory and `$variable` completion.

## PowerShell

`Invoke-NtermPicker` is part of the NTerm PowerShell module
(`powershell\NTerm`), which build.ps1 installs as `share\nterm\powershell\NTerm`
beside the Lua modules. The session daemon names that folder to its shells as
`NTERM_SHARE`, on its own machine; one a window names is never passed on.
PowerShell 7.4+ and PSReadLine are required.

- `-DaemonPicker NAME`: the picker, `items` unless given.
- `-Parameters @{...}`: its parameters, each made a string.
- `-DisplayProperty`, `-ValueProperty`: what a row piped in shows, and what is
  returned for it. Without `-ValueProperty` the chosen object is returned as it
  was piped in.
- `-DescriptionProperty`: what the picker's preview is given of each row piped
  in, as `item.description`.
- `-PassThruResult`: the whole result (status, query, selection) instead of
  the value.
- `-CancelAfterSeconds N`: cancel the request N seconds after the picker
  opens. It is looked at between rows and while waiting, not while whatever
  feeds the pipeline is itself waiting.

It throws when the request fails, with the daemon's reason: `Picker request
failed (CODE): MESSAGE`.

```powershell
# Inspect status, query, and selection.
'first', 'second', 'third' | Invoke-NtermPicker -PassThruResult

# Cancelled by the client two seconds after the picker opens.
'first', 'second' | Invoke-NtermPicker -CancelAfterSeconds 2 -PassThruResult
```

For a portable set of bindings, see [profile.example.ps1](../profile.example.ps1).
It opens the pickers of `nterm-daemon.example.lua` (see
[Pickers of your own](#pickers-of-your-own-nterm-daemonlua)): Ctrl+T and
Ctrl+O search files and directories under the current directory, Alt+R
searches PSReadLine's saved history, and Ctrl+Space opens PowerShell's
completions. What each key does is in the module: `Add-NtermPickedPath`,
`Set-NtermLocationFromPicker`, `Set-NtermLineFromHistory`,
`Set-NtermLineFromRipgrep`, `Read-NtermPrompt`, `Complete-NtermLine` and
`Enable-NtermShellIntegration`, with `Invoke-NtermPicker`. The example only
says which key opens which picker, so a profile can copy it and change those.
It binds no key for text search: `nterm.example.lua` takes Ctrl+Shift+G for
its own Grep. To search from the shell for what is on the line, bind a key of
your own to `Set-NtermLineFromRipgrep -DaemonPicker Ripgrep`, which inserts an
`nvim` command for review. The example binds no keys outside an nterm pane,
where `NTERM_DAEMON_PIPE` is not set, and turns on the prompt marks
(`Enable-NtermShellIntegration`) wherever the module loads.

Each call opens a connection, makes its one request, and closes it: nothing is
held between calls, and a request is never sent again by itself. Escape
cancels from the picker. Ctrl+C closes the connection, which cancels the
picker; a closed connection receives no result. The function stops sending
after an early result, but it cannot make the commands feeding the pipeline
stop producing objects. For rows piped in it keeps each original object by
its id; use `-ValueProperty` to return a property instead.

Example PSReadLine binding:

```powershell
Set-PSReadLineKeyHandler -Chord Alt+f -ScriptBlock {
    $path = Get-ChildItem -File |
        Invoke-NtermPicker -DisplayProperty Name -ValueProperty FullName
    if ($null -ne $path) {
        [Microsoft.PowerShell.PSConsoleReadLine]::Insert("'" + $path.Replace("'", "''") + "'")
    }
}
```

Selections are returned as data; this binding quotes a path for PowerShell.
Nothing returned is evaluated, and the picker's own `action` is not run.

## Protocol

### Transport

The session daemon runs the pane's shell and sets in its environment:

```
NTERM_DAEMON=<the daemon's name>
NTERM_PANE=<the daemon's number for the pane>
NTERM_DAEMON_PIPE=\\.\pipe\nterm-session-<account>-<name>    (Windows)
NTERM_DAEMON_PIPE=/tmp/nterm-<uid>/<name>                     (Linux)
NTERM_DAEMON_PROGRAM=<the daemon's own program, whole>
```

These are not persisted or set globally. Shell descendants inherit them. None
is a secret: the pipe decides who may connect, not knowledge of its name.

A client opens the daemon's pipe (a Unix socket on Linux), the one the
windows themselves use, and speaks the daemon's framing: a `u32 little-endian
length`, then a kind byte, then for every kind but a control message a `u32`
number, then the payload.

1. The client sends a control message (kind 0) whose payload is
   `{"type":"pick","pane":<NTERM_PANE>}`.
2. From then on each message below travels as the payload of a frame of kind
   5, numbered 0, in both directions. The client sends `open` straight after
   step 1, without waiting.
3. A pane the daemon does not have is answered with the control message
   `{"type":"error","request":null,"message":"..."}`, and the connection is
   closed.

One connection is one request. There is no handshake, token or proof:
closing the connection ends the request.

The window has one conversation of its own with a program: the clipboard.
With `{"type":"shell","pane":<NTERM_PANE>}` as the first frame, the daemon
passes the program's messages to the window showing the pane, whose one
message may be `{"type":"clipboard_read","request_id":"…"}`, asking for the
text on the window's clipboard; see `nterm-daemon clipboard paste` in
[configuration](configuration.md#pasting-the-clipboard). The answer is a
`result` whose `status` is `ok` with the `text`, or `error` with a `code`
(`denied`, `unavailable`, `result_limit`) and a `message`; then the daemon
sends the control message `{"type":"shell_closed","channel":0}` and closes the
connection. Anything else the window is sent ends the conversation the same
way, unanswered. Pickers are never asked of the window.

### Requests

A request's `request_id` is given back in every answer to it. A message is
at most 1 MiB; a larger one is dropped unanswered.

```json
{"type":"open","request_id":"r1","picker":"Files","params":{"cwd":"G:\\src"}}
```

The daemon answers once a window has been asked to show the picker:

```json
{"type":"opened","request_id":"r1","rows":true,"previews":true}
```

`rows` says whether the picker takes the program's rows. The supplied clients
treat an `opened` without it as an error: `the session daemon did not say
whether the picker takes rows`. `previews` says whether the program will be
asked what shows for the rows it says to ask it of: see
[Previews the program gives](#previews-the-program-gives).

A picker that cannot be opened ends the request with an error result: code
`bad_request` for a name the daemon has no picker for, or a picker of the file
that cannot be one (the message says why), and `no_window` when no window is
showing the pane.

### Rows and results

Rows are sent in batches, each with the next `sequence` from 0, and each is
answered with an `ack` of its sequence. The supplied clients send one batch at
a time and keep each message under 1 MiB.

```json
{"type":"items","request_id":"r1","sequence":0,"items":[{"id":"a","text":"README.md","value":"G:\\src\\README.md"}]}
```

```json
{"type":"ack","request_id":"r1","sequence":0}
```

A row's `id` and `value` are optional: the id is its place among the rows,
and the value its `text`, without them. `description` is optional too: what a
preview of the file is given as `item.description`. So is `columns`, a list
of what the row shows in each column of a picker whose file names columns;
any other picker shows its `text`. A row is one line: line
breaks in its `text` show as spaces. Rows sent to a picker that takes none end
it with an error result, code `bad_request`: `this picker takes no rows`.

```json
{"type":"end_items","request_id":"r1"}
```

says there are no more, and is answered `{"type":"input_complete",
"request_id":"r1"}`. It does not close the picker, which may be accepted
before it. Version 1 returns a single selection:

```json
{"type":"result","request_id":"r1","status":"accepted","selected":[{"id":"a","text":"README.md","value":"G:\\src\\README.md"}],"query":"read"}
```

For a picker of its own rows the value is what the picker gives: a whole
path, a line, a command.

```json
{"type":"cancel","request_id":"r1"}
```

```json
{"type":"result","request_id":"r1","status":"cancelled","reason":"cancelled"}
```

The other reasons are `picker_closed` (Escape, or the picker closed in the
window), `window_left` and `closed_by_key`. The request is over with its
result. Errors are results with `status` `error`, a `code` and a `message`:
besides those above, `refused` when the window will not show the picker (it is
not enabled, another overlay is open, or the pane is not the one in use),
`source_failed` when what the picker lists could not be read or run, and
`no_such_row` when the row the window chose is no longer one of those sent. A client that leaves ends its
picker.

### The last picker, again

The daemon keeps the last picker of rows that ended over each pane, chosen
from or closed: the rows it listed, what was typed, and the row it was left
on, which is the one chosen if one was. It is kept only if it
had listed all its rows when it ended, so a search of files still walking is
not, and only if its rows take no more than about a gigabyte. One that is not
kept leaves the one before it kept. A picker that asks for text is not kept, and nor is one whose rows a function of the file gives.
The one kept goes with its pane.

It is shown again for whoever asked for it first, as only they know what is
done with a row of it.

A window asks with the action `ResumePicker`, for the pickers it opened
itself (`type = "Daemon"`) and those the daemon opened after them:

```lua
keys = { { key = "r", mods = "ALT|SHIFT", action = "ResumePicker" } }
```

A program is told what its picker is kept as in its result, `"kept":N`
(`null` when it is not kept), with accepted and cancelled alike, and
cancelled has `query` too. It asks for that one with `resume` in `open`, and
gives no rows:

```json
{"type":"open","request_id":"r2","picker":"Places","resume":7}
```

```json
{"type":"opened","request_id":"r2","rows":false,"previews":true,"resumed":7}
```

It goes on as any picker does: the program is asked what shows for the rows
it gave with `asks`, and is given the row chosen. A picker brought back keeps
the number it was first kept as. The request fails with `not_kept` when the
daemon has it no more: another picker was kept over the pane since, or it was
a window's.

What is listed is as it was when the picker ended: files made or removed
since are not seen. It opens on the row it was left on, and on the first row
found for what was typed where the window did not say which that was.

### Previews the program gives

What shows for a row is the picker's to say, in `nterm-daemon.lua`. A program
may say it instead for a row of its own, one it gives with `"asks":true`, in
a picker that has previews and takes rows (`opened` has `"previews":true`):

```json
{"type":"items","request_id":"r1","sequence":0,"items":[{"id":"7","text":"Foo.Bar()","asks":true}]}
```

When the row is rested on, the program is asked, by its `id`:

```json
{"type":"preview","request_id":"r1","preview":17,"id":"7"}
```

and answers when it can, with the same `preview`:

```json
{"type":"previewed","request_id":"r1","preview":17,"text":"class Foo {\n...","name":"Foo.cs","extension":"cs","syntax":"Auto","line":42}
```

`text` is what shows; `name`, `extension` and `syntax` say how it is coloured,
as a `Text` of `resolve` does; `line` is shown in the middle, marked. `"error"`
in place of `text` says why there is nothing to show. The answer is one
message, so at most 1 MiB.

The daemon waits for nothing: a row that asks is the program's to answer, and
the window waits 15 seconds, as for any preview. Only the answer to the row
last rested on is passed on. There is no message that stops an earlier one: a
program that is asked again may leave off what it was finding, and what it
says late is dropped. A row without `asks` shows what the picker's file says,
and the program is asked nothing. A picker with no preview of its own
(`items`) asks for none, whatever its rows say.

In place of `open`, a client may ask for a float beside its pane, which runs
a command line (the machine's shell when there is none) in a folder (a whole
path; where the pane's shell is when there is none):

```json
{"type":"float","request_id":"r1","command":"yazi","cwd":"G:\src"}
```

```json
{"type":"floated","request_id":"r1","pane":7}
```

The float is added to the pane's workspace as a picker's
`app:create_floating_pane` adds one, in the window that shows it. When what
it runs has ended the float goes, and the client is told with what:

```json
{"type":"result","request_id":"r1","status":"exited","code":0}
```

`cancel`, or leaving, ends what the float runs. A float that could not be
added is an error `refused`: no window shows the pane's workspace, or the
command could not be started. A window is not asked whether it will show a
float, so `picker_pipe.enabled` does not govern them.

### Security

A picker request is admitted by the session daemon's pipe or socket, as a
window is.

- On Linux the socket is in `/tmp/nterm-<uid>` (or the same under
  `$NTERM_TMPDIR`), a folder made with mode 0700 and refused if another
  account owns it, others can open it, or it is a link. The daemon checks the
  peer credentials of each connection and closes one from another account
  before reading it. Root has a daemon of its own.

On Windows:

- The pipe's access list grants read and write to the account alone, from
  any of its sign-ins, and its integrity label denies reads and writes from
  lower-integrity clients. Remote clients are refused
  (`PIPE_REJECT_REMOTE_CLIENTS`).
- For every connection the daemon uses `ImpersonateNamedPipeClient` and
  compares what the client is acting as, and what its process is, with the
  daemon's own account and elevation. A client of another user, or at another
  elevation, is closed before anything it sent is read. Identification level
  is enough, and is what the supplied clients ask for.
- The clients check the other end before sending, since a request can hold the
  shell's history. `npick` confirms that the process serving the connection
  has its own security context. `Invoke-NtermPicker` accepts only a local pipe
  named `nterm-session-...` and confirms that the pipe is owned by its user.

What a program can run is what the machine's `nterm-daemon.lua` names: it asks
for a picker by name and gives it strings. It cannot send a command or a
picker definition, and the program a `Command` picker runs is always the one
the file names. What it may say shows for a row of its own (`asks`) is text
for the window to lay out, as the row's own text is: nothing in it is opened
or run. A picker opened by a program returns its row: the file's
`action` is not run. Its keys are, as when a window opens it. The window shows
a program's picker only with `picker_pipe.enabled`.

The daemon does not check that a client was started from the pane's shell: any
program of the user may name any pane. Such a program could already connect as
a window, read the pane and type into it, so the check would protect nothing.
For the same reason none of this isolates the user from their own programs.
Executing a script, executable or configuration that an attacker can modify is
unsafe, more so in an elevated terminal. Argument arrays avoid implicit shell
concatenation but do not make dangerous tools or arguments safe.

An elevated daemon with an unelevated client has not been tested, nor has the
owner check in `Invoke-NtermPicker` when elevated.

References: [pipe ACLs](https://learn.microsoft.com/en-us/windows/win32/ipc/named-pipe-security-and-access-rights),
[pipe creation](https://learn.microsoft.com/en-us/windows/win32/api/namedpipeapi/nf-namedpipeapi-createnamedpipew),
[effective client security context](https://learn.microsoft.com/en-us/windows/win32/api/namedpipeapi/nf-namedpipeapi-impersonatenamedpipeclient).
