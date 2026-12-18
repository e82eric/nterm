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
