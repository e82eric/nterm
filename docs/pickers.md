# Pickers

Pickers provide a fuzzy query, selectable results, and optional previews inside
the active terminal pane. Type to filter; arrows, Ctrl+N, and Page Up/Down
move through results. Enter accepts and Escape cancels. Ctrl+P or Ctrl+Space
toggles the preview, Ctrl+Page Up/Down scrolls it, Ctrl+W focuses its copy mode,
and Ctrl+Shift+/ opens picker keybinding help.

## Built-in pickers

The five named built-ins are always available. With the default keybindings,
use the shortcuts below; theme selection is also available in the command palette.

| Built-in name | Purpose and acceptance behavior | Default presentation / shortcut |
| --- | --- | --- |
| `lines` | Nonblank logical scrollback lines; Enter enters copy mode at the selected line. | Bottom, scrollback preview visible; Ctrl+Shift+F. |
| `words` | Unique whitespace-delimited scrollback words (`\S+`); Enter pastes the word without submitting it. | Bottom, preview hidden; no default shortcut ([nterm.lua](../nterm.lua) binds Ctrl+Shift+P, [nterm.example.lua](../nterm.example.lua) Ctrl+Shift+.). |
| `themes` | Installed user and bundled Ghostty themes; Enter applies the selected theme for the session. | Cursor, score sorting, preview hidden; choose **Choose theme** in the palette. |
| `command_palette` | Application actions and configured pickers; Enter dispatches the selected action. | Center, workspace scope, preview hidden; Ctrl+Shift+P. |
| `prompts` | Commands entered at prompts, found by OSC 133 marks and [prompt patterns](configuration.md#prompt-patterns); Enter enters copy mode at the selected command. | Bottom, scrollback preview visible; no default shortcut ([nterm.example.lua](../nterm.example.lua) binds a picker of its own like it, `command_history`, to Ctrl+Shift+Z). |

The line-split picker is a contextual built-in: Ctrl+B opens it for the selected
scrollback result or copy mode cursor row. Its `line_break` settings control
presentation; it is not one of the five named `builtin_picker` binding targets.
See [Splitting a scrollback result](#splitting-a-scrollback-result) for its actions.
Error history and Messages are also available through the command palette;
[Messages and error history](configuration.md#messages-and-error-history) explains them.

Built-in picker presentation can be overridden separately from custom `pickers`:

```lua
builtin_pickers = {
    themes = { position = "Cursor", sort = "Score" },
    command_palette = { scope = "Workspace", position = "Center", preview_visible = false },
    lines = { preview_visible = true },
    words = { preview_visible = false },
    line_break = {
        preview_visible = false,
        -- position = "Center",
        -- result_rows = 7,
        -- preview_rows = 12,
    },
},
```

Bind these directly with `builtin_picker`, independently of custom picker names:

```lua
keys = {
    { key = "f", mods = "CTRL|SHIFT", builtin_picker = "lines" },
    { key = "p", mods = "CTRL|SHIFT", builtin_picker = "command_palette" },
    { key = ".", mods = "CTRL|SHIFT", builtin_picker = "words" },
    { key = "z", mods = "CTRL|SHIFT", builtin_picker = "prompts" },
}
```

Themes, command palette, lines, words, and prompts always exist, even when
omitted from the config. Their overrides accept the corresponding picker options
except `type`, `regex`, and `prompts`, which are built in. The source defaults are Themes,
CommandPalette, nonblank logical lines/Navigate, and unique `\S+` words/SendInput.
Lines preview starts visible; words preview starts hidden. The theme picker
defaults to Cursor position and the command palette to Center, both with
previews hidden. A built-in
override may also be a function of the same cursor context as custom picker
factories; its returned table is merged with defaults each time it opens.
For example, a words factory can seed `initial_query` and install a callback
to replace the word before the cursor.
`picker = "words"` references a custom picker, while `builtin_picker = "words"`
references the built-in. Names beginning with `builtin.` are reserved; internal
names such as `builtin.words` also identify built-ins in the command palette.

These are partial overrides: omitted line break values use the defaults (Bottom,
seven result rows, twelve preview rows, preview visible). `line_break` applies to
Ctrl+B in copy mode and in scrollback pickers. Alt+Left restores the parent
picker's position and preview state. Ctrl+P still toggles the line break preview.
Result rows must be 1–256 and preview rows 1–12. Source and selection behavior
remain built in; unknown picker names or fields are rejected. Manual config
reload applies these settings to subsequent line break openings.
Unmodified arrow and page keys continue to navigate the results.


## Scrollback picker

Press <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>F</kbd> to open the scrollback fuzzy
picker from terminal or copy mode. Nonblank logical lines stream newest first
from a frozen snapshot into `nfm-search-core`. In a pane whose shell runs in the
session daemon, the picker opens at once and the lines come when the daemon has
sent the pane's history; the query can be typed meanwhile, and if the history
does not come the picker's error line says why. Type to filter;
Ctrl+N, arrows, and Page Up/Down move through results. Enter enters copy mode at
the first nonblank cell of the selected line. Escape returns to the originating
mode.
Results fill upward from the query, with the first result at the bottom.
Arrow and page keys follow that visual direction; Ctrl+N moves to the next
result in ranking order. Ctrl+P toggles the preview when configured.

## Splitting a scrollback result

In a scrollback picker, **Ctrl+B** opens searchable pieces of the selected
result's first physical row. **Alt+Left** returns to the original source and
query; Escape closes the picker. Enter inserts the selected piece into the
terminal, and Ctrl+C copies it. These shortcuts appear in picker help.

In copy mode, **Ctrl+B** opens the same line-split picker for the copy cursor's
current physical row. Escape returns to copy mode with the cursor preserved;
Enter inserts the selected piece and exits copy mode. This entry point reuses
the frozen copy-mode snapshot and does not scan the full scrollback.

The shared `nfm-picker-sources::line_split` extractor prioritizes fixed-width
table fields and quoted/bracketed values before whitespace tokens and path/URL
components. It supports nested brackets, escaped and doubled quotes, and
punctuation-trimmed alternatives. Table detection samples up to ten neighboring
physical rows on either side and requires consistent gutters in at least three
rows. One-cell gutters also require an aligned next field and varying occupied
width of the preceding value; short detected fields such as `0` remain selectable.
Payloads preserve grapheme cell ranges for preview highlights.
Prompt text is split like the rest of the row, so the working directory in a
prompt is a candidate. Soft-wrapped rows are split individually.

## Command palette

The command palette is a named picker with `type = "CommandPalette"`. The default
bindings bind it to **Ctrl+Shift+P**, which
[nterm.example.lua](../nterm.example.lua) leaves as it is;
[nterm.lua](../nterm.lua) uses **Ctrl+Shift+Space**. Type to filter actions,
use the arrow keys to select one, and press Enter to run it. Escape closes the
palette and preserves the terminal's current copy mode and cursor.

Choose **Reload configuration** to reread the Lua configuration without restarting.
Picker definitions, Lua actions, keybindings, UI colors, terminal and picker fonts, the configured theme, and
floating-pane padding update after validation. A failed reload reports an error
and keeps the previous configuration. Existing pickers retain their Lua callbacks
until closed; subsequently opened pickers use the new definitions. Removing a UI
color override restores the active theme's color. Explicit command-line theme
settings retain precedence, as do command-line font family and size settings.
Ghostty preserves a font size adjusted with its zoom actions until the size is reset.
Omitted font settings retain their current values. Shell command and scrollback-limit changes
require restarting the application. This action does not reload Ghostty's native
configuration files or watch for file changes.

The action is always listed, even without a shortcut. To bind it in Lua:

```lua
keys = { { key = "r", mods = "CTRL|SHIFT", action = "ReloadConfig" } }
```

Palette entries use NFM's structured store with aligned `Action` and `Shortcut`
columns. Ordinary text uses fuzzy matching; structured queries can filter or sort
columns, for example `/:Action=~floating` or `/!Ascending==Action`.

The palette lists new window, floating pane, search, copy mode, quick select,
command navigation, and named picker actions. It displays configured picker
shortcuts and includes pickers without a binding. Unavailable actions are omitted:
closing a floating pane requires an existing pane, and entering or exiting copy
mode depends on the target pane's state. Empty Items sources without a provider
and Command sources requiring unresolved request parameters are omitted. Lua factories
run only when their picker is selected.

The command palette, the theme picker and the messages picker open over the
window, or in the active pane's area with `scope = "Pane"`. They open in a
window with no workspace too, where the palette lists only the actions that
need none. Pane actions target the active pane; choosing an action closes the
picker before dispatching it. Terminal input is blocked while one is open. The
palette opens over another picker, search or quick select, which is there
still when it closes. A pane cannot open any of the three: Lua
`app:replace_picker` and `app:push_picker`, and a factory that returns one, are
refused with `Could not open picker`.

Define it and its shortcut alongside other pickers in the returned Lua table:

```lua
pickers = {
  commands = {
    type = "CommandPalette",
    position = "Center",
    preview_visible = false,
  },
},
keys = {
  { key = "Space", mods = "CTRL|SHIFT", picker = "commands" },
},
```

Duplicate shortcuts across picker and action bindings are rejected.
Add these entries to your existing `pickers` and `keys` tables. You can choose any
name or binding and use normal `position`, `initial_query`, `preview`, and
`preview_visible` options. Previews start hidden by default for this source.
Palette pickers are excluded from the catalog. Selection always dispatches the
catalog's typed action; `enter_action` and custom Lua `action` are unsupported.

## Custom pickers in Lua

Add definitions to the `pickers` table returned by your
[Lua configuration](../nterm.lua), then bind them with `picker = "name"`.
Merge examples into your existing tables rather than creating duplicate fields.
Providing `keys` replaces the complete shortcut list; retain any application
and built-in picker bindings you still want.

| Source type | Candidates | Acceptance |
| --- | --- | --- |
| `Scrollback` | Frozen logical lines, or matches extracted with `regex`. | `Navigate` enters copy mode; `SendInput` pastes text. |
| `FileSystem` | The configured `roots` and the paths under them, with depth and file/directory filters. | Paste the raw path without quoting or Enter. |
| `Items` | An `items` Lua provider, or JSON items in the `items` parameter it is opened with. | Paste the selected value by default. |
| `Command` | Lines streamed from an executable's stdout. | Paste the selected line by default. |
| `File` | Lines of a text file, optionally newest first. | Paste the selected line. |
| `Themes` | Installed themes. | Apply the selected theme. |
| `CommandPalette` | Application actions and configured pickers. | Dispatch the selected action. |
| `ErrorLog` | Session error history. | Close the picker; the preview shows the full message. |

Named pickers and their shortcuts can also be defined in Lua:

```lua
pickers = {
  lines = { type = "Scrollback", position = "Bottom", enter_action = "Navigate" },
  words = { type = "Scrollback", position = "Cursor", regex = [[\S+]], enter_action = "SendInput" },
  files = { type = "FileSystem", position = "Center", files_only = true, max_depth = 0, enter_action = "SendInput" },
},
keys = {
  { key = "f", mods = "CTRL|SHIFT", picker = "lines" },
  { key = "p", mods = "CTRL|SHIFT", picker = "words" },
  { key = "o", mods = "CTRL|SHIFT", picker = "files" },
},
```

These fields belong inside the returned configuration table.


## Dynamic Lua picker factories

Picker names can also map to functions. The function runs when its keybinding,
the command palette or `app:push_picker` opens the picker, and returns the same
table as a static picker:

```lua
pickers = {
  context = function(cursor)
    local word = cursor.line_before_cursor:match("([^%s]+)$") or ""
    return { type = "Scrollback", regex = [[\S+]],
             initial_query = word, enter_action = "Navigate" }
  end,
},
```

The session daemon that runs the pane's shell says what is at its cursor, as
it does for the pickers of its own `nterm-daemon.lua`, so both are told the
same (see [picker-pipe.md](picker-pipe.md)). `cursor.line` is the cursor's
row, with the spaces at its end left off; a line that wrapped is given as the
row the cursor is on. `line_before_cursor` is the cells before the cursor
with their spaces kept, a wide character once, and, at the last column with
the cursor waiting to wrap, that column's character. `cursor_column` is the
zero-based cell column. The picker opens once the daemon has answered; keys
typed meanwhile go to the shell. A pane whose shell has not started, or whose
daemon is gone, opens no such picker, and says why.
`context.cwd` is the shell's working directory if it reports one with OSC 7
(see [Shell working directory](#shell-working-directory)), otherwise `nil`.
In copy mode, `copy_line` is the line the copy-mode cursor is on and
`copy_line_before_cursor` is its text before the cursor; the character under
the cursor comes after that. A line that wraps over several rows is given
whole, so a word that runs over the end of a row is not cut. Both are empty
outside copy mode. The word under the cursor is then, for example:

```lua
local before = context.copy_line_before_cursor
local after = context.copy_line:sub(#before + 1)
local word = (before:match("(%S*)$") or "") .. (after:match("^(%S*)") or "")
```

This is terminal output, not PSReadLine's private edit buffer. `initial_query`
works for both static and function pickers. The function may choose `type`,
`position`, `enter_action`, `action`, and other type-specific fields on every invocation.
Function results use the same validation as static definitions; errors are
printed and the picker stays closed.

## Lua modules

`require("name")` loads `name.lua` (or `name/init.lua`) from the config file's
directory, then from the modules installed with the app in
`share/nterm/lua`. Dots become directories: `require("nterm.git")`
loads `nterm/git.lua`. A module beside the config replaces a bundled one of
the same name. The current directory is never searched, and native (C) modules
cannot be loaded. The config is evaluated again in each preview worker, so
modules load there too.

The app bundles `nterm.git`, with commit and branch pickers that run git
directly and work in bash and PowerShell 7 on Linux and Windows:

```lua
local git = require("nterm.git")
return {
  pickers = {
    -- Commits of all branches, remote branches and tags, newest first, in
    -- Hash / Date / Branch / Author / Subject columns. Enter puts in the hash.
    ["Git commits"] = git.commits(),
    -- Local and remote branches. Enter puts in the branch's name.
    ["Git branches"] = git.branches(),
  },
}
```

Each opens filtered by the word before the cursor, and Enter puts what is
chosen in that word's place. Nothing is run: type the command first, then
open the picker. `git switch ` and Git branches gives `git switch main`;
`git switch fe` gives the same, with `fe` the query. The word is the run of
letters, digits and `. _ / \ - : @ { } ~ ^ + = ,` (and any character that is
not ASCII) just before the cursor, with the quote before it when that quote
follows a space or starts the line. So a prompt that ends in `>`, `$`, `#`,
`%` or a space is not part of it: at an empty `C:\src>`, `PS C:\> ` or
`me@host:~$ ` there is none, and what is chosen is only typed. A prompt that
ends in another character with no space after it, such as `❯` or `λ`, is
taken as part of the word. A word that starts with `-` is an option, not a
word: `git commit --fixup` with no space after it keeps the option, and the
hash goes in after a space. The word is read from the cursor's row alone, so
of a word that wrapped onto it from the row above only the part on the
cursor's row is replaced. Each character of the word is erased with one
Backspace, so a character typed as several code points, such as a letter
with a combining accent, may have one character too many erased before it
in bash. `require("nterm.cursor")` gives the same word to pickers of your
own: see `lua/nterm/cursor.lua`.

All accept `position` (default `Cursor`) and `preview_visible` (default
`false`; Ctrl+P shows `git show` for a commit, or how far a branch is ahead
of or behind the current one and its recent history). Hashes go in as they
are. Branch, tag and file names come from remotes and others, and can contain
characters a shell interprets, so they are quoted when they need it: `quote`
defaults to `git.quote.powershell` on Windows and `git.quote.posix`
elsewhere; pass the other to match the shell you run. `git.quote.posix`
leaves a name of letters, digits and `. _ / - + = : , @` bare, and quotes
any other, so `\` and `~` are quoted. `git.quote.powershell` leaves a name
bare that starts with a letter, a digit or one of `. _ / \ ~` and has only
those, `-` and `:` after it; it quotes `+ = , @` and anything that starts
with `-` or `:`. A remote branch goes in as it is
listed (`origin/x`).

The module has more pickers, configured the same way:

| Function | Rows | Enter | Ctrl+P |
| --- | --- | --- | --- |
| `git.status()` | `git status --short` lines, paths relative to the shell's directory | The path, quoted | Staged and unstaged diffs, or an untracked file's text |
| `git.cherry_pick()` | Branches | Opens the picker named by `commits` (default `"Git cherry-pick commits"`) | Ahead/behind and history |
| `git.cherry_pick_commits()` | That branch's commits not in the current one, without merges or commits already applied | The hash | `git show` |
| `git.stashes()` | Ref / Date / Message | The stash's ref, quoted (`git stash apply 'stash@{0}'`) | The stash's patch |
| `git.reflog()` | Hash / Entry / Date / Action, including commits no branch points to | The hash | `git show` |
| `git.file_history()` | Tracked files under the shell's directory | Opens the picker named by `commits` (default `"Git file history commits"`) | The file's last 15 commits |
| `git.file_history_commits()` | Commits that changed that file, following renames | The hash | That commit's change to the file |
| `git.fixups()` | Commits on the current branch not on its upstream (or on `base`) | The hash, for `git commit --fixup` | `git show` |
| `git.tags()` | Tag / Date / Subject, newest first | The tag, quoted | `git show` |

`git.cherry_pick_commits` takes the branch from the `range` parameter that
`git.cherry_pick` passes with `app:replace_picker`, and
`git.file_history_commits` takes the `path` parameter from `git.file_history`,
so configure each pair, under the name given to `commits`; opened on its own
the second picker reports a missing parameter. The second of each pair opens
with no query, since the word was the first one's, and Enter puts the hash in
the word's place: `git show src/a`, a file, then a commit, gives
`git show 1a2b3c4`.

The app also bundles `nterm.github`, which finds a repository on GitHub and
opens a workspace in it:

```lua
local github = require("nterm.github")
return {
  pickers = {
    GitHub = github.search(),
    ["GitHub repos"] = github.repos { root = "C:/src" },
  },
  keys = { { key = "h", mods = "CTRL|ALT", picker = "GitHub" } },
  -- A row for it in the picker of workspaces, which a window with no
  -- workspace shows: see workspaces.md.
  workspaces = { actions = { "GitHub" } },
}
```

`GitHub` asks what to search for, in GitHub's own search syntax (`fuzzy
language:rust`, `user:junegunn`), and shows up to 100 repositories it finds on
top, in Repo / Stars / Language / Description columns, in GitHub's order.
GitHub is asked once; typing narrows what it found. Enter makes a workspace
and goes to it: in `root/NAME` when that folder is there, and otherwise in a
shell that runs `git clone` into it from `root` and goes in, staying in
`root` if the clone fails. A folder is looked for by the repository's name
alone, whoever its owner is. The search is run by Windows' own PowerShell
there and by PowerShell 7 (`pwsh`) anywhere else, and the clone by `git`, in
a `pwsh` on Windows: those have to be on the PATH. It sends the token in `GH_TOKEN` or
`GITHUB_TOKEN` when the window has one; without one only public repositories
are found, and GitHub answers ten searches a minute. See `lua/nterm/github.lua`
for its options.

`nterm.gitlab` is the same for a GitLab, the one at `host` (`https://gitlab.com`
without one), whose projects show in Project / Stars / Description columns,
the most starred first:

```lua
local gitlab = require("nterm.gitlab")
-- The same for both pickers: each takes what is its own.
local ours = { host = "https://gitlab.example.com", credential = "nterm-gitlab", root = "C:/src" }
return {
  pickers = {
    GitLab = gitlab.search(ours),
    ["GitLab repos"] = gitlab.repos(ours),
  },
  workspaces = { actions = { "GitLab" } },
}
```

A project in a group inside a group (`group/sub/project`) is cloned by its
whole path and looked for under `root` by its own name, the last part.

The clone is over https. With `ssh = true` it is over ssh, from
`git@gitlab.example.com:group/project.git`, with the key ssh has for that
GitLab; the search is over https either way. A GitLab whose ssh is on another
port, or has another user, is said whole, and nothing after it:

```lua
local ours = { host = "https://gitlab.example.com", ssh = true, root = "C:/src" }
local theirs = { host = "https://git.example.com", ssh = "ssh://git@git.example.com:2222", root = "C:/src" }
```

A token in an environment variable is in the environment of every program
the window starts. `credential` names one that Windows Credential Manager
keeps instead, which the search reads as it runs: the token is then in no
file as it is, in no program's environment, and never on a command line. It
is kept with the `CredentialManager` PowerShell module, as the user nterm
runs as, and one that only finds projects needs no scope but `read_api`:

```powershell
Install-Module CredentialManager -Scope CurrentUser
New-StoredCredential -Target nterm-gitlab -UserName token -Password TOKEN -Persist LocalMachine
```

With `credential` named and no such module the search fails and says so. With
none named the token is the one in `GITLAB_TOKEN`, and with neither only
public projects are found. `github.search { credential = "…" }` reads
GitHub's token the same way, before `GH_TOKEN` and `GITHUB_TOKEN`.

## Picker sources and common options

Every picker accepts `scope = "Pane"` or `"Workspace"`. Pane scope is the default;
command palettes default to workspace scope. Workspace pickers draw across the
workspace content while their terminal context and result destination stay with
the originating pane. Cursor anchors remain pane-relative. Switching workspaces
or focusing another pane cancels a workspace picker. See the
[workspace guide](workspaces.md) for configuration examples.

Every picker type accepts `position = "Top"`, `"Center"`, `"Bottom"`, `"FullPane"`, or
`"Cursor"`; the default is `"Bottom"`. Cursor placement puts the query near
the live terminal cursor, or the copy cursor when opened from copy mode, and
shows the panel below it when there is room, otherwise above it. The panel
stays inside the terminal or floating pane. If the cursor is outside the
visible viewport, placement falls back to Bottom.

Ctrl+Shift+F toggles full-pane placement for any picker. The query
and selected result stay unchanged; preview copy mode resets and content rewraps.
Press it again to restore the configured placement. A picker configured as
FullPane temporarily switches to Center. Custom picker bindings can override
the shortcut.

`FullPane` fills the configured scope: the originating terminal or floating pane,
or the workspace content with `scope = "Workspace"`. Set `result_rows` (1–256,
default 7) to reserve result rows; the preview uses all remaining complete rows
after the query, optional header, and padding. Resizing recalculates the preview
height. `preview_rows` is ignored in this mode. Hiding the preview leaves the
remaining area blank, and very small panes reduce result rows to keep the query
accessible. Named definitions and picker factories support `result_rows` in
every position.

```lua
Details = {
  type = "Items",
  items = { { text = "Example", value = "example" } },
  position = "FullPane",
  result_rows = 7,
  preview_visible = true,
  preview = { type = "Text", text = "{item}", wrap = true },
}
```

### Layouts

A layout is a place and a size under a name of your own, in the top-level
`picker_layouts`. A picker takes one by giving its name as its `position`:

```lua
picker_layouts = {
  lsp_full = {
    position = "Center",
    padding = { top = 5, bottom = 5, left = 5, right = 5 },
    result_rows = 10,
    preview_rows = "Fill",
  },
  narrow = { padding = { left = 30, right = 30 }, preview_rows = 20 },
},
pickers = {
  Details = { type = "Items", items = { ... }, position = "lsp_full" },
},
```

- `position`: `"Top"`, `"Center"`, `"Bottom"`, `"Cursor"` or `"FullPane"`.
- `padding`: the cells left free at each edge of the pane, or of the workspace
  with `scope = "Workspace"`: rows above and below, columns at the sides. One
  number is all four; a table names those it has, and the rest are 0. The
  picker goes by `position` inside what the padding leaves, with no margin of
  its own. `"Cursor"` still opens beneath the cursor's row. In a pane too
  small for it the padding shrinks, so that 20 columns and 6 rows are left.
- `result_rows`: 1–256.
- `preview_rows`: 1–256, or `"Fill"`: the picker takes all the height the
  padding leaves, and the preview the rows the results leave of it, as
  `FullPane` does of the whole pane. `position` then says nothing.

What a layout leaves out is as the picker has it; what it says is the
layout's, whatever the picker says beside it. A name `picker_layouts` has no
layout of is an error, and a layout cannot be named as a position is.
Ctrl+Shift+F still toggles the whole pane. An `Argument` prompt and an
`Output` page take a layout's `position` and nothing else of it.

A picker a session daemon runs takes the window's layouts too. A `type =
"Daemon"` entry names one as any picker does. One opened from a shell, or from
Neovim, names it as its `position` parameter (`npick Files position=lsp_full`,
`lsp.references { position = "lsp_full" }`), and a picker of
`nterm-daemon.lua` as its `position`. The daemon sends the name and the
window showing the pane looks it up in its own `picker_layouts`: a name it has
none of changes nothing, so one `nterm-daemon.lua` serves windows that have
the layout and windows that do not.

Set the top-level `picker_defaults = { unique = true }` to enable deduplication
by default for Scrollback and Command pickers, including function-defined
pickers. Individual definitions can override it with `unique = false` or
`unique = true`. The global default is `false`; Items and FileSystem pickers
are unaffected.

`Scrollback` regexes,
`FileSystem` options, and `Command` arguments have separate schemas: fields from another picker type
are rejected. Candidate sources support an `action` callback; CommandPalette
dispatches its built-in actions instead. `Scrollback` also supports
both `enter_action` values. Omitting `type`
defaults to `Scrollback`. Scrollback regexes
extract individual candidates from logical
lines (joining soft wraps, never separate hard lines). The default extracts whole
nonblank lines without surrounding whitespace. Extraction uses Rust's `regex`
syntax; lookaround and backreferences are unsupported. Empty matches are skipped.
Each candidate retains its exact snapshot cell range, including Unicode text.
Set `unique = true` on a Scrollback picker to keep only the bottom-most
occurrence of each extracted value. Matching is exact and case-sensitive;
the default is `false`, which retains duplicates.
`Navigate` enters copy mode at its first cell. `SendInput` returns to the live
terminal and pastes the matched text without pressing Enter, including when the
picker was opened from copy mode.

`FileSystem` supports `roots` (a list of directory paths), `max_depth`, `files_only`,
and `directories_only`. Each root is a row too, unless `files_only`. Empty or omitted roots use the application's working
directory, which may differ from the shell's current directory. Relative roots
are resolved against the application working directory. `max_depth = 1` scans
immediate children; zero or omission means unlimited depth. File and directory
filters cannot both be true. Filesystem pickers only support `SendInput`, pasting
the raw path without shell quoting or Enter. Regex extraction is scrollback-only.
An optional preview can show the selected path's contents.

`layout` chooses how each path is drawn:

| Value | Result row |
| --- | --- |
| `"Path"` (default) | The path on one line |
| `"NameDir"` | A file-type icon, the file or directory name, then its parent directory in muted text, on one line |
| `"NameOverDir"` | A file-type icon and the name in larger text, above its parent directory |

Icons come from the file name, and directories get a folder icon.

Search and the inserted value always use the full path, and `result_rows`
still counts results, so `"NameOverDir"` makes the picker about twice as tall.
The parameters it is opened with can override the layout with `params.layout`. With the card
layouts, match highlighting runs over the name and then the directory, so a
query typed in path order, such as `srcmain`, ranks the same but may highlight
only part of the match.

`Items` takes its candidates from `params.items` (as `app:push_picker` gives it), a JSON-encoded
array of `{ "text": "display label", "value": "text to insert" }`, or from an
`items = function() ... end` Lua provider. The provider runs each time the picker
opens, so it can read a file that changes during the session. Lua has
the standard `io` and `os` libraries and a `nterm.json_parse(string)` helper.
It has no filesystem scan or terminal snapshot. Without an action callback,
Enter pastes the chosen value. Item lists are limited to 2,000 entries.

`Argument` has nothing to pick from: it opens a one-row prompt that takes text
as typed, and Enter runs the required `action` callback with that text as `item.value` and
`item.text`. `prompt` replaces the `>` before the text and `placeholder` is
shown muted while nothing is typed. Of the options every picker takes, it uses
`position`, `scope` and `initial_query`. The prompt stays open after Enter, so the
action either shows a page on top with `app:push_picker` or closes it with
`app:close_picker()`. The sample `Grep` picker asks for text and pushes
`Ripgrep` with it as `pattern`. A shell can ask for text the same way and do
what it likes with it: see `prompt` in [picker-pipe.md](picker-pipe.md).

`Daemon` is one of the pickers of that machine's `nterm-daemon.lua`, named by
`picker`, such as `Files`, `Directories`, `History` and `Ripgrep` made with the
modules `nterm.files`, `nterm.history` and `nterm.ripgrep` (see
[picker-pipe.md](picker-pipe.md) for what each takes). The daemon lists and
searches where the pane's shell is and the window draws the rows, so it works
the same for a shell on another machine (a workspace on a remote), where the
other kinds would read the window's own files. The parameters it is opened with are the
daemon picker's: `app:push_picker("Ripgrep", { pattern = item.value })` gives
`Ripgrep` its pattern, and `cwd` is the shell's working directory when the
shell reports it. Enter runs the `action` callback with the row as `item`, or
without one types the row's value into the pane. Of the options every picker
takes, it uses `position` and `initial_query`; its previews are the daemon's
own, shown at open unless `preview_visible = false`. The sample `Ripgrep` picker is one.

`Output` has nothing to pick from either: it runs the `args` array without a
shell and shows what the program prints, standard output and standard error
together with their colors, while it runs. An argument consisting of `{name}`
is replaced with the parameter of that name, so another page opens it with
what to run on: `app:push_picker("Answer", { question = item.value })`. A name
is letters, digits and `_`; anything else in braces, such as a JSON object, is
passed as written. It runs
in the request's `params.cwd`, else the configured `cwd`, else the shell's
working directory when known. The page stays at the end as more arrives until
you move up, and follows again from the last row. `j`/`k` and the arrows move,
`/` searches, `v` and `y` select and copy. Escape ends a search or a selection
first, then goes back to the page beneath; the program is stopped when the
page goes. `rows` is its height (24 unless set), and of the options every
picker takes it uses `position` and `scope`. It is not listed in the command
palette, since it needs its parameters.

`format = "Markdown"` lays the text out as markdown instead of as a terminal
shows it: headings, lists, quotes, tables, links and emphasis are drawn, and
fenced code is highlighted for its language. It is laid out again as more
arrives, so a fence or a list that is still being printed fills in as it comes.
ANSI colors are not read in markdown.

An `Output` can say what to show for each line the program prints, with
`line = function(line) ... end`. It gets a line of standard output without its
line ending and returns the text to add, or `nil` to show nothing for it. The
text is added as returned, so a line that should end one returns its own
`"\n"`. Standard error, and how the program ended if it failed, are shown as
they are. This is for programs that print something other than what you want
to read, such as one JSON object per line:

```lua
Answer = {
  type = "Output",
  format = "Markdown",
  args = { "claude", "-p", "--output-format", "stream-json",
           "--include-partial-messages", "--verbose", "{question}" },
  line = function(line)
    local ok, event = pcall(nterm.json_parse, line)
    if not ok or type(event) ~= "table" then return line .. "\n" end
    if event.type == "stream_event" then
      local delta = event.event and event.event.delta
      return delta and delta.text
    elseif event.type == "result" and event.is_error then
      return "\n\nError: " .. tostring(event.result) .. "\n"
    end
  end,
},
```

The function runs in the terminal's own thread as the page is drawn, so it
should only work on the line it is given. If it fails, the page says so and
shows no more.

`Command` runs the configured `args` array without a shell and streams stdout
lines into the fuzzy picker. An argument consisting of `{pattern}` is replaced
with `params.pattern`, from the parameters the picker is opened with (as
`app:push_picker` gives them); other `{name}` arguments can use other
parameters. `params.cwd` overrides optional configured
`cwd`; without either, the command runs in the shell's working directory when
known (see below), otherwise the application's. The command stops when the picker closes. Without an `action` callback,
Enter pastes the selected line. The sample `Ripgrep` picker shows how to use
`rg --vimgrep` and open a result in Neovim.
For commands whose output uses continued lines, set `line_continuation` to the
line-ending marker (for example, `` "`" `` for PowerShell history). Continued
lines appear as one result joined with spaces; accepting it removes the markers
and restores newlines. An unfinished group is kept when the command exits.
Set `columns = { "Name", ... }` on a Command picker to show its output as a
structured table: each line is split on `delimiter` (default tab) into those
columns, with a header row, aligned cells and the same column queries as the
command palette (`/:Branch=~main`). Missing fields are empty and extra
delimiters stay in the last column. The accepted value, and `{item}` in
previews, is still the whole output line. `columns` cannot be combined with
`line_continuation` or `unique`.
Set `unique = true` on a Command picker to retain only the first occurrence
of each exact accepted value in the process output. Deduplication happens after
continuation lines are joined. The default is `false`.

`File` streams the lines of a text file without running a process. `path` is
a file path, or `{name}` for a parameter such as `{history}`; a
relative path resolves against `params.cwd`. Set `reverse = true` to read from
the end so the newest lines appear first, which suits history and log files.
`line_continuation` and `unique` work as for `Command`: continued lines stay in
file order within their result in either direction, and with `reverse` the
`unique` copy kept is the newest. The file's length is read once when the
picker opens. File pickers only support `SendInput`.

```lua
History = {
  type = "File", position = "Cursor", sort = "Source",
  path = os.getenv("APPDATA") .. "/Microsoft/Windows/PowerShell/PSReadLine/ConsoleHost_history.txt",
  reverse = true, line_continuation = "`", unique = true,
},
```

### Shell working directory

Pickers opened with a key binding run commands and previews in the shell's
current directory when the shell reports it with OSC 7. The application then
sets `params.cwd` to that directory, unless the parameters give `cwd` or a
`Command` definition configures its own `cwd`. Factories also receive it as
`context.cwd`. Ghostty accepts `file://` URLs and `kitty-shell-cwd://` URLs
from the local host only. For bash, report it before each prompt:

```bash
__report_pwd() { printf '\e]7;kitty-shell-cwd://%s%s\a' "$HOSTNAME" "$PWD"; }
PROMPT_COMMAND="__report_pwd${PROMPT_COMMAND:+; $PROMPT_COMMAND}"
```

Without OSC 7, commands run in the application's working directory.

## Preview configuration

Use a Dynamic preview when Lua should choose the provider and external tools:

```lua
preview = {
  type = "Dynamic",
  max_bytes = 10 * 1024 * 1024,
  resolve = function(item, params)
    local extension = (item.value:match("%.([^./\\]+)$") or ""):lower()
    if extension == "png" then
      return {
        type = "Command", output = "Image", cwd = params.cwd,
        args = { "ffmpeg.exe", "-loglevel", "error", "-i", item.value,
          "-frames:v", "1", "-f", "image2pipe", "-vcodec", "png", "pipe:1" },
      }
    end
    local path = item.path or item.value
    -- Resolve relative paths against params.cwd as appropriate.
    local file = assert(io.open(path, "rb"))
    local contents = file:read(1024 * 1024) or ""
    file:close()
    return { type = "Text", text = contents, name = path,
      syntax = "Auto", theme = "gruvbox-dark" }
  end,
}
```

The Dynamic resolver runs on a pool of dedicated Lua threads once per selection, returning
owned data. Each thread has a separate Lua state that evaluates the same configuration
source immediately when configuration loading/reload creates the worker, retaining
captured helpers and settings. Initialization runs in the background without waiting
for the first preview request. Initialization errors are printed to stderr and
reported by subsequent preview requests. Keep configuration evaluation
free of side effects: it runs in the UI state and each preview state. Reload creates
new workers from the new source; existing previews retain their original configuration.
Factory preview workers initialize when the factory is resolved, once its runtime
picker context is available, and before receiving selection requests.
NFM handles rendering, VT parsing, image decoding, stale results, and repainting.
It receives `item.text`, `item.value`, and `params`; filesystem items also expose
`item.path`. Return `nil` for a blank preview. Command plans accept `args`,
`cwd`, `output` (`Ansi` by default, or `Text`/`Image`), optional `center_line`
for Ansi, and `success_exit_codes` (default `{0}`). Command working directories
fall back to `params.cwd`; arguments are passed literally, without implicit placeholders.
Returned plans cannot contain another Lua callback or Dynamic preview.

Within Dynamic resolvers, use Lua's `io.open(path, "rb")`, `file:read`, and
`file:close` to read file bytes. The sample bounds reads to 10 MiB and checks
for NUL bytes or invalid UTF-8 with `utf8.len` to classify binary content.
Lua samples the first 4 KiB before loading text; binary previews use `file:seek("end")`
to report the full size without reading the rest. A split UTF-8 character at the
sample boundary is completed before classification. Oversized text is truncated
within the 10 MiB byte budget, with a warning appended at the bottom and no split
UTF-8 character. Lua owns path resolution,
syntax choice, and binary metadata formatting.
Standard Lua has no directory iterator. The sample uses
`preview.directory_items(path)`, a Rust-backed helper available only inside a
Dynamic preview resolver. It returns entries sorted by name, each containing
`name` and `is_directory`, or `nil` for a regular file. Missing paths and IO errors
raise Lua errors. Hidden entries are included; symlinks are not followed when
classifying entries. Lua formats the listing, appending `/` for directories.
Enumeration checks cancellation between entries and bounds returned names by
the preview byte limit and 100,000 entries. It runs on the Lua preview pool,
without launching a subprocess. Native filesystem calls can still block one lane.
No Rust-backed `preview.read_file`, `read_lines`, or `is_directory` API is provided.

`preview.run {args={"ffmpeg.exe", ...}, cwd=params.cwd, timeout_ms=10000}` runs
literal arguments and returns `{stdout=bytes, stderr=bytes, exit_code=number}`.
Check `exit_code` before using output. Both streams are bounded; cancellation,
timeout, and excessive output raise a Lua error. The default timeout is five seconds,
with a maximum of two minutes.

Cancellation releases the Lua resolver while process creation or cleanup is
still pending. The background job retains responsibility for terminating and
reaping the direct child. At most four command jobs run concurrently across
preview workers; waiting for a slot also observes cancellation and timeout.
Each picker also has four independent Lua preview contexts, initialized on
load/reload. A blocking native Lua file read occupies one context while newer
requests can use another. Reads already in the OS finish naturally; canceled
results are discarded. If all four contexts are blocked, newer requests wait.
Resolver closures retain separate state in each context: do not rely on mutable
Lua state being shared between selection requests.
The file-preview sample probes files with `io.open` before attempting a directory
listing. Directory listing uses a native helper rather than a command.

Return `{type="Ansi", bytes=result.stdout}` to preserve ANSI colors and text
copy/search after running a command in Lua. Optional `center_line` follows the
same coordinate convention as ANSI Command plans.
Return `{type="Image", bytes=result.stdout}` for
encoded image data; binary strings require no base64 encoding.

Selection changes cancel queued work, Lua instruction loops, and helper commands.
Ordinary blocking `io`/`os.execute` calls still run off the UI thread but cannot be
interrupted by the Lua hook. Use `preview.run` for commands; cancellation terminates
the direct child, so invoke FFmpeg directly rather than through a shell that spawns it.
File-system calls can also wait for the operating system before observing cancellation.
Preview state is separate from mutable globals used by UI actions.

Dynamic resolvers can also supply text directly, without a filesystem reader:

```lua
return {
  type = "Text",
  lines = { "fn main() {", "    println!(\"hello\");", "}" },
  syntax = "Rust", theme = "gruvbox-dark",
}
```

Text plans require exactly one of `text` (a string) or `lines` (a list). They also
accept `name` and `extension` as Auto syntax hints, `center_line`, and `highlight_line`.
For example, `{type="Text", text=contents, extension="cs", syntax="Auto"}`
selects C# from NFM's bundled definitions. A leading dot is optional. Filename-specific
rules take precedence over the extension; explicit syntax choices take precedence
over both. Unknown extensions fall back to filename/first-line detection, then plain text.
The sample checks the initial file bytes for binary content before selecting syntax,
returning binary metadata with `syntax="PlainText"` and no extension hint.
Lua supplies an owned snapshot. Rust hosts can supply a `TextSource` worker
reader instead. `nfm-preview-text` owns rendering and never opens files.
Ghostty's Lua API does not accept File preview plans; Lua resolvers supply
Text or Image data instead. NFM's filesystem adapter remains unused by Ghostty.

Dynamic limits inherit `picker_defaults.preview_max_bytes` and
`preview_max_scrollback_lines`. Images preserve their aspect ratio and have no
text copy mode; PNG, JPEG, GIF, BMP, WebP, and TIFF output is decoded with an
8192-pixel dimension limit and a 128 MiB RGBA-pixel limit. Paging/repainting reuse
the current result. Errors appear in the preview.

`files.preview` in `lua/nterm/files.lua` demonstrates host-owned image/video extension routing and configurable
FFmpeg/FFprobe paths.

Every picker type accepts an optional preview. `preview = { type = "Text",
text = "{item}" }` displays literal text; `type = "Ansi"` interprets terminal
escape sequences; `preview = { type = "Command", args = { "bat", "--color=always",
"{item}" } }` runs a process and renders its output. `{item}` in preview text,
arguments, or optional `cwd` is replaced with the selected item's accepted value.
For literal `Text` previews, set `wrap = true` inside the preview object to wrap
at the pane width by character: `preview = { type = "Text", text = "{item}", wrap = true }`.
Omitting `wrap` or setting it to `false` clips long lines. Copying preserves the
original line breaks, including with wide and combining Unicode characters.
This option applies to literal `Text` previews; ANSI, command, dynamic, and
scrollback previews retain their existing layout behavior.
Commands run without a shell and are cancelled when selection changes or the
picker closes. Command preview output is limited to 10 MiB and displayed in 12 terminal
rows. Ghostty's VT parser handles ANSI sequences in an isolated terminal.

The text of a preview and of an `Output` page is drawn as a terminal's is, by
Ghostty's renderer: its fonts, ligatures, box drawing and row height, on the
panel's background. The list and the prompt have rows of their own height, so
`preview_rows` rows of a preview are a little lower than as many of the list.
Pictures take the same room as text.

Instead of fixed `args`, use a `Dynamic` preview with `resolve = function(item, params)`
to return `{ type = "Command", output = "Ansi", args = {...}, cwd = "..." }`.
Return `nil` to leave that item's preview blank. `item.value` is the selected value;
filesystem items also provide `item.path`. The resolver runs on the Lua worker
when the selected item changes. All Lua preview callbacks use `Dynamic.resolve`.

Set `cursor_scroll_padding = 2` in the top-level Lua table to control the rows
kept above and below the cursor in terminal copy/search mode and picker previews.
The default is two rows. Zero disables the margin; short viewports reduce it
automatically. Configuration reload applies the value to existing panes and
picker previews.

Command preview limits can be configured globally:

```lua
picker_defaults = {
  preview_max_bytes = 10 * 1024 * 1024,
  preview_max_scrollback_lines = 8192,
},
```

Override either limit in a picker's preview table:

```lua
preview = {
  type = "Dynamic",
  max_bytes = 20 * 1024 * 1024,
  max_scrollback_lines = 16384,
  resolve = function(item, params)
    return { type = "Command", output = "Ansi",
      args = { "bat", "--color=always", "--paging=never", item.value } }
  end,
},
```

Both values must be positive integers. Omitted values inherit the picker defaults;
the built-in defaults are 10 MiB and 8192 physical scrollback lines. `max_bytes`
caps captured command output, not terminal grid memory. The parser's byte bound
follows it, allowing additional bytes for CRLF normalization. Scrollback pruning
occurs at native page boundaries and can remove early rows when the line limit
is reached; choose enough lines to retain the context used by `center_line`.

The returned command table may also include `center_line`, a zero-based line
number in the command output. The initial preview centers that line, clamping
at the beginning and end of the output. Ctrl+PageUp/PageDown then scrolls from
that position. If `bat` starts its output at file line `start`, use
`center_line = matched_line - start`.

For example:

```lua
preview = {
  type = "Dynamic",
  resolve = function(item, params)
    return { type = "Command", output = "Ansi", cwd = params.cwd,
      args = { "bat", "--color=always", "--paging=never", item.value } }
  end,
}
```

For a scrollback picker, `preview = { type = "Scrollback", rows = 12 }` instead
shows the frozen terminal rows around the selected match, retaining their
colors and text attributes and highlighting the match. The row count can be
1–12. The source loads text and style runs once; selection changes render only the
visible rows from the shared Rust document.
Set `preview_visible = false` on any picker definition to start with its
preview hidden. The default is `true`. While the picker is open, Ctrl+P
toggles the preview, and Ctrl+PageUp or Ctrl+PageDown scrolls it by half a page.

### Line numbers

Set `line_numbers` inside a picker's preview table to show line numbers in a
gutter beside the preview:

```lua
preview = {
  type = "Command",
  args = { "bat", "--color=always", "{item}" },
  line_numbers = "Relative",
},
```

| `line_numbers` | Gutter |
|---|---|
| `"Off"` | none (the default) |
| `"Absolute"` | one-based line numbers |
| `"Relative"` | each line's distance from the copy cursor while the preview is focused; absolute numbers otherwise |
| `"Hybrid"` | relative numbers with the cursor line's own number, like Vim's `number` and `relativenumber` together |

Numbers count logical lines: rows a long line wraps onto are left blank.
Every preview type accepts it. Previews that leave it unset use
`picker_defaults.preview_line_numbers`. Built-in pickers with a preview
(`lines`, `words`, `prompts`) and `line_break` take a flat
`preview_line_numbers` instead, since their preview is not spelled out in the
config:

```lua
picker_defaults = { preview_line_numbers = "Absolute" },
builtin_pickers = {
  lines = { preview_line_numbers = "Hybrid" },
  line_break = { preview_line_numbers = "Off" },
},
```

Ctrl+Shift+L toggles line numbers in an open picker, starting from its
configured style, unless the picker binds that key itself.

## Custom selection callbacks

A picker can define local Lua keybindings in `keys`. They take precedence over
the picker's default shortcuts and receive `(app, item, params)`, just like an
acceptance callback. The selected item is captured before the callback runs.
The command palette, the theme picker and the messages picker run no Lua
`keys`: ones written for them are accepted and do nothing.
Callbacks leave the picker open unless they call `app:close_picker()` or
`app:return_to_shell()`:

```lua
builtin_pickers = {
  lines = {
    keys = {
      { key = "Enter", mods = "CTRL", description = "Paste selected line", action = function(app, item)
        app:return_to_shell()
        app:paste(item.value)
      end },
    },
  },
}
```

Here Enter still navigates to the line, while Ctrl+Enter goes back to the
shell and pastes its text without submitting it. The optional `description` appears in
picker help; it defaults to "Run picker Lua action". Local bindings support the same key and
modifier names as application bindings, with a Lua function as `action`. They also
work in named picker definitions and tables returned by picker factories.
They run only with a current selection; repeated keydown events do not invoke
them again.

Use `key = "DoubleClick"` to override double-click acceptance on a result row:

```lua
{ key = "DoubleClick", description = "Paste clicked line", action = function(app, item)
  app:return_to_shell()
  app:paste(item.value)
end },
```

The callback receives the clicked item and leaves the picker open until explicitly
closed. `DoubleClick` does not accept modifiers. On pickers that normally accept a
single click, installing this override makes a single click select only, allowing
the double-click callback to run. Without an override, mouse acceptance is unchanged.

Enter has a default implementation that closes the picker and runs its existing
`enter_action` or acceptance callback. Double-click has the same default behavior.
Overriding either trigger replaces that behavior with your Lua function, which
must call `app:close_picker()` if it should close. There is no configurable
`Accept` binding action.

A picker may override `enter_action` with a Lua callback:

```lua
files = {
  type = "FileSystem",
  roots = { [[G:\src]] },
  files_only = true,
  action = function(app, item)
    app:paste(item.path)
  end,
},
```

`item.text` contains the candidate text. Filesystem items also have `item.path`.
`item.value` contains the text to insert (the same as `item.text` for scrollback
and filesystem items). An action callback receives `(app, item, params)`, where
`params` contains the string parameters the picker was opened with: those
`app:push_picker` or `app:replace_picker` gave, and `cwd` (see
[Shell working directory](#shell-working-directory)).
Scrollback items have `item.range.start` and `.end`, each with zero-based `x` and
`y` cells, and `item.snapshot_generation`.

`app:paste(text)` pastes without Enter. `app:send_text(text)` sends typed input,
with line breaks translated to Enter keys. They and `app:replace_prompt` send
to the shell and do nothing else: a picker left open stays open, and copy mode
stays on. `app:close_picker()` closes the picker and the pages beneath it, back
to where they were opened from, which is copy mode if they were opened over it.
`app:return_to_shell()` closes them and leaves copy mode too, so an action
that may run over copy mode, a scrollback picker's or a quick select's, calls
it before it sends. `app:navigate(item)` enters copy mode
at a scrollback item's first cell. Paths are not automatically shell-quoted.
`app:replace_picker(name, params)` switches to a named picker from an acceptance
callback or picker-local key. `params` is an optional table of string values
(including `query`, `items`, and `roots`). The destination installs its own source, previews,
callbacks, and local keys; it replaces the current picker without a back stack.
For example, an acceptance callback or local key action can use:

```lua
action = function(app, item)
  app:replace_picker("Details", { selected = item.value, query = item.text })
end
```

`app:push_picker(name, params)` takes the same arguments and shows the named
picker as a page on top of the current one instead. Escape on that page comes
back to the picker beneath, as it was left: its query, results and selection.
Accepting a result, `app:close_picker()`, or anything else that closes the
page on top closes the pickers beneath it too. Pages can be pushed on pages.

```lua
action = function(app, item)
  app:push_picker("Ripgrep", { pattern = item.value })
end
```

No `app:close_picker()` is needed before replacement. Compatible controls retain
their displayed rows while new results load; changes to sorting or click
acceptance create a fresh control. Picker factories resolve normally, with
request parameters available to destination callbacks and preview resolvers.
`app:replace_prompt(text, before, after)` sends `after` Delete and `before`
Backspace key events, then pastes `text`; with a factory's
`context.line_before_cursor` and `context.line` it replaces text on both sides
of the cursor.
For PowerShell completions, the sample Lua callback uses `app:send_text` to send
Backspace bytes and Delete escape sequences, then `app:paste(item.value)` to
insert the completion without submitting the command.

Callbacks run on the UI thread after the picker stops, so keep them short.
They retain Lua closure state between invocations. Actions are queued and applied
in order only after a successful return; errors discard them and are printed to
stderr. App handles expire when the callback returns. Navigation requires an
active snapshot; perform it before any action that returns to the live terminal.

Filesystem pickers use `nfm_file_system` from
[npicker](https://github.com/e82eric/npicker), at the revision pinned in
`Cargo.toml`, on Windows and Linux. Filesystem scans do not capture or read
terminal snapshots, and cancellation leaves existing copy mode intact.


## Codex suggestions

[nterm.lua](../nterm.lua) defines `CodexSuggestions` and binds it to
**Ctrl+Shift+K**. It uses the last `#` in the text before the cursor to identify
editable input, sends that row and recent terminal context to `codex exec`, and
streams ten suggestions into a cursor-positioned picker. Enter replaces the input
before the cursor with the selected suggestion; it does not execute the command.
The model and CLI arguments are configured in the Lua factory.

[nterm.example.lua](../nterm.example.lua) asks Claude instead, with the
`nterm.claude` module (see `lua/nterm/claude.lua`): `Suggest`
(**Ctrl+Shift+U**) asks in a prompt of its own what you want done, with no
`#`, and lists commands from Claude Haiku that do it, and `Ask`
(**Ctrl+Shift+A**) shows Claude's answer to a question as it is written. Both
send the recent terminal rows with what is asked.

Picker factories receive `context.recent_lines`: up to ten nonblank rows, in
order, the last of them the cursor's row when that is not blank. The session
daemon reads them from the cursor's row and the 255 above it; rows below the
cursor are not read.
Pickers of a machine's `nterm-daemon.lua` are given the same (see
[picker-pipe.md](picker-pipe.md)).
Pickers use the original seven-row layout. All picker definitions accept `sort`.
The default, `sort = "Score"`, ranks results by fuzzy match score. Use
`sort = "Source"` to preserve source order while filtering. `"SourceOrder"` is an alias for
`"Source"`. Source order means input order for Items and Command, catalog order
for CommandPalette, newest-first for Scrollback, and scan order for FileSystem.

## Command and preview errors

Search workers start on demand. A worker failure cancels the affected search;
retrying starts a replacement. Command and preview errors include command/cwd,
exit status, and bounded stderr. Command pickers accept exit 0 by default.
A command picker can specify `success_exit_codes = { 0, 1 }` to use another
convention, as `nterm.ripgrep` does, since rg ends with 1 when it finds
nothing. Partial command
results remain visible with an error indicating that they may be incomplete.
Preview errors leave the picker usable; selecting another item retries naturally.

