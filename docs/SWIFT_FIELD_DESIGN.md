# Swift field sessions

The first integration test should let us press Escape, then `f i`,
and watch the caret move in an ordinary AppKit text view. The same
Swift code should drive that motion in another app. Only the way we
read and change the field needs to vary.

## Implementation checklist

- [x] Extract the AX field adapter. Move the facts read from
  `VimUniversalApp.swift` and the snapshot, caret write, and readback
  from `FixtureMotionSpike.swift` onto the adapter.
- [x] Extract the controller. Move focused-session ownership, duplicate
  focus handling, key submission, and the request loop behind it. Keep
  the fixture’s event tap and AX observer in `AppDelegate`.
- [x] Verify the extraction in the existing fixture. Run the bridge tests,
  then try Escape, `f i`, and `i` followed by ordinary typing.
- [x] Drive that same sequence through the controller with an in-memory
  `NSTextView`. Verify that duplicate focus preserves a pending find.
- [x] Verify that queued work from a retired session leaves selections
  unchanged when switching fields or returning to the original field.
- [x] Replace the fixture PID tap with a session tap.
- [x] Wire the statusline to session updates and visible field bounds.
- [x] Follow the foreground app and apply the bundle-ID blocklist.
- [ ] Check the live macOS boundary: key suppression and pass-through across
  app switches, plus panel placement, scrolling, and click-through.
- [ ] fix: modifier passthru

## Who owns a focused field?

```mermaid
flowchart LR
    subgraph Swift
        Delegate[AppDelegate: event tap and focus observer] --> Controller[FieldSessionController]
        Controller <-->|keys and updates| Bridge[FieldSession]
        Controller <-->|text and selection| Adapter[FieldAdapter]
        Controller -->|UI state and bounds| Panel[FieldStatusline]
    end
    Bridge <-->|C ABI| Rust[Rust session]
    Adapter <-->|AX| Host[Focused host field]
```

`AppDelegate` owns one controller for the life of the app. The controller
owns one panel and at most one field session. Moving from field A to B
replaces the adapter, facts, and session together. Returning to A starts
a fresh session in Insert. Duplicate notifications for A keep its session.

Proposed Swift signatures (method bodies and initializers omitted):

```swift
final class AppDelegate: NSObject, NSApplicationDelegate {
    // Routes focus changes and keys to the active field.
    private let controller: FieldSessionController
    // Keeps the session-wide keyboard tap alive.
    private var keyTap: CFMachPort?
    // Watches for focus changes in the foreground app.
    private var focusObserver: AXObserver?

    // Switch focus observation when the foreground app changes.
    private func observeFrontmostApp(_ app: NSRunningApplication?)
    // Read current AX focus and tell the controller which field has it.
    private func updateFocusedElement(in app: AXUIElement)
}

final class FieldSessionController {
    private struct FocusedField {
        // Reads and updates this host field.
        let adapter: any FieldAdapter
        // Owns the Rust session for this field.
        let session: FieldSession
        // Caches field capabilities for the next keypress.
        var facts: FieldInputFacts
    }

    // Binds field access and Vim state for the current target.
    private var focused: FocusedField?
    // Shares one status panel across focused fields.
    private let statusline: FieldStatusline

    // Keep the session on duplicate focus, replace it on a switch, or clear it on blur.
    func focusChanged(to field: (any FieldAdapter)?)
    // Ask Rust whether to pass or consume this key.
    func handleKey(_ key: FieldKey, modifiers: KeyModifiers) -> KeyHandlingDecision
    // Publish current UI state and fulfill requests for their originating field.
    private func apply(_ update: FieldSessionUpdate, for field: FocusedField)
}
```

- **On focus change**, the AX observer re-reads focus and forwards the
  observed field to the controller. The controller asks the adapter
  whether it represents the same field and keeps the session if so.
  AX adapters compare elements with `CFEqual`; test adapters compare
  their underlying views by identity. Two wrappers can name one field.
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

## Which app gets the key?

Today the fixture uses `CGEvent.tapCreateForPid`. For the app, install
one `.cgSessionEventTap` and follow the foreground app with
`NSWorkspace`. The research spike already used a session tap with a
foreground PID check. The AX observer still belongs to one process.
[Event tap locations](https://developer.apple.com/documentation/coregraphics/cgeventtaplocation) · [Research tap](https://github.com/dbalatero/vim-experiments/blob/2e821e3956e98be0e26ccf2d9b42f874bd8ee03e/Sources/VimProbe/SlicePrototype.swift)

At startup and on activation, retire the previous app’s binding. Check
the new app’s bundle ID against a hardcoded set (start with Terminal
and VS Code). For an allowed app, install its AX observer and read its
current focus. Before consuming a key, confirm the frontmost PID still
matches the bound app. While identity or focus is uncertain, pass the
event through. This covers the gap between an app switch and its AX
notification without looking up bundle names on every keystroke.
[Workspace activation](https://developer.apple.com/documentation/appkit/nsworkspace/didactivateapplicationnotification)

Gameplay passes through whenever there is no eligible focused text field.
A game chat box that exposes a supported text field follows the usual
entry rules. To exclude a whole game, add its bundle ID to the blocklist.
This design needs no Game Mode or full-screen check.

## What does a field adapter do?

The adapter reads the field for editing and supplies bounds for the panel.

```swift
protocol FieldAdapter {
    // Compare the underlying targets across repeated focus observations.
    func representsSameField(as other: any FieldAdapter) -> Bool
    // Locate the visible part of the field in screen points.
    func readVisibleBounds() -> CGRect?
    // Read the capabilities and input state Rust uses to decide eligibility.
    func readInputFacts() -> FieldInputFacts?
    // Read the text and its UTF-16 selection together.
    func readSnapshot() -> FieldSnapshotOutcome
    // Move the caret and report the observed selection.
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

## What changes when Rust learns a new motion?

A plain-text word motion (`w`) should take only a Rust change. Swift
already forwards the character. In Normal mode Rust consumes the key,
requests a snapshot, computes the next word’s UTF-16 offset, and sends
the existing caret request. Swift moves the caret and reports where it
landed, exactly as it does for `f`.

## How would delete, yank, and change fit?

Take `dw`. Rust buffers `d`; once `w` completes the command, Rust asks
for a snapshot, computes the word range, and requests a range deletion.
Swift executes the edit on the bound field and reports what happened.
Rust can yank plain text from that same snapshot into a register. For
`cw`, Rust can enter Insert after the deletion is confirmed.

Add range deletion to the bridge and adapter once, when the first edit
needs it. Rust can then reuse it for both delete and change.
The host determines how Swift fulfills it. A native adapter can select
the range through AX and send native Delete to preserve host undo.
A browser adapter can use document positions when AX offsets cannot
locate the range reliably. Choose a supported route before dispatch.
If completion is uncertain, report it to Rust: retrying through a
second route could delete twice.
[Editing interface research](https://github.com/dbalatero/vim-experiments/blob/2e821e3956e98be0e26ccf2d9b42f874bd8ee03e/research/EDITING_PORT.md)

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

The controller owns one reusable, click-through panel. Its `apply`
method takes the UI state from **every** key response and request reply.
If the originating session is still current, it passes that state to
the panel on the main actor. A prefix such as `f` produces **NORMAL f**
even when there are zero requests. Confirmed Insert or focus loss hides
the panel. Visual can use the same path once Rust exposes it.

```swift
@MainActor
final class FieldStatusline {
    // Displays the statusline without taking keyboard focus.
    private let panel: NSPanel
    // Displays the Vim mode and pending input.
    private let label: NSTextField

    // Render the latest state beside the visible field.
    func show(_ state: SessionUiState, at visibleFieldBounds: CGRect)
    // Dismiss the panel until a field needs it again.
    func hide()
}
```

The panel lives in our process. To follow a field in another app, Swift
must move the panel when the field moves. When the panel is visible,
have the adapter report the field frame clipped to its scroll area and
window, in AppKit screen points. Refresh on window movement, resizing,
and scrolling where the host provides notifications. Coalesce reads
outside the key callback and discard results for a retired session.
Place the panel below the field, or above when space is tight. Hide it
when the visible frame disappears.

The prototype polled every 30 ms and verified native window movement and
click-through. Nested scrolling still needs a live fixture test. If a
host misses scroll notifications, try polling only while its panel is
visible and measure the cost before choosing an interval.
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

The harness calls `focusChanged(to:)` and `handleKey(_:modifiers:)`
directly. It supplies a field adapter and neutral keys; only the live
event tap needs to translate a `CGEvent`. Keep the harness in the test target. Next, repeat a focus notification
mid-prefix and switch fields before a queued caret write. Those cases
exercise session ownership with two in-memory views. Keep the separate
fixture app for what only the live boundary can show us: AX focus and
readback, physical key suppression, and panel placement without stealing
focus.
