---
name: nterm-panes
description: Show an explanation with diagrams (markdown with SVG) in a pane beside this one, or open a pane beside this one that runs a command, when this session runs in an nterm pane (the environment has NTERM_PANE). Use it when the user asks to show, explain with a picture, draw or diagram something, to open, split or float something beside the conversation, or for something they should watch or type into there.
---

# Panes beside this one, in nterm

This session's shell runs in a pane of the nterm terminal when `NTERM_PANE`
is set. The daemon that runs the shell takes requests from programs in it,
through its own program, whose path is in `NTERM_DAEMON_PROGRAM`. Without
`NTERM_PANE` none of this applies: say so, and write a file instead.

Both commands that make a pane print its number. Keep it: it is how the pane
is changed or closed later.

## What there is: `list`

```
"$NTERM_DAEMON_PROGRAM" list [--json]
```

The workspaces of this daemon and the panes of each: number, what it runs,
its folder and title. A pane that shows markdown says `page`. Use it to find
the number of a page that this conversation no longer has, before opening
another. This pane is `NTERM_PANE`.

## A page: `show`

```
"$NTERM_DAEMON_PROGRAM" show FILE.md [--float] [--title TEXT]
"$NTERM_DAEMON_PROGRAM" show - [--float] [--title TEXT]      the markdown is read from standard input
"$NTERM_DAEMON_PROGRAM" show FILE.md|- --replace PANE        another page in a pane that shows one
"$NTERM_DAEMON_PROGRAM" show --close PANE
```

For an explanation, with or without diagrams: how something works, a plan, a
review, notes. nterm draws the markdown in the terminal's own font and
colours, and the user reads, searches and copies it with the keys of copy
mode. With `-` nothing is saved to disk:

```
"$NTERM_DAEMON_PROGRAM" show - <<'PAGE'
# Request flow
...
PAGE
```

- Without `--float` the page is a split after this pane and does not take
  the keyboard from the conversation. Prefer it. `--float` covers the
  conversation until the user dismisses it.
- To change what a page shows, use `--replace` with its pane number. The
  user stays where they were in it. Do not open a second pane for a new
  version of the same thing.
- The title is the first heading, unless `--title` says another.
- Headings, lists, tables, quotes, alerts (`> [!NOTE]`), links and
  highlighted code are drawn. HTML in it is not, nor Mermaid, and nothing in
  it runs.
- A diagram is a fence of `svg` with the `<svg>` in it, written out by hand.
- A picture is `![what it shows](path)` on a line of its own: a local
  `.svg`, `.png`, `.jpg`, `.gif` or `.webp`, by its path from the file's
  folder, or with `-` from this one. Nothing is fetched from the web. One
  that is not found is said on standard error.
- The user sees it at the size of the pane, often narrow. Lines are cells of
  the terminal's font: keep a table to three or four narrow columns.
- A page is 32 MiB with its pictures at most, and its text 4 MiB.
- An SVG with an `<image>` or a `<pattern>` in it is not drawn, and a `filter`
  is left out.

## Drawing a diagram

`diagram.md`, beside this file, is a page to start from: read it before
writing one with a diagram. It is there for its look, not its layout. Take
its classes, so that pages are of a piece, and design the figure the subject
needs.

### What an `<svg>` must do

- Have a `viewBox`, or a `width` and `height`. It is drawn at that size, or
  as wide as the pane if that is less. Make it no wider than about 720, and
  go down, not across, for more room. Text in it does not wrap: keep a label
  shorter than what it sits in. What is only a list or a stack is better as
  a list or a table.
- Take its colours from the page, so that it follows the user's theme. Write
  no colours of your own beside these, and no `<style>`:
  - Classes: `box` and `group` (a filled part, and a border around several),
    `name` and `note` (a part's name, and the small line under it), `edge`
    and `on-edge` (an arrow's line, and what it says), `life` (a dashed
    upright of a sequence). `box`, `group` and `edge` take `a`, `b` or `c`
    for a colour, and `edge` takes `back` for dashed.
  - An arrowhead: `marker-end="url(#arrow)"`, which is there already.
  - For anything else, `var(--a)`, `var(--b)`, `var(--c)`, `var(--warn)`,
    `var(--text)`, `var(--muted)`, `var(--panel)`, `var(--line)` and
    `var(--bg)`, as in `fill="var(--panel)"`.
- Need nothing else: scripts, links, animation, `<foreignObject>` and files
  it names are not there.
- Be said in words too, in a sentence above it: a diagram is copied and
  searched as an empty line.

### What is yours to decide

The shape of the figure. The template works two through, a flow and a
sequence, as examples of the style and not as the kinds there are. A state
machine, a tree, a dependency graph, a timeline, a grid of regions as they
are on screen, a data structure, a before and after: draw the one that is the
subject's own shape. A graph that branches or comes back on itself wants its
own geometry.

How much goes in one figure, which way it runs, and how many colours. What
usually reads best, to depart from when the subject says so:

- One idea to a figure. Past about seven parts, ask whether it is two
  figures; a graph that is one idea stays one.
- A part says what it is in two or three words, in the names the code or
  the user uses, and under that the one thing about it that matters here.
- An arrow says what goes along it. Flow runs the way the subject does:
  across for a pipeline, down for a tree or a call stack. What comes back
  is dashed.
- A colour means one thing, the same everywhere on the page. Few of them,
  and never colour alone for what a label could say.
- Under the figures, a short list of what the picture leaves out.

A diagram is for structure and flow. For values to compare use a table, and
for one fact a sentence in the conversation: do not open a pane for it.

## A command: `split`

```
"$NTERM_DAEMON_PROGRAM" split [--float] [--focus] [--cwd DIR] [-- COMMAND ARG...]
```

The pane runs the command with its arguments as given, as a program and not
through a shell, or the user's usual shell with no command. `--cwd` is a
whole path. Without `--focus` the keyboard stays with the conversation.
`--float` covers the conversation until the user dismisses it.

Use it for something the user should watch or type into beside the
conversation: a log being followed, a test watcher, a REPL, an editor on a
file. Do not use it to run a command whose output you need: its output goes
to the pane, not back here. The pane stays until the user closes it or its
program ends.
