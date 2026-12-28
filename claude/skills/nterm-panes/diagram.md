# TITLE: what the page shows

One or two sentences: what this is a picture of, and the one thing to take
from it.

## A flow

A sentence that says the flow: the **first thing** asks, and the answer comes
back dashed.

```svg
<svg viewBox="0 0 720 160" aria-label="SAY THE FLOW IN WORDS: A sends X to B, which sends Y to C, and C answers A">
  <rect class="box a" x="10" y="20" width="160" height="64" rx="7"/>
  <text class="name" x="90" y="48">First thing</text>
  <text class="note" x="90" y="67">what it is, briefly</text>

  <rect class="box" x="270" y="20" width="160" height="64" rx="7"/>
  <text class="name" x="350" y="48">Second thing</text>
  <text class="note" x="350" y="67">what it does</text>

  <rect class="box b" x="530" y="20" width="160" height="64" rx="7"/>
  <text class="name" x="610" y="48">Third thing</text>
  <text class="note" x="610" y="67">what it keeps</text>

  <path class="edge a" d="M170 52H268" marker-end="url(#arrow)"/>
  <text class="on-edge" x="219" y="44">what goes</text>
  <path class="edge" d="M430 52H528" marker-end="url(#arrow)"/>
  <text class="on-edge" x="479" y="44">what goes</text>
  <path class="edge back" d="M610 84V130H90V86" marker-end="url(#arrow)"/>
  <text class="on-edge" x="350" y="148">what comes back</text>
</svg>
```

## A sequence

```svg
<svg viewBox="0 0 720 230" aria-label="SAY THE SEQUENCE IN WORDS">
  <text class="name" x="110" y="20">One</text>
  <text class="name" x="340" y="20">Two</text>
  <text class="name" x="570" y="20">Three</text>
  <path class="life" d="M110 30V220M340 30V220M570 30V220"/>

  <path class="edge" d="M110 66H338" marker-end="url(#arrow)"/>
  <text class="on-edge" x="225" y="58">1 · asks for something</text>
  <path class="edge" d="M340 110H568" marker-end="url(#arrow)"/>
  <text class="on-edge" x="455" y="102">2 · passes it on</text>
  <path class="edge back" d="M570 154H342" marker-end="url(#arrow)"/>
  <text class="on-edge" x="455" y="146">3 · answers</text>
  <path class="edge back" d="M340 198H112" marker-end="url(#arrow)"/>
  <text class="on-edge" x="225" y="190">4 · answers</text>
</svg>
```

## What is where

| Part | What it does | Where |
|---|---|---|
| First thing | asks | `src/first.rs` |
| Second thing | passes it on | `src/second.rs` |

## What this leaves out

- What the pictures leave out, or where they simplify.
