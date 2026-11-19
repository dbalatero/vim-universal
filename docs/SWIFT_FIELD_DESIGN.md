# Swift field sessions

Draft for discussion. The first behavior to design around is typing Escape, f, i, i, x in a native field containing `a😀i`. The find crosses the emoji, the second standalone command enters Insert, and the host inserts x. We want to exercise that path in one process in everyday tests.

## Input and focus

The key listener translates macOS events into neutral keys and modifiers. It asks the controller for Rust's immediate pass or consume decision and returns it to the event tap. Reading field text, writing a caret, and looking up overlay geometry happen outside the tap callback.

The focus observer supplies a target and its identity. A duplicate notification for the same field preserves the session and pending command. Moving focus retires the old binding. Any outstanding operation keeps its original session and field identity so its completion cannot update a newly focused field.

## One active binding

The proposed FieldSessionController holds one active binding containing the field adapter, observed input facts, and FieldSession. FieldSession owns the Rust handle. Rust interprets input, sequences operations, and decides whether a readback satisfies a requested change.

The controller submits a key and fulfills the resulting platform requests. It passes session and operation IDs back with each reply. The statusline receives UI state from immediate key responses as well as later replies, including responses that request no platform work.

## Field access

Start with the operations the working fixture already needs. A field adapter can read input facts, read a text and selection snapshot, and apply a UTF-16 caret offset with readback. A failed read, a target that disappeared, and a write with an uncertain outcome have different consequences for the session.

The first production implementation uses Accessibility. Selecting a mechanism for a future operation can depend on the field, the requested operation, and the evidence available to verify it. In one Chromium experiment two fields advertised the same AX capabilities but produced different caret offsets for the same request. [Routing experiment](https://github.com/dbalatero/vim-experiments/blob/2e821e3956e98be0e26ccf2d9b42f874bd8ee03e/research/AUTO_ROUTING.md)

AX text markers are a candidate technique within a native adapter. A browser or editor integration may need its own adapter because it owns different target identities and coordinates. We can revisit that boundary when a concrete operation needs another implementation. [Editing interface research](https://github.com/dbalatero/vim-experiments/blob/2e821e3956e98be0e26ccf2d9b42f874bd8ee03e/research/EDITING_PORT.md)

## Statusline

A display-only, click-through panel shows the current mode and pending command beneath the visible field, or above it when space is tight. Rust supplies the content. The platform supplies visible bounds in screen points. Losing geometry hides the panel while editing can continue. Losing the active field hides it and invalidates pending presentation updates. [Native statusline experiment](https://github.com/dbalatero/vim-experiments/blob/2e821e3956e98be0e26ccf2d9b42f874bd8ee03e/research/FIELD_STATUSLINE.md)

For the first slice, confirmed Normal entry shows NORMAL. A pending f immediately shows NORMAL f. Completing the motion clears the pending text. Insert hides the panel. Visual can follow the same path once the engine reports it.

## Integration tests

Most Swift behavior tests should instantiate an NSTextView in memory, use the real controller and Rust session, and inspect the view's text and selected range directly. A test adapter implements the same field operations using AppKit. The harness delivers pass-through characters to the native view and records what the controller asks the statusline to show.

Start the four-key sequence with the caret at UTF-16 offset 1. Assert the find leaves the caret at 3, the second i enters Insert, and a subsequent x produces `a😀xi`. Other cases worth exercising in process include repeated focus notifications and changing fields while a reply is pending.

Keep a small two-process fixture suite for behavior that needs the actual macOS boundary. Examples include AX attribute availability, remote caret readback, key suppression, and overlay placement and click-through.

## Open questions

- Should field geometry live on the field adapter or on a separate provider associated with the same target?
- When should cached facts be refreshed for a field that stays focused while its capabilities change?
- How should the controller retire outstanding work when focus changes, and what completion evidence does Rust need before accepting more input?
