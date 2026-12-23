---
name: nterm-panes
description: Show an explanation with diagrams (markdown with SVG) or an HTML page (a design, a preview, something interactive) in a pane beside this one, or open a pane beside this one that runs a command, when this session runs in an nterm pane (the environment has NTERM_PANE). Use it when the user asks to show, preview, draw or diagram something, or to open, split or float something beside the conversation, and before telling them to open a file in a browser.
---

# Panes beside this one, in nterm

This session's shell runs in a pane of the nterm terminal when `NTERM_PANE`
is set. The daemon that runs the shell takes requests from programs in it,
through its own program, whose path is in `NTERM_DAEMON_PROGRAM`. Without
`NTERM_PANE` none of this applies: say so, and write a file instead.

Both commands print the number of the pane they made. Keep it: it is how the
pane is changed or closed later.

## What there is: `list`

```
"$NTERM_DAEMON_PROGRAM" list [--json]
```

The workspaces of this daemon and the panes of each: number, what it runs,
its folder and title, and for a web pane its title and version. Use it to
find a pane's number that this conversation no longer has, such as a web
pane to `--replace`, before opening another. This pane is `NTERM_PANE`.

## A page: `show`

```
"$NTERM_DAEMON_PROGRAM" show PATH [--float] [--title TEXT]
"$NTERM_DAEMON_PROGRAM" show - [--float] [--title TEXT]      the page is read from standard input
"$NTERM_DAEMON_PROGRAM" show PATH|- --replace PANE           other content in a web pane there is
"$NTERM_DAEMON_PROGRAM" show --close PANE
```

There are two kinds of page. Choose by what it is for:

- **Markdown**, for an explanation, with or without diagrams: how something
  works, a plan, a review, notes. Prefer it. nterm draws it in the
  terminal's own font and colours, the user reads, searches and copies it
  with the keys of copy mode, and it needs no setting on the window's side,
  whichever machine this is. `PATH` is a `.md` file, or `-` with
  `--markdown`. See *A markdown page* below.
- **HTML**, for what markdown cannot do: something the user clicks or moves,
  a design or a preview of a real page, a layout of its own. `PATH` is one
  HTML file, or a folder with an `index.html` and whatever it loads beside
  it, or `-`. See *An HTML page* below.

With `-` nothing is saved to disk:

```
"$NTERM_DAEMON_PROGRAM" show - --markdown <<'PAGE'
# Request flow
...
PAGE
```

For both:

- Without `--float` the page is a split after this pane and does not take
  the keyboard from the conversation. Prefer it. `--float` covers the
  conversation until the user dismisses it.
- To change what a page shows, use `--replace` with its pane number. Do not
  open a second pane for a new version of the same thing. A pane keeps its
  kind: markdown does not replace HTML, nor HTML markdown.
- The user sees it at the size of the pane, often narrow.
- A page is 32 MiB and 4096 files at most.

## A markdown page

`diagram.md`, beside this file, is a page to start from: read it before
writing one with a diagram. The title is the first heading, unless `--title`
says another.

- Headings, lists, tables, quotes, alerts (`> [!NOTE]`), links and
  highlighted code are drawn. HTML in it is not, nor Mermaid.
- A diagram is a fence of `svg` with the `<svg>` in it, written out by hand.
  It is on as many lines as it is tall, never wider than the pane, and is
  copied as its source.
- A picture is `![what it shows](path)` on a line of its own: a local
  `.svg`, `.png`, `.jpg`, `.gif` or `.webp`, by its path from the file's
  folder, or with `-` from this one. Nothing is fetched from the web. One
  that is not found is said on standard error.
- Lines are cells of the terminal's font. Keep a table to three or four
  narrow columns.

An `<svg>` there needs its `viewBox`, or a `width` and `height`, and has the
page's colours by these, so that it follows the user's theme. Do not write
colours of your own beside them, and no `<style>` is needed:

- Classes: `box` and `group` (a filled part, and a border around several),
  `name` and `note` (a part's name, and the small line under it), `edge` and
  `on-edge` (an arrow's line, and what it says), `life` (a dashed upright of
  a sequence). `box`, `group` and `edge` take `a`, `b` or `c` for a colour,
  and `edge` takes `back` for dashed.
- An arrowhead: `marker-end="url(#arrow)"`, which is there already.
- For anything else, `var(--a)`, `var(--b)`, `var(--c)`, `var(--warn)`,
  `var(--text)`, `var(--muted)`, `var(--panel)`, `var(--line)` and
  `var(--bg)`, as in `fill="var(--panel)"`.
- Scripts, links, animation, `<foreignObject>` and files it names are not
  there.

## An HTML page

- The page reaches nothing but its own files: no network, no CDN, no web
  fonts, no other site, no storage. Scripts run. So it must be
  self-contained: inline the CSS and JavaScript, or put them in the folder;
  draw diagrams as inline SVG or with script written into the page, not with
  a library fetched from the web.
- Make it reflow, and follow a dark terminal: a dark background unless
  asked otherwise.
- If the pane shows a line such as `remotes.NAME.web_panes is not true`
  in place of the page, the window is set not to show pages from this
  machine. Tell the user that setting, which is in their nterm
  configuration; nothing in this session can change it.

## Drawing a diagram

`diagram.md` for markdown, or `diagram.html` for HTML, beside this file, is
a page to start from: read it before writing one. It is there for its look,
not its layout. Take its classes, and for HTML its `<style>`, so that pages
are of a piece, and design the figure the subject needs.

### What a page must do

These hold whatever is drawn, because of where it is shown:

- Load nothing: see above. No diagram library from the web.
- Be readable in a narrow pane. Draw SVG in a `viewBox` no wider than about
  720 and go down, not across, for more room; text in SVG does not wrap, so
  keep a label shorter than what it sits in. What is only a list or a stack
  is better as a list or a table, or HTML, which reflow.
- Be dark in HTML, unless asked otherwise.
- Say in words what each figure shows: an `aria-label` on the `<svg>`, and
  a sentence above it.

### What is yours to decide

The shape of the figure. The template works three through, a flow, a stack
and a sequence, as examples of the style and not as the kinds there are. A
state machine, a tree, a dependency graph, a timeline, a grid of regions as
they are on screen, a data structure, a before and after: draw the one that
is the subject's own shape, and do not press a subject into one of the
three because they are there. The spacing in the template's comments is for
its own rows of boxes; a graph that branches or comes back on itself wants
its own geometry.

Whether it moves. Scripts run in an HTML page, so a figure can answer the
mouse: a part that lights up what it is joined to, a section that opens, a
sequence stepped through one message at a time. Use it where it shows
something a still picture cannot, such as which of many edges belong to one
node, and not for ornament. The page must still read without it.

How much goes in one figure, which way it runs, and how many colours. What
usually reads best, to depart from when the subject says so:

- One idea to a figure. Past about seven parts, ask whether it is two
  figures; a graph that is one idea stays one.
- A part says what it is in two or three words, in the names the code or
  the user uses, and under that the one thing about it that matters here.
- An arrow says what goes along it. Flow runs the way the subject does:
  across for a pipeline, down for a tree or a call stack. What comes back
  is dashed.
- A colour means one thing, the same everywhere on the page, and a legend
  says what. Few of them, and never colour alone for what a label could say.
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

Use it for something the user should watch or type into beside the
conversation: a log being followed, a test watcher, a REPL, an editor on a
file. Do not use it to run a command whose output you need: its output goes
to the pane, not back here. The pane stays until the user closes it or its
program ends.
