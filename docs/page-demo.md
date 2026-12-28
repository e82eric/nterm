# How a picker finds its rows

A picker shows what a *source* lists: files, processes, or the lines that a command prints. The list can be **long**, so nothing waits for the whole of it. See [the configuration](https://example.com/docs) for how one is written.

## The parts

```svg
<svg viewBox="0 0 560 130">
  <rect class="box a" x="10" y="30" width="140" height="60" rx="8"/>
  <text class="name" x="80" y="56">Source</text>
  <text class="note" x="80" y="76">lists the rows</text>
  <rect class="box b" x="210" y="30" width="140" height="60" rx="8"/>
  <text class="name" x="280" y="56">Search</text>
  <text class="note" x="280" y="76">ranks what matches</text>
  <rect class="box c" x="410" y="30" width="140" height="60" rx="8"/>
  <text class="name" x="480" y="56">Window</text>
  <text class="note" x="480" y="76">draws 50 of them</text>
  <path class="edge" d="M150 60H208" marker-end="url(#arrow)"/>
  <path class="edge" d="M350 60H408" marker-end="url(#arrow)"/>
  <path class="edge back" d="M480 92V115H280V92" marker-end="url(#arrow)"/>
</svg>
```

- The **source** runs on a thread of its own and hands over rows in batches.
- The **search** keeps every row as one long run of UTF-8, and `query` is matched against all of it in parallel.
  - A nested point, which wraps under its own text when the pane is too narrow to have it on one line.
- The **window** only asks for what is in view.

| Part   | Thread      | Waits for       |
|:-------|:-----------:|----------------:|
| Source | its own     | the disk        |
| Search | a pool of 8 | nothing         |
| Window | the window's| the last answer |

## What is asked and answered

The window sends what was typed, and takes the newest answer:

```svg
<svg viewBox="0 0 460 190">
  <text class="name" x="80" y="20">Window</text>
  <text class="name" x="380" y="20">Search</text>
  <path class="life" d="M80 30V180"/>
  <path class="life" d="M380 30V180"/>
  <path class="edge a" d="M80 60H378" marker-end="url(#arrow)"/>
  <text class="on-edge" x="230" y="52">query "ma"</text>
  <path class="edge a" d="M80 100H378" marker-end="url(#arrow)"/>
  <text class="on-edge" x="230" y="92">query "main"</text>
  <path class="edge b" d="M380 145H82" marker-end="url(#arrow)"/>
  <text class="on-edge" x="230" y="137">rows for "main" only</text>
</svg>
```

### In code

```rust
/// The newest answer, if it is still wanted.
fn answer(&self, revision: u64) -> Option<Rows> {
    let rows = self.answers.lock().unwrap().take()?;
    (rows.revision == revision).then_some(rows)
}
```

> [!NOTE]
> An answer to an older query is dropped, and never drawn.

> A plain quote, with `code` in it and enough words to wrap in a pane that is no more than half of the window.

1. Type in the picker.
2. Look at the rows.
   1. The first one is selected.
3. Press **Enter**.

- [x] Rows are sent once
- [ ] Rows are sent twice

---

#### A fourth level

##### A fifth level

~~Struck out~~, and a line that ends here.
