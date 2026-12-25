---
name: nterm-panes
description: Open a pane beside this one that runs a command, when this session runs in an nterm pane (the environment has NTERM_PANE). Use it when the user asks to open, split or float something beside the conversation, or for something they should watch or type into there.
---

# Panes beside this one, in nterm

This session's shell runs in a pane of the nterm terminal when `NTERM_PANE`
is set. The daemon that runs the shell takes requests from programs in it,
through its own program, whose path is in `NTERM_DAEMON_PROGRAM`. Without
`NTERM_PANE` none of this applies: say so.

## What there is: `list`

```
"$NTERM_DAEMON_PROGRAM" list [--json]
```

The workspaces of this daemon and the panes of each: number, what it runs,
its folder and title. This pane is `NTERM_PANE`.

## A command: `split`

```
"$NTERM_DAEMON_PROGRAM" split [--float] [--focus] [--cwd DIR] [-- COMMAND ARG...]
```

It prints the number of the pane it made. The pane runs the command with its
arguments as given, as a program and not through a shell, or the user's usual
shell with no command. `--cwd` is a whole path. Without `--focus` the keyboard
stays with the conversation. `--float` covers the conversation until the user
dismisses it.

Use it for something the user should watch or type into beside the
conversation: a log being followed, a test watcher, a REPL, an editor on a
file. Do not use it to run a command whose output you need: its output goes
to the pane, not back here. The pane stays until the user closes it or its
program ends.
