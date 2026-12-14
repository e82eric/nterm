# Workspaces and layouts

Each native window owns independent indexed workspaces. A workspace has its
ordered terminal panes, focused pane, and layout, which the session daemon
that runs its shells keeps: the window shows them as that daemon says they
are. Switching workspaces or layouts preserves the running terminals and
scrollback. Each workspace also has its floating panes: floating shortcuts,
cycling, and the palette's restore entries only see the current workspace's
floats, and its daemon keeps which of its floats is visible. Switching away
hides the overlay; returning shows that workspace's float again without
restarting the terminal.

A window has ten numbers for its workspaces, 1 to 9 and then 0, as the keys are, and a workspace keeps
the number it has until it is given another. Removing a workspace leaves its
number free and the others as they are: nothing is numbered again. A new
workspace takes the first number that is free (0 is the last), or the one Lua made it for. With all ten taken, a new workspace has no number: it is in the
workspace picker and the command palette like any other, `NextWorkspace`,
`PreviousWorkspace` and `LastWorkspace` go to it, and it takes a number when
it is given one with `SwapWorkspace`. A number can be given to another
workspace, so use stable IDs for automation. New workspaces automatically
start with one terminal pane. Closing the last tiled pane of a workspace
with no floating pane removes the workspace, and the window goes to the one
before it in the list, or else to the one that is first then. The list is
the workspaces with a number, in the order of their numbers, and then those
with none, in the order they were made. With floating
panes, the float that shows, or else its first float, becomes its tiled
panes, and the workspace stays. They keep the float's arrangement and not
the one the tiled panes had: a float starts as Tile, so a workspace that was
in Monocle can be in Tile then. Closing
the final pane in the final workspace leaves its native window open, asking
what to show next, as a new window does. Closing a native window leaves its
shells running in the session daemon.

The workspace picker uses NFM with fuzzy search
by index. It appears at the bottom of the workspace, spanning its panes,
and shows each workspace's layout, pane count, and current-workspace marker.
A row calls a workspace or session by the folders its panes' shells are in,
each folder once, in the order of the panes, and says what runs in them in
its last column. One none of whose shells has said its folder (see OSC 7
below) is called by what runs in it. A name given with `RenameWorkspace` is
not shown here, and typing it finds nothing. The current workspace's folders
have `*` before them, and a workspace or session whose shells are on a
remote has `@` and the remote's name after them, as
`*C:/src/nterm-plexer3, C:/src/swm@vm`. Enter accepts the selected workspace;
Escape dismisses the picker, except in a window with no workspace, where it
does nothing on the first page.

The workspace picker lists, in groups and each under its title: Attached,
this window's workspaces (on any machine); Detached, the sessions waiting in
this machine's daemon and in each remote's; Machines, a row for each of
`remotes`, and one called `local` for this machine while its daemon is not
connected; and Folders, the folders a workspace can be started in:

```lua
workspaces = {
  new_roots = { "C:/src", "D:/work" },  -- these folders and those inside them; { "~" } without it
  new_depth = 1,                        -- to this many levels; 1 without it
  actions = { "GitHub" },               -- a row for each of these pickers; none without it
}
```

`actions` names pickers of `pickers`. Each has a row on the first page, and
choosing it shows that picker as a page on top of this one: Escape there
comes back, and what the page's action does is done as it is over a pane,
`app:push_picker` and `app:create_workspace` included. The page is the
window's own, so it opens in a window with no workspace too. There is no
terminal under it: a picker the session daemon runs, one that reads the
scrollback, and one made from what is at the cursor say so and do not open,
and `app:paste`, `app:send_text` and `app:replace_prompt` go to the active
pane, or are refused when there is none.

`~` is the home folder. A group with nothing that matches what is typed is not
shown.

After the folders `new_roots` finds, the Folders group has each of the
machine's drives and the folders in it, one level of them (`/` and what is in
it where there are no drives). A folder that is under `new_roots` and in a
drive is listed once.

Tab on a folder's row shows a page of that folder alone: the folder first,
then the folders in it. Enter there starts a workspace in the selected one,
as on the first page, and Tab goes into it in turn. Ctrl+U shows the folder
above the one the page lists, and above a drive the page of the drives;
from the first page, or a remote's, it goes to the drives at once. Escape
comes back to the page the folders were opened from. Both are in the row's
actions (Ctrl+Enter) too, as `Show the folders in it` and `Show the folder
above, or the drives`. A remote's folders are its own, found by its daemon;
one whose daemon is older than this lists no drives.

While a folder's row is selected, the picker's preview shows what is in the
folder, where a workspace's row shows the workspace small: the folders in
it, each with `\` or `/` after it, then the files, by name. The daemon that
found the folder says, so a remote's folder shows what is in it there. It is
the picker's own preview, as a picker of files has: Ctrl+Page Up/Down
scrolls it, and Ctrl+W puts the keys in it, to move, search and copy as in
[copy mode](copy-mode.md), and gives them back. A folder with more in it than
the daemon lists ends in `… and more`.

The folders are found by this machine's daemon as the picker opens, and the
best 200 for what is typed are shown, in the order the daemon finds them;
typing more finds the rest. Until the daemon answers what was typed, the
folders it gave last stay as they are. Enter on one makes a workspace on this
machine, called after the folder, whose first shell starts there.

While this machine's daemon is not connected, its sessions and folders are
not listed, and the row `local` says how it is: `connecting…`, `connection
lost`, or `cannot be reached` with the reason in the row's last column. Enter
on it connects, starting the daemon if none runs. The remotes' rows and
sessions are there all the same. A window with no workspace always shows this
picker, except while it waits for a workspace it has asked for. Only the
window's own keys work there (a new window, a configuration reload, what
opens the command palette, the theme picker or the messages); every other key
is the picker's. Those three open over it, and when one closes the picker is
back on its first page.

As the picker opens it connects to every remote it is not connected to, once,
to list the sessions waiting there. It does not wait for them: a remote's
sessions are added when it answers, each called by its folders and `@` and the
remote's, and Enter on one shows it here. A remote that cannot be reached
says so on its row, with the reason in the row's last column, and is tried again when the picker next opens. The
connection stays for as long as the window does, and a remote's daemon runs
while a window is connected to it, with or without shells.

Enter on a remote's row connects to it and shows its page: the window's
workspaces on that machine, the sessions waiting there, and its own folders,
from `remotes.NAME.new_roots` (its home folder without them), found by its
daemon. Enter on one of those makes a workspace on that machine, in that
folder. While it is not connected its page has its row, which says why, and
no folders; Enter on the row tries again. Escape goes back to the first page.
See [Remotes](configuration.md#remotes).

A new pane's shell starts in the folder its sibling's shell is in, on this
machine or a remote, when that shell tells the terminal its folder: a
prompt that writes OSC 7, as the one in
[profile.example.ps1](../profile.example.ps1) does. The daemon running both
looks it up, so it is known for a pane just taken from the daemon too. A
folder that is not there, or a shell that has said none, leaves the new one
in the remote's `directory`, or the home folder. A remote's daemon older than
this one starts it there too.

A folder that is named is another matter: a folder's row in the workspace
picker, a `cwd` given from Lua, or the `cwd` of a floating pane that a
picker's action on the daemon's machine opens. It is a whole path on the
machine the shell runs on, or one that starts with `~`, its home folder
there: `C:\src\nterm`, `/home/me/src`, `~/src`, and not `src` or `..\other`.
If it is not, or it is not there when the shell is to start, nothing is
started, and the window says `The session daemon would not do that`, with
`a folder to start in is a whole path, not "…"` or `there is no folder "…"
here`. For a picker action's floating pane the same words are under `Could
not open floating pane`.

## Default bindings

The workspace modifier is **Ctrl+Alt** by default. Existing shortcuts for windows,
floating panes, copy mode, and pickers remain available.

| Keys | Action |
| --- | --- |
| Ctrl+Alt+1…9,0 | Go to workspace 1…9, 0 |
| Ctrl+Alt+W | Workspace picker; type an index, arrows and Enter to select |
| Ctrl+Alt+C | Create terminal pane (in the visible float while one is visible) |
| Ctrl+Shift+W | Close the focused pane: of the visible float, which goes with its last pane, or else of the tiled panes (`ClosePane`) |
| Ctrl+Alt+H/J/K/L | Focus left/down/up/right |
| Ctrl+Alt+Shift+H/J/K/L | Move pane left/down/up/right |
| Ctrl+Alt+Enter | Promote focused pane to main; in a grid, swap it with the pane beside it, left or right |
| Ctrl+Alt+F | Float the focused pane, or tile the visible floating pane |
| Ctrl+Alt+T/M/Y/U | Tile / monocle / deck / grid |
| Ctrl+Alt+Shift+Y | Horizontal grid (two rows, all panes visible) |


`FloatOrTilePane` (Ctrl+Alt+F) moves a terminal between the tiled layout and the
workspace's floating panes without restarting it. A tiled pane becomes the
visible float; the visible float becomes a tiled pane after the focused pane and
takes focus. A workspace keeps at least one tiled pane.

While a float is visible, the focus keys act in it instead of the tiled
panes: they pick another of its panes. When focus has nowhere to go that way
in it, as in a float of one pane, H/K show the previous float and J/L the
next, in creation order and wrapping around. Hide the float to return to tiled focus.

A workspace's floats act as a layer over its tiled panes. While a float is
visible, the layer has focus: `CreatePane` (Ctrl+Alt+C) adds a pane to the
visible float instead of a tiled pane, and `CreateFloatingPane` makes a new
float. When the visible float goes, the float that was shown last before it is
shown (see [Floating panes](#floating-panes) below), and the layer hides only
when no floats remain. Tiling the visible float hides the layer, because the
new tiled pane takes focus.

A pane stays in the workspace it was made in: it can be floated or tiled
there, but not moved to another workspace or window.

The bar shows a clickable button for each workspace that has a number, by
its number and in the order of the numbers, next to the status text. A
number no workspace has is not shown: `1 4 7` says that 2, 3, 5 and 6 are
free. The active workspace's button is filled with the accent color. The
status text after the buttons shows `layout · focused/total` panes
(in deck layout panes are numbered by creation order), before the pipe
connection indicator. Workspace 0 is after 9, where its key is.
A button after the numbers, `+N`, opens the picker: it is there while
workspaces have no number, filled while one of them is the one shown, and
when the bar has no room for every workspace's button. N is how many
workspaces have no button. A workspace
is started from a folder row of the workspace picker, or from Lua with
`app:create_workspace`.

The command palette also exposes previous/next/
last workspace, tile-reversed, and horizontal-grid. Bind their
action names in Lua: `NextWorkspace`,
`PreviousWorkspace`, `LastWorkspace`,
`SetTileReversed`, and `SetHorizontalGrid`.

### A number no workspace has

`SelectWorkspace:N` (Ctrl+Alt+N) on a number that is free does nothing but
say that no workspace has it, and so does an N above 9. To have a workspace
on a free number, open it from the workspace picker with `Open on a number`
in the row's actions (see below).

### Giving a workspace another number

`SwapWorkspace:N` gives the current workspace the number N, 1 to 9 or 0. A
workspace that had N takes the number the current one had, or is left with
none if the current one had none; a free N is just taken, and the number the
current one had is free. The others keep theirs. The window stays on the
workspace it shows, and `LastWorkspace` still goes to the one shown before
it. It has no default key:

```lua
keys = {
  -- Ctrl+Alt+Shift+1…9 puts the workspace on that number.
  { key = "1", mods = "CTRL|ALT|SHIFT", action = "SwapWorkspace:1" },
  { key = "2", mods = "CTRL|ALT|SHIFT", action = "SwapWorkspace:2" },
},
```

`SwapWorkspace`, with no number, asks for it: `Swap workspace` in the command
palette opens a prompt, and Enter on what is typed there does the same as
`SwapWorkspace:N`. What is not a whole number from 0 to 9 is refused, and
nothing typed does nothing.

In the workspace picker, the actions for the selected row (Ctrl+Enter) ask
what they need in the list itself, over the picker, and Escape there comes
back to the actions, and from them to the picker. `Change its number` and
`Open on a number` each ask for the number, 1 to 9 or 0, and Enter takes
what is typed: Ctrl+Enter, the command, the number, Enter. No number does
nothing, and what is not one of them is refused. `Change its number` gives
the row's workspace the number, the current one or another, and the window
stays where it is. `Rename` asks for the name in the same place.

`Open on a number` opens what the row is on the number typed. A workspace
of the window is given the number and gone to; a session that waits, or a
workspace started in a folder, has it when its daemon answers. A workspace
that has the number changes numbers with it: it takes the one this had, or
would have had, which is the first that is free.

The numbers are this window's. A session detached and shown again takes the
first free number, as a new workspace does.

Panes are not resized. Each layout gives its panes fixed shares of the
workspace: the main pane, or the first half of a grid, has half of it, and the
panes on each side share that side equally. A floating pane has the
size `floating.padding` gives it, in every workspace; it is not moved or
resized.

### Key tables

A key table is a named set of keys that becomes the only active keys until you
leave it, like a mode. The action `EnterKeyTable:<name>` enters one.

nterm has one built-in table, `move`, entered with **Ctrl+Shift+R**:

| Keys | Action |
|---|---|
| `h` `j` `k` `l`, or the arrows | `MoveLeft`, `MoveDown`, `MoveUp`, `MoveRight`: swap the focused pane with its neighbour that way |
| the same with Shift (the table's `far` modifier) | `MoveFarLeft`, `MoveFarDown`, `MoveFarUp`, `MoveFarRight`: move the pane as far as it goes |
| the same with Alt | `FocusLeft`, `FocusDown`, `FocusUp`, `FocusRight`: pick another pane; with a float shown, one of its panes, or with none that way the next or previous float |
| `Enter` or `Escape` | leave the table |

Moving a pane swaps it with the neighbour the layout puts that way, as the
`Move*` shortcuts always have, so it changes the pane's place in the layout.
Moving as far as it goes repeats that until nothing lies further; in Monocle
it moves the pane to the start or end of the stack, and in Deck it is the same
as one move. With a float of several panes shown, the keys move the panes
inside it.

Tables in `key_tables` use the same fields as `keys`, and merge with the
built-in table the same way: a table named `move` adds its keys to the
built-in one, replaces any built-in key it also binds, and removes one with
`action = "None"`. Other names make new tables. `disable_default_keys = true`
leaves out the built-in table and the Ctrl+Shift+R binding too.

```lua
key_tables = {
  -- Add w/a/s/d to the built-in move table and drop Enter.
  move = {
    {key="w", action="MoveUp"},   {key="s", action="MoveDown"},
    {key="a", action="MoveLeft"}, {key="d", action="MoveRight"},
    {key="Enter", action="None"},
  },
},
keys = {
  -- Enter move mode with Alt+R instead of Ctrl+Shift+R.
  {key="r", mods="ALT", action="EnterKeyTable:move"},
  {key="r", mods="CTRL|SHIFT", action="None"},
},
```

A table can also name a `far` modifier. Held with a key the table does not
bind with that modifier, it runs the `Far` version of the key's `Move*`
action. Other actions are left alone. The built-in table uses `far = "SHIFT"`,
which is all its Shift keys are. A configured table of the same name keeps
that unless it sets its own, and `"NONE"` turns it off. A key bound with the
modifier itself is an error when the modifier would change that key's action,
since it could never take effect: unbind the key, or pick another modifier.

```lua
key_tables = {
  -- Shift+Alt moves as far as it goes in the move table.
  move = { far = "SHIFT|ALT" },
},
```

While a table with move keys is active, the focused pane is the only thing in
focus: everything else is darkened, and the pane sits on a slightly larger
backdrop tinted with the theme's warning colour. Its border is drawn in a
dimmed warning colour, in place of the focus highlight, and an arrow sits on
each side the pane can move toward.

While a table is active, the status bar's mode chip shows its name, followed by
hints for its keys: moving, moving as far as it goes, the keys that move
focus, switching to another table, and leaving. The hints use the table's
own keys and modifiers, so they follow any rebinding. The
focused terminal's size in columns×rows is shown on the right. The table's keys run their
actions (held keys repeat for actions that repeat), and every other key is
ignored, so nothing is typed into the terminal. Escape leaves the table unless
the table binds it, as does `ExitKeyTable`, switching away from the window, or
reloading the configuration. The command palette lists each table.

`nterm.workspace_keys("ALT")` generates the SWM-style bindings with a
different modifier. They are added to the default Ctrl+Alt bindings, which stay
active; set `disable_default_keys = true` to use only your `keys`. See
[workspaces.example.lua](../workspaces.example.lua).

## Layout behavior

Tile has one main pane on the left and a vertical stack on the right.
Tile-reversed places the main pane on the right. Monocle shows the focused pane alone.
Deck shows the main pane beside the selected stack pane. Grid uses SimpleWindowManager's
two-column arrangement, with `floor(n/2)` panes in the first column. Horizontal
grid transposes that arrangement into two rows: `floor(n/2)` panes across the
top and the remainder across the bottom. All panes are visible.

Focus and movement follow visible geometry in tile/grid/horizontal grid. In
monocle, directional navigation cycles the pane order. In deck, H/L switch between
the main pane and stack; J/K rotate deck contents forward/backward
while focus remains on the same side, matching SWM. Cycling in the stack wraps
within the stack rather than jumping to the main pane. Cycling from the main pane uses SWM's
main-content rotation. Moving a pane left or right swaps the two visible panes;
moving up or down cycles like J/K. As in SWM, pane order is the deck's state:
focusing a hidden pane (from Lua, or by switching to deck) rotates the stack to show it, and it
stays shown while focus is on the main pane. Click a visible pane to focus it. Hidden terminals continue
running at their last terminal size. The old `horizontal_deck` layout name and
`SetHorizontalDeck` action remain aliases for horizontal grid.

## Lua automation and appearance

Pickers accept `scope = "Pane"` (the default) or `scope = "Workspace"`. Workspace
scope places the overlay over the workspace content, excluding the status bar,
while cwd, scrollback, selection, and callback output still belong to the pane
that opened it. Cursor placement stays anchored to that pane's cursor. Clicking
inside a workspace picker does not focus a terminal underneath it. Switching
workspaces, moving focus away from the originating pane, or closing that pane
cancels the picker. Other terminal processes keep running.

The command palette defaults to workspace scope and centered placement. Override
it explicitly through Lua:

```lua
builtin_pickers = {
  command_palette = { scope="Workspace", position="Center" },
}
```

Custom picker definitions and factory results accept the same `scope` field.
For example, `scope="Workspace", position="FullPane"` fills the workspace;
`scope="Pane"` restores pane-local command-palette placement.

Runtime APIs are available inside named actions and picker callbacks. Reload
updates settings, keybindings, and actions without recreating terminals.
Retained `app` handles expire when the callback returns.

```lua
return {
  workspaces = {
    default_layout="horizontal_grid",
    inner_gap=10, outer_gap=10, padding=4, corner_radius=8, border_width=1.5,
    shadow_size=10, shadow_opacity=0.3, shadow_offset={0,2},
  },
  actions = {
    OpenServers = {
      label = "Open the servers workspace",
      action = function(app)
        -- A workspace that had to be made is not here yet: it appears
        -- once its daemon has made it, and `ws` is nil until then.
        local ws = app:ensure_workspace {index=2, layout="tile"}
        if ws then
          app:create_pane {workspace=ws.id, cwd="C:/src", command="pwsh.exe -NoLogo"}
          app:select_workspace(ws.id)
        end
      end,
    },
  },
}
```

Commands are command-line strings, matching the existing floating-pane API.
Omit `command`/`cwd` to use native terminal defaults. Dimensions are logical pixels
and scale with DPI. Shadows are painted in the gaps; actual terminal textures are
clipped to rounded corners. A workspace containing one pane automatically removes
gaps, borders, rounded corners, and shadows; configured padding remains. The
configured appearance returns when another pane is added. Dimensions must be
0–256; opacity must be 0–1.

`workspaces.default_layout` (default `tile`) is the layout of each window's first
workspace and of workspaces created without an explicit `layout`. It accepts
the same names as `app:set_workspace_layout`.

| Method | Result / behavior |
| --- | --- |
| `app:create_workspace {index=?,layout=?,select=?,panes=?}` | Nothing; the workspace is asked of its daemon and appears when it answers. `panes` is a list of its panes in their order, each `{command=?,cwd=?}` as `app:create_pane` takes them; without it there is one pane, started as the terminal's are. With `select = true` the window goes to it then; without, it stays where it is. `index` is the number it is to have, 1 to 9 or 0 and one no workspace has, with or without free numbers before it; without it, the first that is free, 0 being the last |
| `app:ensure_workspace {...}` | The existing workspace with that index, gone to at once with `select = true`; otherwise as `create_workspace` (nil) |
| `app:get_workspaces()` | Workspace descriptions, those with a number in the order of their numbers and then those with none |
| `app:get_workspace(id?)` | Description, current by default; nil for missing ID |
| `app:select_workspace(id)` | Switch workspace |
| `app:set_workspace_layout(id,layout)` | `tile`, `tile_reversed`, `monocle`, `deck`, `horizontal_grid`, `grid` |
| `app:set_workspace_appearance(options)` | Change window defaults |
| `app:set_workspace_style(id,options)` | Set per-workspace appearance; omitted fields use standard defaults |
| `app:create_pane {workspace=?,command=?,cwd=?}` | Nothing; the pane appears, focused, when its shell runs |
| `app:get_panes()` | Pane IDs, workspace IDs, and remembered focus flags |
| `app:focus_pane(id)` | Switch workspace and focus pane |
| `app:focus_direction(dir)` | Same as `FocusLeft`/`Right`/`Up`/`Down`; `dir` is `"left"`, `"right"`, `"up"`, or `"down"` |
| `app:move_pane_direction(dir)` | Same as `MoveLeft`/`Right`/`Up`/`Down` |
| `app:close_pane(id)` | Ask the pane's session daemon to close it and end its shell; a workspace left with no pane goes with it. The window stays open after its final pane. An error when the workspace's session daemon cannot be asked: the connection to it is lost, and the workspace goes from the window with it |
| `app:float_pane(id)` | Turn a tiled pane into a floating pane in its workspace. Nothing; the float appears when its daemon answers |
| `app:tile_floating_pane(id?)` | Turn a float (default: the current workspace's that shows or showed last) into a tiled pane of its workspace after the focused pane; returns the pane's `{id,workspace}` |

`app:create_workspace` makes a workspace with the panes it is to have:

```lua
app:create_workspace {
  layout = "tile", select = true,
  panes = {
    { cwd = "C:/src/nterm", command = "nvim" },
    { cwd = "C:/src/nterm" },
  },
}
```

The first pane has focus. A pane that names no `cwd` starts where the active
pane's shell is. The daemon makes the workspace whole, each pane's shell
started at the size the pane has among the others, or not at all: with a
pane whose shell does not start, as with a `cwd` that is not there, there is
no workspace, none of its shells is left running, and why is said. A
workspace is made with at most 32 panes; more are added to it after. An empty
`panes` is an error, and so is a `cwd` or `command` beside `panes` rather
than in it.

Workspace descriptions include `id`, `index` (its number, or none, as its
optional `appearance` is none, for a workspace with no number), ordered `panes`, `focused`, `layout`,
optional `appearance`, `floats` in the order they were made, and `visible_float`.
Workspace IDs are window-local and valid for that window's lifetime.

A pane ID is the number the session daemon that keeps the pane knows it by. A
pane keeps it for as long as its shell runs, through a detach and in whichever
window shows its workspace next. Each daemon numbers its own panes, so two
workspaces kept by two daemons (one here and one on a remote, or two remotes)
can each have a pane 1. `app:focus_pane`, `app:close_pane` and `app:float_pane`
mean the pane of that number in the current workspace if it has one, and
otherwise in the first workspace, in the order of the list, that has; `app:get_panes()`
gives each pane's workspace beside its ID. A float's ID is its daemon's number
for it in the same way, and is meant in the same way when it is said alone:
see [Floating panes](#floating-panes). A workspace's index is a number it can be given another in place of; Lua operations
take IDs unless a method explicitly accepts an options table.

In a window with no workspace, `app:get_workspaces()` and `app:get_panes()`
give empty lists and `app:get_workspace()` gives nil. `app:create_pane`
without a `workspace`, `app:create_floating_pane` and
`app:toggle_floating_pane` fail with `the window has no workspace`.

## Windows

Press <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>N</kbd> to open another terminal in
a new window within the same process. Each window has its own panes, terminal
view, floating pane, and UI state. Windows share the native Ghostty app and its
configuration; theme and font changes apply to all windows. Closing a window
leaves its shells running in the session daemon, and the app exits after the
last window closes. A window whose last pane closes, or whose last shell
exits, stays open and asks what to show next, as a new window does.

The session daemon starts every shell, and a shell has the daemon's
environment, not the window's: on this machine as on a remote. The daemon
keeps running while it has shells, so a variable changed since it started
(`PATH`, say) reaches new shells once the daemon has been started again.
It exits a while after its last shell has ended and its last window has
closed, and the next window starts a new one.



## Floating panes

Floating panes open above a workspace's tiled panes. Press
<kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>E</kbd> to show or hide one; the first press
creates it, and hiding it keeps its shell running. While visible, it receives
keyboard, paste, and mouse input. Exiting its shell, or pressing
<kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>W</kbd>, closes the pane of it that has
focus, and nothing else; the float goes with its last pane.

The command palette includes a restore entry for each of the current workspace's
floating panes, including hidden ones. Entries always show its ID,
followed by its current terminal title, and mark the visible pane as active.
Labels are captured when the palette opens; selecting an entry restores that
float of the workspace the palette was opened in. If it has gone while the
palette was open, selection reports that the pane has closed, by the float's
ID.

Each workspace owns its floating panes, with one visible at a time. The actions below act on the current
workspace's floats. Hidden panes, and floats of other workspaces, keep their
shells running. Ending a workspace closes its floats with it; detaching one
leaves them running in its session. When its last tiled pane closes, a
float's panes become the tiled ones, as said above. The default shortcuts are:

| Shortcut | Action |
| --- | --- |
| Ctrl+Shift+E | `ToggleFloatingPane` |
| Ctrl+Shift+W | `ClosePane` (closes the visible float's focused pane) |

These action names can also be assigned in Lua `keys`. Toggle hides the visible
float or shows the one that was shown last, creating one if none exist. `CreatePane`
adds a pane to the float that is shown; `CreateFloatingPane` (command palette,
no default shortcut) adds a float at any time. While a float is
shown, the focus actions and `app:focus_direction` pick another pane of it.
With none that way, they treat the floats like a Monocle layout: down or right
shows the next float in creation order, up or left the previous one, wrapping
around. When the float that is shown goes, closed or its shell ended, the float
that was shown last before it is shown; a hidden float that goes leaves what is shown
unchanged. The daemon that keeps the workspace chooses, so every window that
shows the workspace later sees the same float.

Named actions and picker selection callbacks support:

```lua
-- Show the float last used in this workspace, or make one if there is none.
-- A new float is not here yet when `create_floating_pane` returns.
actions = {
  ToolsPane = {
    label = "Tools pane",
    action = function(app)
      local pane = app:get_floating_pane()
      if pane then
        app:restore_floating_pane(pane.id)
      else
        app:create_floating_pane { command = "pwsh.exe", cwd = "C:/src" }
      end
    end,
  },
},
keys = {
  { key = "t", mods = "CTRL|ALT", action = "ToolsPane" },
},
```

`app:create_floating_pane(options)` returns nothing; the float appears when its
daemon has started its shell. All options are optional; omitted command and working
directory use the normal terminal defaults. `command` is a Ghostty command
string.
A float's ID is the number the session daemon that keeps its workspace knows
the float by. The float keeps it through a detach and in whichever window shows
its workspace next. Each daemon numbers its own, so floats of two workspaces
kept by two daemons can have the same ID. An ID said alone means the float of
that number in the current workspace if it has one, and otherwise in the first
workspace, in the order of the list, that has.

`app:get_floating_pane(id, workspace_id?)` returns a description or
`nil`; with no target it returns the current workspace's float that shows or
showed last. With a workspace ID it looks in that workspace only.
`app:get_floating_panes(workspace_id?)` returns a
workspace's descriptions in creation order. Descriptions are snapshots; `focused`
means the pane is the window's terminal input target, even if the OS window
itself is unfocused.

`app:restore_floating_pane(id)`, `app:toggle_floating_pane()`, and
`app:close_floating_pane(id)` ask the daemon that keeps the workspace, and the
change is here when it answers. Without an ID they act on the current
workspace's floats; a float of another workspace that is restored shows when
the window goes to that workspace. `app:tile_floating_pane` and `app:float_pane`
move terminals between floating and tiled; see
[Lua automation and appearance](#lua-automation-and-appearance).
Close without a target closes the float that shows or showed last, including when hidden.
Restore or explicit close of a missing pane raises a Lua error; lookup returns
`nil`. For creation, option errors and a daemon that cannot be asked are raised
at once (`pcall`); a refusal by the daemon is shown later. `app:close_floating_pane`
raises an error too when the daemon cannot be asked. Showing and toggling
do nothing then.
Pane operations already performed remain in effect if a callback subsequently
fails. Queued paste/send-text commands still apply to the originating pane and
are discarded if that pane was closed by the callback. Retained app handles
expire when their callback returns.

