# Swift field sessions

The first integration test should let us press Escape, then `f i`,
and watch the caret move in an ordinary AppKit text view. The same
Swift code should drive that motion in another app. Only the way we
read and change the field needs to vary.

## Who owns a focused field?

```mermaid
flowchart LR
    Tap[Event tap] -->|key and modifiers| Controller[FieldSessionController]
    Focus[AX focus observer] -->|focused field| Controller
    Controller <-->|keys, requests, replies| Session[FieldSession / Rust]
    Controller -->|read or move caret| Field[FieldAdapter]
    Controller -->|UI state and field bounds| Panel[Statusline]
```

Keep the event tap and focus observer in `AppDelegate` for now. Extract
one `FieldSessionController` so both callbacks and tests can drive it.
It holds the current field adapter, its cached input facts, and one
existing `FieldSession`. The session owns the Rust handle.

- **On focus change**, re-read the focused element. The spike sometimes
  received a window notification and a field notification for one click.
  Use `CFEqual` to recognize the same AX element and keep its session.
  On a new field, retire the previous session and hide its statusline.
  If we cannot confirm the target, let typing through.
- **On `handleKey(_:modifiers:)`**, send the key and cached facts to
  `FieldSession.submitKey`. Return Rust’s pass/consume decision to the
  tap immediately. Schedule any field work outside the callback.
- **On a platform request**, use the field and session captured for
  that key. Check the target again before a write. Send the outcome
  to the originating session with the request’s session and operation
  IDs. Process any requests in the reply the same way. An old reply
  must never move the new field’s caret or redraw its panel.

## What does a field adapter do?

For the find motion, these three methods cover the field work:

```swift
protocol FieldAdapter {
    func readInputFacts() -> FieldInputFacts?
    func readSnapshot() -> FieldSnapshotOutcome
    func setCaret(atUTF16Offset offset: UInt64) -> CaretChangeOutcome
}
```

The AX implementation wraps one element. Check the secure subrole
before reading text. A snapshot returns text and selection in UTF-16
units. After setting the caret, read the selection back so Rust can
check where it landed. The test implementation wraps one `NSTextView`.

Here is what happens with the caret on `a` in Normal mode:

```mermaid
sequenceDiagram
    participant C as Controller
    participant R as FieldSession / Rust
    participant F as Field adapter
    C->>R: Submit f
    R-->>C: Consume, pending f, no requests
    C->>R: Submit i
    R-->>C: Consume, read snapshot
    C->>F: Read text and selection
    F-->>C: a😀i, range (0, 0)
    C->>R: Reply with snapshot
    R-->>C: Set caret to UTF-16 offset 3
    C->>F: Set caret and read it back
    C->>R: Reply with observed range (3, 0)
```

## Which hosts can use this?

The native spike used AX to read text and move the selection. For
delete and undo it sent native input so the host owned the edit and
its undo history. Add those operations when Rust requests them.
[Native spike](https://github.com/dbalatero/vim-experiments/blob/2e821e3956e98be0e26ccf2d9b42f874bd8ee03e/research/PROTOTYPE_SLICE.md)

Google Docs exposed a proxy field by default. With braille support
enabled, AX exposed paragraph breaks in the text that occupied no
positions in the selection range. Five plain-text flows worked once
the spike accounted for that difference. Each adapter must establish
how its host maps text to positions before moving a caret.
[Google Docs findings](https://github.com/dbalatero/vim-experiments/blob/2e821e3956e98be0e26ccf2d9b42f874bd8ee03e/research/GOOGLE_DOCS_BRAILLE.md)

Start with verified AX fields. Use a browser extension when a host
requires document identity, structured selections, or composition
events that AX cannot supply reliably. Rust still interprets the keys.
[Research summary](https://github.com/dbalatero/vim-experiments/blob/2e821e3956e98be0e26ccf2d9b42f874bd8ee03e/research/WORLD_SUMMARY.md)

## Where does the statusline fit?

Use one click-through panel that leaves keyboard focus in the host.
Give it Rust’s latest UI state and the current field’s visible screen
bounds. Place it below the field, or above if there is no room. After
`f` it shows **NORMAL f**, even though there was no field request.
After the find it shows **NORMAL**. Visual mode can use the same path
when Rust exposes it. Hide the panel on Insert, focus loss, or missing
geometry. Losing geometry alone should leave editing available.
[Statusline spike](https://github.com/dbalatero/vim-experiments/blob/2e821e3956e98be0e26ccf2d9b42f874bd8ee03e/research/FIELD_STATUSLINE.md)

## What should we test first?

1. Construct an `NSTextView` on the main actor with text `a😀i` and a
   collapsed selection at UTF-16 offset 1. Focus it through the
   controller. Use the real Swift bridge and Rust session throughout.
2. Send Escape, then `f`, then `i`. Assert the view’s caret goes to 0
   on Normal entry, the prefix publishes pending `f` without a snapshot,
   and the completed find lands at 3.
3. Send another `i` to enter Insert. Send `x`, check that it passes
   through, and deliver it to the view’s native editing API. Assert
   that the view contains `a😀xi`.

Keep the harness in the test target. Next, repeat a focus notification
mid-prefix and switch fields before a queued caret write. Those cases
exercise session ownership with two in-memory views. Keep the separate
fixture app for what only the live boundary can show us: AX focus and
readback, physical key suppression, and panel placement without stealing
focus.
