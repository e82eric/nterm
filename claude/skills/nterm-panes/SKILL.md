---
name: nterm-panes
description: Show an HTML page (a diagram, a design, a report, a preview) in a pane beside this one, or open a pane beside this one that runs a command, when this session runs in an nterm pane (the environment has NTERM_PANE). Use it when the user asks to show, preview, draw or diagram something, or to open, split or float something beside the conversation, and before telling them to open a file in a browser.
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

`PATH` is one HTML file, or a folder with an `index.html` and whatever it
loads beside it. With `-` nothing is saved to disk:

```
"$NTERM_DAEMON_PROGRAM" show - --title "Request flow" <<'PAGE'
<!doctype html>
<title>Request flow</title>
...
PAGE
```

- Without `--float` the page is a split after this pane and does not take
  the keyboard from the conversation. Prefer it. `--float` covers the
  conversation until the user dismisses it.
- To change what a page shows, use `--replace` with its pane number. Do not
  open a second pane for a new version of the same thing.
- The page reaches nothing but its own files: no network, no CDN, no web
  fonts, no other site, no storage. Scripts run. So it must be
  self-contained: inline the CSS and JavaScript, or put them in the folder;
  draw diagrams as inline SVG or with script written into the page, not with
  a library fetched from the web.
- A page is 32 MiB and 4096 files at most.
- The user sees it at the size of the pane, often narrow. Make it reflow,
  and follow a dark terminal: a dark background unless asked otherwise.
- If the pane shows a line such as `remotes.NAME.web_panes is not true`
  in place of the page, the window is set not to show pages from this
  machine. Tell the user that setting, which is in their nterm
  configuration; nothing in this session can change it.

## Drawing a diagram

Start from `diagram.html`, which is beside this file: read it, copy it to
where the page is to be written (or straight into `show -`), keep its
`<style>` and replace its body. It is dark, loads nothing, reflows, and has
one worked example of each figure with the spacing to follow in comments:

- a **flow**, boxes joined by arrows, for what passes between parts;
- a **stack**, layers one over another, for what rests on what. It is HTML,
  not SVG, so it reflows in a narrow pane: use it when order is all there
  is to show;
- a **sequence**, columns and numbered arrows, for who says what to whom
  and when.

Keep the figures the subject needs and delete the others. Then:

- One idea to a figure. More than about seven boxes is two figures, each
  under its own heading, not one larger one.
- A box says what the thing is in two or three words, and under that, in
  the smaller text, the one thing about it that matters here. Use the names
  the code or the user uses.
- Every arrow says what goes along it. Flow runs left to right, then down.
  What comes back is dashed.
- Draw SVG in a `viewBox` no wider than 720 so text is readable in a narrow
  pane, and go down, not across, for more room. Text in SVG does not wrap:
  keep a label shorter than its box.
- A colour means one thing, the same everywhere on the page, and the legend
  says what. Three at most. Do not use colour alone to say something a
  label could.
- Give each `<svg>` an `aria-label` that says in a sentence what it shows.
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
