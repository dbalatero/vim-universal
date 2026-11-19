# Swift field sessions

How should one physical key reach a Rust session, change a field in another app, and update a statusline without stealing focus? The example throughout this proposal is a field containing `a😀i`. With the caret just before the emoji, type **Esc f i i x**. The first `i` completes the find. The second enters Insert mode. The host inserts `x`, leaving `a😀xi`.

## What the spikes tell us

**Native fields.** In the research spike, a Core Graphics event tap captured `f` and its target character. Swift read the field’s text and selection through Accessibility (AX), Rust found the destination, and Swift set the selection through AX. For delete and undo, Swift sent native input so the host performed the edit and owned its undo history. In the current app we have exercised the find path on a live fixture with physical keys and verified caret readback. Delete and undo are research evidence for later operations. [Native spike](https://github.com/dbalatero/vim-experiments/blob/2e821e3956e98be0e26ccf2d9b42f874bd8ee03e/research/PROTOTYPE_SLICE.md)

**Google Docs.** The default input exposed a proxy even while typing changed the document. Enabling braille support exposed document text through AX. Paragraph separators appeared in that text but consumed no positions in the numeric selection range. Beyond a paragraph break, using a text offset directly could place the caret at the wrong character. Five sampled plain-text flows succeeded with independent export checks after accounting for the representation. A readable string and a writable range are therefore insufficient evidence that a field supports our motions. [Google Docs findings](https://github.com/dbalatero/vim-experiments/blob/2e821e3956e98be0e26ccf2d9b42f874bd8ee03e/research/GOOGLE_DOCS_BRAILLE.md)

**Design consequence.** Start with AX plus native input for qualified macOS fields. Where the interaction requires reliable document identity, structured selections, or composition events, a browser extension can supply those facts and execute operations against its document. Both use the same Rust command semantics. If we cannot establish a safe target and route before taking over, ordinary typing passes through. Once a mutation is dispatched, uncertain completion needs recovery before a retry. [Research summary](https://github.com/dbalatero/vim-experiments/blob/2e821e3956e98be0e26ccf2d9b42f874bd8ee03e/research/WORLD_SUMMARY.md)

## Objects and ownership

```mermaid
flowchart LR
    Keys[KeyEventListener] -->|key and modifiers| Controller[FieldSessionController]
    Focus[FocusObserver] -->|target changed| Controller
    Controller -->|owns one| Active[ActiveField]
    Active --> Session[FieldSession]
    Active --> Adapter[FieldAdapter]
    Session <-->|C ABI| Rust[Rust session]
    Adapter --> AX[AXFieldAdapter]
    Adapter --> Test[TextViewFieldAdapter in tests]
    Controller -->|session identity and UI state| Status[FieldStatusline]
    Active -. visible field bounds .-> Status
```

`FieldSession` and the request and response types already exist. The other names describe proposed responsibilities. They can live in the existing Swift targets.

### KeyEventListener and FocusObserver

`KeyEventListener` owns the event tap. Its callback translates a macOS event into a `FieldKey` and modifiers, calls `controller.handleKey(_:modifiers:)`, and immediately applies Rust’s pass or consume decision. Unsupported input passes through. Snapshot reads, caret writes, and geometry queries happen outside the callback.

`FocusObserver` owns the AX observer and re-reads the focused element when notified. The spike saw both window and field notifications for one focus change. Its output is `controller.focusChanged(to:)` with an identified field candidate, or a confirmed loss of focus. A failed AX query is a separate outcome. Reading a notification’s label alone cannot establish which field is active.

### FieldSessionController and ActiveField

`FieldSessionController` owns at most one `ActiveField`. That binding groups target identity, adapter, last observed input facts, and the Swift `FieldSession` that owns the Rust handle. Keeping them together prevents a new field from inheriting the old field’s mode, pending command, or facts.

| Proposed method | Responsibility |
|---|---|
| `focusChanged(to:)` | Preserve the binding for duplicate focus observations. On replacement or confirmed blur, retire the old binding and hide its statusline. For AX, compare element identity with `CFEqual`. |
| `handleKey(_:modifiers:)` | Submit the neutral key and cached facts. Publish the immediate UI update and return the key decision. Schedule any requests against the binding captured at keypress time. |
| `fulfill(_:for:)` | Read or write the captured field, reply to the originating Rust session with the original session and operation IDs, and process the resulting update. Publish UI only while that binding is current. |

Before dispatching a deferred write, check that the binding still owns the target. If focus has moved, report the appropriate unavailable or refused outcome. If a write was already dispatched, its readback still belongs to the original operation. A late reply must never move the new field’s caret or redraw its statusline. Rust owns command sequencing and recovery policy.

### FieldAdapter

An adapter instance represents one concrete field. This is the interface I’d try for the current snapshot and find operations:

```swift
protocol FieldAdapter {
    func readInputFacts() -> FieldInputFacts?
    func readSnapshot() -> FieldSnapshotOutcome
    func setCaret(atUTF16Offset offset: UInt64) -> CaretChangeOutcome
}
```

`AXFieldAdapter` retains the AX element. It checks the secure subrole before reading contents, observes available text and selection attributes, and checks whether the selection is writable. Composition may be unknown. A snapshot carries text and selection in the session’s UTF-16 coordinate domain. Setting a caret includes reading back the actual selection so Rust can verify it.

A technique can change inside an adapter. An AX adapter might use numeric ranges for a verified control or text markers where a mapping has been established. A future delete request might select a range and send native input to preserve host undo. A browser adapter would bind requests to a specific document and field and translate document positions at its boundary. Add each operation when we can specify both its target and how to tell whether it completed. [Editing interface research](https://github.com/dbalatero/vim-experiments/blob/2e821e3956e98be0e26ccf2d9b42f874bd8ee03e/research/EDITING_PORT.md)

### FieldStatusline

One click-through, nonactivating panel has two inputs: Rust’s `SessionUiState` and the active field’s visible bounds in screen points. Proposed calls are `show(state:anchoredTo:)`, `reposition(to:)`, and `hide()`. Show the strip below the field, move it above when needed, and hide it on Insert, blur, or unavailable geometry. Editing can continue without a usable frame. A geometry result is accepted only for the session that requested it. [Statusline prototype and placement evidence](https://github.com/dbalatero/vim-experiments/blob/2e821e3956e98be0e26ccf2d9b42f874bd8ee03e/research/FIELD_STATUSLINE.md)

Confirmed Normal entry shows `NORMAL`. The immediate response to `f` shows `NORMAL f` even though Rust requests no platform work. Completing the find clears the pending text. The next standalone `i` hides the strip. Visual can use the same presentation path once the engine exposes that mode.

## One find across the objects

In this diagram Rust has already confirmed Normal mode. Each key decision returns to the listener before the controller performs the requested AX work.

```mermaid
sequenceDiagram
    participant K as Key listener
    participant C as Controller
    participant R as FieldSession / Rust
    participant F as Captured field adapter
    participant S as Statusline
    K->>C: f
    C->>R: submitKey(f, facts)
    R-->>C: consume, pending f, no requests
    C-->>K: consume
    C->>S: NORMAL f
    K->>C: i
    C->>R: submitKey(i, facts)
    R-->>C: consume, pending cleared, read snapshot
    C-->>K: consume
    C->>S: NORMAL
    C->>F: readSnapshot()
    F-->>C: a😀i, selection (0, 0)
    C->>R: replyToSnapshot(ids, snapshot)
    R-->>C: set caret to UTF-16 offset 3
    C->>F: setCaret(atUTF16Offset: 3)
    F-->>C: finished, observed (3, 0)
    C->>R: replyToCaretChange(ids, readback)
    R-->>C: verified Normal mode
```

## Integration tests without launching two apps

Use a test-only `TextViewFieldAdapter` around an in-memory `NSTextView` on the main actor. Drive the real controller, Swift bridge, Rust session, and request loop. The harness supplies focus and neutral keys, delivers pass-through characters using the view’s native editing API, and records statusline updates. Assert directly against the view’s text and selected range. No event tap, AX permission, or second process is needed for this suite.

| Test | What to observe |
|---|---|
| Esc f i i x on `a😀i`, starting at offset 1 | Escape readback at 0, pending f with no snapshot, find readback at 3, then Insert and native text `a😀xi`. |
| Duplicate focus after f | Same session and pending f. The next i still completes the find. |
| Switch from field A to B before a scheduled request runs | No write to B from A’s operation. A late result cannot restore A’s statusline. |
| Statusline loses geometry while a field remains active | Panel hides. The field keeps its session and can finish the motion. |

Keep a small two-process fixture suite for behavior only the real macOS boundary exercises: AX discovery and readback, field-editor focus, key suppression and pass-through, and panel placement and click-through. Use the fixture’s own AppKit readout as an independent witness. The in-memory suite should carry most day-to-day behavior coverage.

## Decisions to review

- Should visible bounds be a method on the field adapter or a separate geometry provider keyed by target identity?
- Which observations invalidate cached input facts while focus stays on the same field?
- What outcome should the controller send for a focus change before dispatch versus one during an outstanding write?
