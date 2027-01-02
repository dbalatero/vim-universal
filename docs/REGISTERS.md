# Registers, yank, and put

Normal and Visual modes share the unnamed register across fields. By default,
`UnnamedPlus` also copies yanks, deletes, and changes to the macOS clipboard
as plain text. You can run `dw` in one field and press Cmd-V in another.
Copy text in another app and the next `p` or `P` uses it.

The [checklist](#possible-pr-boundaries) tracks verification and remaining work.

## What does a user see?

Start with `|one two` and `"old"` in the unnamed register. The bar marks the
caret. Run these commands in order.

| Keys | Field afterward | Unnamed register |
| --- | --- | --- |
| `dw` | `\|two` | `"one "` |
| `u` | `\|one two` | `"one "` |
| `Ctrl-r` | `\|two` | `"one "` |

Undo restores the document. It leaves the register alone. Redo also leaves
it alone. Neither command should write to the clipboard. I checked the
register contents after each step in clean Neovim.

Each row starts in Normal mode in a multiline field. These examples assume
the clipboard write succeeds and nothing else copies text between commands.

| Start | Keys | Field afterward | Unnamed register | Clipboard |
| --- | --- | --- | --- | --- |
| `\|one two` | `dwp` | `tone\| wo` | Characterwise `"one "` | `"one "` |
| `\|one` | `yyp` | `one\n\|one` | Linewise `"one"` | `"one\n"` |
| `c\|at\nabcd` | `yyjvlp` | `cat\na\n\|cat\nd` | Characterwise `"bc"` | `"bc"` |
| `c\|at\nabcd` | `yyjvlP` | `cat\na\n\|cat\nd` | Linewise `"cat"` | `"cat\n"` |

## Two policies, one set of commands

| Default operation | `Independent` | `UnnamedPlus` (default) |
| --- | --- | --- |
| Yank, delete, change | Record locally | Record locally and publish plain text |
| Put | Read the local unnamed register | Read the current system clipboard |
| Copy in another app | Leave the next put alone | Use the new clipboard on the next put |

The [app registry](../crates/core/src/ffi/session_registry.rs) shares one
[`ConfigStore`](../crates/core/src/config.rs) with the sessions and registers.
Both policies work in Rust. There is no user preference yet.

Even `x` can replace a previous copy, including rich text, with plain text.
Visual `p` publishes the displaced text. Use Visual `P` to keep the clipboard.

## What Rust remembers

Neovim calls `""` the **unnamed register**. Our `RegisterTarget::Default`
means the user omitted the prefix, as in `dw`. In `Independent`, that uses
the unnamed register. In `UnnamedPlus`, it also writes to the system
clipboard (`"+`), and plain `p` reads from there.

```rust
enum ClipboardMode { Independent, UnnamedPlus }
enum RegisterTarget { Default }
enum RegisterOperation { Yank, Delete, Change }

enum RegisterStyle { Characterwise, Linewise }

struct RegisterValue {
    text: Vec<u16>,
    style: RegisterStyle,
}

struct RegisterWrite {
    target: RegisterTarget,
    operation: RegisterOperation,
    value: RegisterValue,
}

struct ClipboardWrite {
    text: Vec<u16>,
}

enum PutSource {
    Local(RegisterValue),
    SystemClipboard,
}

impl Registers {
    fn new(config: ConfigStore) -> Self
    fn write(&mut self, write: RegisterWrite) -> Option<ClipboardWrite>
    fn put_source(&self, target: RegisterTarget) -> Option<PutSource>
    fn resolve_clipboard_value(&self, clipboard_text: Vec<u16>) -> RegisterValue
}
```

- `y{motion}`, `yy`, and Visual `y` record a yank. `d` and `x` record a delete.
  `c` records a change. This includes their Visual forms.
- `r`, Normal `p` and `P`, and Visual `P` leave the register alone. Visual
  `p` saves the displaced text as a characterwise delete. An empty selection
  at EOF displaces nothing, so the register stays intact.
- A characterwise value contains the exact selected UTF-16 units. It can span
  lines. A linewise value includes indentation and internal line breaks and
  excludes the final separator. One empty line is distinct from an unset register.

### Why does the value have a type?

The type tells `p` where to put the text. Start with `|two` and the same
three letters, `cat`, in the register. I checked both cases in clean Neovim.

| Value | Result of `p` | Where the caret lands |
| --- | --- | --- |
| Characterwise | `tca\|two` | On the last inserted character |
| Linewise | `two\n\|cat` | On the first nonblank character of the new line |

Normal `P` inserts before the caret or above the current line. In Visual
mode, both commands replace the selection. A linewise source puts the
inserted lines between two line breaks. A count repeats the lines with
one separator between copies.

For a single-line destination, Rust converts a copy to characterwise text.
Each CR, LF, or CRLF becomes one space. The conversion leaves the source
register intact. Visual `p` can still overwrite it after the edit succeeds.

### Can we capture the text in one place?

Yes. A [`DeletionPlan`](../crates/core/src/motion.rs) carries the range to
remove, the range to save, and the caret destination. Characterwise edits use
the same range twice. The [line planners](../crates/core/src/motion/line_edit.rs)
keep the original line contents for the register and adjust the deletion
range for the host.

- In `one\n|two`, `dd` removes `\ntwo` but records linewise `two`. The
  leading newline belongs to the previous line.
- For `cc` on `  |two`, our editor keeps the indentation so you can type
  there. It removes `"two"` and saves the whole line, `"  two"`.

Rust copies `text[plan.register_range]` into a `RegisterWrite` before
requesting deletion. It commits the write after verifying the edited text
and caret. When there is nothing to delete, no host edit is needed. For
example, `dd` on the only empty line saves an empty linewise value.

## How explicit targets fit later

Keep `Default` distinct from an explicit register. Only `Default` follows
the clipboard preference. The parser can later extend the target passed
to the same `write` and `put_source` methods.

```rust
enum RegisterTarget {
    Default,
    Named { name: RegisterName, append: bool },
    Clipboard,  // "+
    BlackHole,  // "_
    LastYank,   // "0
}
```

`RegisterName` represents one validated lowercase ASCII letter. The parser
maps both cases to the same name. Uppercase requests append on writes.
Reads ignore case. A store can use 26 optional slots indexed by `a` through
`z`. Leave them unallocated until named commands are supported.

| Keys | Target | Behavior |
| --- | --- | --- |
| `"ayy` | `a` | Replace slot `a` with the current line. |
| `"Ayy` | `a` | Append the current line to slot `a`. |
| `"bdw` | `b` | Save the deleted word in `b` and leave `a` alone. |
| `"ap` | `a` | Put the two saved lines below the current line. |
| `"+p` | Clipboard | Read the system clipboard even in `Independent` mode. |
| `"_dw` | Black hole | Delete without updating any register or the clipboard. |
| `"0p` | Last yank | Retrieve the most recent implicit yank even after `dw`. |

In clean Neovim with `unnamedplus`, I verified that `"ayy`, `"Ayy`, and
`"bdw` preserve the clipboard and register `"0`. Under `Independent`, the
unnamed register follows the most recently written named register, including
the combined value after an append. Resolve the target before any clipboard
request. Keep prefixes in pending input until the command completes or is
canceled. A prefix alone never requests a snapshot.

## Who requests clipboard access?

[`FieldSession`](../crates/core/src/field_session.rs) checks the clipboard
mode when it parses a complete put. A count alone requests nothing.

- In `Independent`, Rust requests the field snapshot and then calls
  `Registers::put_source`. An unset register leaves the field alone.
- In `UnnamedPlus`, Rust requests `ReadClipboard` once, even for `3p`.
  [Swift](../apps/macos/FieldSessionController.swift) reads
  `NSPasteboard.general` and returns an optional string through the
  [C bridge](../crates/core/include/VimUniversalCoreFFI.h). Rust copies
  the UTF-16 text, resolves its style, and stores the value on
  [`InFlightOperation`](../crates/core/src/field_session/execution.rs).
  It then requests a fresh field snapshot. The put planner takes the saved
  value and uses the field's current text and selection.

An unavailable or non-text clipboard ends the operation without requesting a
snapshot or using an old register. An empty string reaches the planner and
produces no edit. A single newline can represent a whole empty line.

### What survives a trip through the clipboard?

Rust [copies characterwise text verbatim](../crates/core/src/registers.rs)
and appends one LF to a linewise value. The clipboard carries plain text
without a separate register type.

Starting at `|cat\ndog`, both `v$y` and `yy` copy `"cat\n"`. The first
selects the characters through the line break. The second yanks a whole
line. To preserve that distinction, Rust compares the clipboard text with
what the current unnamed register would publish.

| Unnamed register | Clipboard | Value used by the put |
| --- | --- | --- |
| Characterwise `"cat\n"` | `"cat\n"` | Characterwise `"cat\n"` |
| Linewise `"cat"` | `"cat\n"` | Linewise `"cat"` |
| Unset | `"cat\r\n"` | Linewise `"cat"` |
| Unset | `"cat\n\n"` | Linewise `"cat\n"` |
| Linewise `"cat"` | `"cat"` | Characterwise `"cat"` |

An exact match reuses the saved style. Otherwise, Rust strips exactly one
trailing CRLF, LF, or CR and treats the result as linewise. Text without a
final separator is characterwise. Reading leaves the unnamed register intact.

### External copy wins in UnnamedPlus

Start at `|one two`, run `dw`, then copy `cat` in another app. Return to
`|two` and press `p`.

| Mode | Source | Result |
| --- | --- | --- |
| `UnnamedPlus` | External copy of `cat` | `tca\|two` |
| `Independent` | Local delete of `"one "` | `tone\| wo` |

Reads happen on demand. We don't poll or track `changeCount`. If another
app copies exactly the same text, Rust still reuses the saved style.

### Write scheduling and focus changes

Rust saves the register locally and defers `WriteClipboard` until any caret
correction finishes. Swift clears the pasteboard, writes the string, and
replies with the result. Rust waits for that reply before draining queued
keys in the same session. A fast `yyp` or `dwp` therefore reads after the
write completes.

If the write fails, Swift logs the failure. Rust keeps the verified edit
and local register and resumes queued input. A queued `p` reads whatever
the clipboard now contains, which could be unrelated text. If the read
returns no string, that put does nothing.

Focus can change while Swift waits for a field to report an edit. If focus
moves after Backspace but before Swift can verify `dw`, the first field may
already have changed. Swift skips the unverified clipboard write and the
old session's queued `p`. The new field starts in Insert mode. A native
Cmd-V in another app reads the pasteboard immediately and doesn't wait for
the old session.

## Full round trip for dw

Start in Normal mode at `|one two`. The unnamed register and clipboard both
contain `"old"`. We want `|two` in the field and `"one "` in the register,
including the space. The example uses session 7 and illustrative operation IDs.
Operation 43 runs only in `UnnamedPlus`. This example needs no caret correction.

```mermaid
sequenceDiagram
    participant S as Swift controller
    participant F as Rust FieldSession
    participant R as Rust Registers
    participant H as macOS

    S->>F: submitKey(d)
    F-->>S: Consume, pending "d", no requests
    S->>F: submitKey(w)
    F-->>S: Consume, clear pending input, ReadFieldSnapshot(7, 41)
    S->>H: Read text and selection
    H-->>S: "one two", caret 0
    S->>F: replyToSnapshot(7, 41, "one two", caret 0)
    Note over F: Prepare RegisterWrite for a characterwise delete of "one " into Default
    Note over F: Expect "two", caret 0
    F-->>S: DeleteRange(7, 42, start 0, length 4)
    S->>H: Select and verify "one ", check focus, post Backspace
    H-->>S: "two", caret 0
    S->>F: replyToDeletion(7, 42, "two", caret 0)
    Note over F: Verify IDs, exact UTF-16 text and collapsed caret
    F->>R: write(register_write)
    alt Independent
        R-->>F: None
    else UnnamedPlus (default)
        R-->>F: Some(ClipboardWrite("one "))
        F-->>S: WriteClipboard(7, 43, "one ")
        S->>H: Write plain text to the pasteboard
        H-->>S: Success
        S->>F: replyToClipboardWrite(7, 43, success)
    end
    F-->>S: Finish in Normal and drain queued keys
```

**Where does the text live between calls?** While planning operation 42,
Rust copies UTF-16 units `0..4` out of the borrowed snapshot into the pending
deletion. Swift receives just the deletion range and IDs. The previous
register value remains available until Rust verifies the deletion.

**Where do the registers enter the call?**
[`vu_session_reply_to_deletion`](../crates/core/src/ffi.rs) gives the handler
two mutable references for this call, one to the current `FieldSession` and
one to the shared `Registers`. Swift still sends only the observed result.

```rust
session_registry().with_session_and_registers(handle, |session, registers| {
    session.handle_deletion_reply(reply, registers)
})
```

The registry lock is released before Swift accesses the pasteboard. In
`Independent`, the clipboard stays `"old"`. In `UnnamedPlus`, a queued `p`
requests a clipboard read after the reply to 43. If the clipboard still
contains `"one "`, both policies produce `tone| wo`.

Rust ignores stale or duplicate replies. A matching deletion reply with
unexpected text or selection retires the session and leaves both stores
unchanged.

## Who owns the registers?

The [Swift controller](../apps/macos/FieldSessionController.swift) creates
a new field session when focus changes. A register stored in that session
would disappear between Slack and TextEdit.

The app stores one `Registers` alongside the sessions in
[`SessionRegistryState`](../crates/core/src/ffi/session_registry.rs).
`with_session_and_registers` borrows both for the synchronous Rust calls
that need them. No session stores a reference to the registry.

```rust
let SessionRegistryState { sessions, registers, .. } = &mut *state;
let session = sessions.get_mut(&handle).ok_or(InvalidHandle)?;
operation(session, registers)
```

Swift drives the controller on the main actor. The [C API](../crates/core/include/VimUniversalCoreFFI.h)
also allows concurrent callers. Its existing mutex serializes access to the
process-wide handle table. This design adds no second lock or background thread.
Return owned requests and release the lock before Swift performs any host work.

Registry tests create a fresh `SessionRegistry::new(independent_store())`
per test. Session B can read a value saved by session A after A closes.
A separate registry starts empty.

Direct Rust session tests use a fake field with its own registers and
clipboard. Tests through the exported C functions share the process-wide
registry. [Swift controller tests](../apps/macos/FieldSessionControllerTests.swift)
inject clipboard closures so they leave the system clipboard alone.

## When does a write count?

1. Parse the entire command. A prefix like `y` needs no field snapshot.
2. Resolve the range against a fresh snapshot. A yank can save the text
   locally without editing the field. Visual yank also returns to Normal
   and collapses the selection. Swift logs the requested highlight range.
3. For a delete or change, carry the candidate value in
   [`PendingFieldRequest::Deletion`](../crates/core/src/field_session/execution.rs).
   Visual `p` carries the displaced text in `PendingFieldRequest::Replacement`.
   Record the value once the matching reply verifies the edited text and host caret.
   A stale reply, refusal, or mismatch leaves the previous value intact.
4. Finish any caret correction. In `Independent`, resume queued input.
   In `UnnamedPlus`, send any deferred clipboard write and wait for its
   reply before resuming queued input.

Both policies use `request_put` to plan the replacement. Swift verifies the
destination, posts Unicode events, and reports the result. Rust verifies
the edit before correcting the caret or processing queued input.

## Decisions to revisit

- Should a failed clipboard write cancel a queued put? Today the put reads
  the current clipboard, even if the write failed.
- Should copies from another app with identical text reset the register
  style? Today an exact text match preserves it.

For later, `"A` appends to register `a`. If you save the word `one` and
append the word `three`, Neovim gives you `onethree`. If you append the
whole line `three four` instead, Neovim puts it on a second line and treats
the result as two whole lines. We can test those cases when we add named
registers. Delete history can wait.

## Possible PR boundaries

### Shared register storage

- [x] Store characterwise and linewise values and test both clipboard policies.
- [x] Share registers across field sessions and isolate separate registries.
- [x] Save text for `d`, `c`, and `x` after verified deletion. Cover stale
  replies, failed edits, final-line `dd`, and indented `cc`.

### Local yank

- [x] Support local yanks with `ClipboardMode::Independent`.
- [x] Add `y{motion}`, `yy`, and counts. Verify text, style, and caret position.
- [x] Add Visual `y`. Verify selection collapse and return to Normal.
- [x] Send the yank range through the FFI and log it in Swift.
- [ ] Draw a temporary highlight over the yanked text without changing the
  native selection.

### Local put

- [x] Resolve `p` and `P` through `put_source`. Insert characterwise text
  after or before the current grapheme and handle counts.
- [x] Put whole lines below or above the current line. Cover indentation,
  empty lines, and EOF.
- [x] Adapt puts to single-line fields while preserving the source register.
- [x] Replace Visual selections with characterwise or linewise text.
  Verify counts, both directions, and caret placement.
- [x] Save displaced text only after a verified Visual `p`. Preserve the
  register on Visual `P`, an empty selection at EOF, or a failed replacement.
- [x] Verify cross-field and repeated puts, including a queued `p` after
  `dd` and after Visual `p`.
- [x] Verify one-step native undo and redo for standalone puts in AppKit,
  including replacements delivered as several events.
- [x] Verify a fast `dwp` with `p` queued before deletion completes.
- [x] Verify with a fake clipboard that an external copy leaves `p` and `P`
  unchanged in `Independent`.
- [ ] Keep undo steps separate when `dd` empties the field. AppKit can
  group the following `p` with the deletion, so one undo reverses both.

### System clipboard

- [x] Add clipboard writes through the FFI and Swift. Test write failures
  with a fake clipboard.
- [x] Manually verify `dw` followed by Cmd-V in another field.
- [x] Read the current clipboard on `p` and `P`. Verify that an external
  Cmd-C wins and an unreadable or non-text clipboard leaves the field alone.
- [x] Preserve register style on an exact text match and infer the style of
  external text from its final line break.
- [x] Verify that Visual `p` publishes displaced text after a successful
  replacement and Visual `P` preserves the clipboard.
- [x] Verify queued `yyp` and `dwp` in `UnnamedPlus`, including a failed
  write before the queued put.
- [x] Verify that switching fields before deletion readback skips the
  clipboard write and the old session's queued put.
- [x] Switch the app default to `UnnamedPlus`.

### Later

- [ ] Add explicit register prefixes, named registers, and uppercase append.
- [ ] Expose the clipboard policy as a user preference.

See Neovim's [register rules](https://neovim.io/doc/user/change/#registers)
and [clipboard option](https://neovim.io/doc/user/options/#clipboard-unnamedplus).
The [earlier transfer experiments](https://github.com/dbalatero/vim-experiments/blob/2e821e3956e98be0e26ccf2d9b42f874bd8ee03e/research/ARCHITECTURE.md#L327-L343)
describe rich content and host limitations. Clipboard integration supports plain text only.
