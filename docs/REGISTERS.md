# Registers, yank, and put

Normal and Visual modes share the unnamed register across fields. Yank,
delete, change, and put work locally. The app uses `ClipboardMode::Independent`,
so Cmd-C and Cmd-V still use the macOS clipboard separately.

The [PR checklist](#possible-pr-boundaries) tracks the remaining verification,
yank highlighting, and system clipboard integration.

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

Each row starts with a fresh multiline field in Normal mode. The system
clipboard stays unchanged throughout.

| Start | Keys | Field afterward | Unnamed register |
| --- | --- | --- | --- |
| `\|one two` | `dwp` | `tone\| wo` | Characterwise `"one "` |
| `\|one` | `yyp` | `one\n\|one` | Linewise `"one"` |
| `c\|at\nabcd` | `yyjvlp` | `cat\na\n\|cat\nd` | Characterwise `"bc"` |
| `c\|at\nabcd` | `yyjvlP` | `cat\na\n\|cat\nd` | Linewise `"cat"` |

## Two policies, one set of commands

| Default operation | `Independent` (current) | `UnnamedPlus` (planned) |
| --- | --- | --- |
| Yank, delete, change | Record locally | Record locally and publish plain text |
| Put | Read the local unnamed register | Read the current system clipboard |
| Copy in another app | Leave the next put alone | Use the new clipboard on the next put |

The [app registry](../crates/core/src/ffi/session_registry.rs) selects
`Independent`. Rust tests cover both policies at the register level.
The platform requests for clipboard access are still pending.

Switch to `UnnamedPlus` once Swift can publish and read text and Rust
can recover the register style on put. With that default, even `x` replaces
whatever the user copied, including rich text. A user preference can follow.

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
    fn new(mode: ClipboardMode) -> Self
    fn write(&mut self, write: RegisterWrite) -> Option<ClipboardWrite>
    fn put_source(&self, target: RegisterTarget) -> Option<PutSource>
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

Just before requesting deletion, Rust copies `text[plan.register_range]` into
a `RegisterWrite`. All motions share that step. Rust updates the
register after verifying Swift's readback of the text and caret.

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

Both `p` and `P` call `Registers::put_source(RegisterTarget::Default)`.
In `Independent`, `Some(PutSource::Local(value))` goes straight to
put planning. An unset register returns `None` and leaves the field alone.
An empty line is a valid linewise value.

In the later clipboard milestone, `FieldSession` will issue two requests
through the FFI. Swift will execute them against the macOS pasteboard.

- When `Registers::write` returns `Some(ClipboardWrite { text })`, issue
  `PlatformRequest::WriteClipboard`. A local write returns `None`.
- When `put_source` returns `Some(PutSource::SystemClipboard)`, issue
  `PlatformRequest::ReadClipboard`. Pass the resulting value to the same
  put planner used for local text.

Both requests own their data so no register borrow survives a round trip
through Swift.

### What survives a trip through the clipboard?

One [macOS pasteboard item](https://developer.apple.com/documentation/appkit/nspasteboarditem)
can offer several versions of the same content, such as plain text, RTF,
and HTML. For the first version, read and write plain text. Copying **cat**
from a rich editor and pressing `p` inserts the letters without the bold style.

Vim has a separate question to answer. Should `cat` go after the caret or on
its own line? Neither bold formatting nor the three letters tell us that.
One option is to write a private type alongside the public text on the same
item. Rust supplies the register kind, Swift carries it across the clipboard,
and other apps can still paste the public text. We still need a rule for
text copied by other apps.

### External Copy wins in UnnamedPlus

In `UnnamedPlus`, each `p` or `P` will request the current clipboard text
from Swift. Rust waits for that read before planning the put. In `Independent`,
the same command uses the local value and skips the clipboard entirely.

For example, start with `|one two`, run `dw`, then copy `cat` in another
app. With the caret back at `|two`, press `p`.

| Mode | Source | Result |
| --- | --- | --- |
| `UnnamedPlus` | External copy of `cat` | `tca\|two` |
| `Independent` | Local delete of `"one "` | `tone\| wo` |

If the clipboard is unreadable or has no plain text, leave the field alone.
Falling back to the local register would insert unexpected text.

AppKit exposes [`changeCount`](https://developer.apple.com/documentation/appkit/nspasteboard/changecount)
for tracking ownership changes. The owner callback can't observe every copy
between other apps. Polling can lag behind a quick Cmd-C followed by `p`.
Reading on demand also keeps unrelated clipboard text out of Rust. If we
cache linewise metadata, discard it when ownership changes, even if the new
text matches the old text.

### Write scheduling is still open

The diagram below shows Swift telling Rust whether a copy succeeded. That
lets Rust stop a fast `dwp` if the copy fails. Another option is for Swift
to process clipboard writes and reads on one serial queue and only send
replies for reads. Then Swift needs a way to tell a later read that the
previous write failed.

Neither option controls when other apps copy text. If we delay the write
from `dw`, we could overwrite a newer Cmd-C. Checking `changeCount` first can
catch some conflicts, but another app can still copy between our check and
our write.

## Full round trip for dw

Start in Normal mode at `|one two`. The unnamed register and clipboard both
contain `"old"`. We want `|two` in the field and `"one "` in the register,
including the space. The example uses session 7 and illustrative operation IDs.
Rust already captures the register value after verifying the edit. The
`Independent` branch shows the local flow. Operation 43 illustrates one
possible clipboard protocol for the later `UnnamedPlus` milestone.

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
    S->>H: Select and verify [0, 4), check focus, post Backspace
    H-->>S: "two", caret 0
    S->>F: replyToDeletion(7, 42, "two", caret 0)
    Note over F: Verify IDs, exact UTF-16 text and collapsed caret
    F->>R: write(register_write)
    alt Independent
        R-->>F: None
    else UnnamedPlus (proposed)
        R-->>F: Some(ClipboardWrite("one "))
        F-->>S: WriteClipboard(7, 43, "one ")
        S->>H: Write plain text to the pasteboard
        H-->>S: Success
        S->>F: replyToClipboardWrite(7, 43, success)
    end
    Note over F: No caret correction needed here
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

On the verified path, `registers.write` updates the unnamed register. In
`Independent`, the session can finish immediately and the clipboard stays
`"old"`. With the proposed clipboard reply, the session would issue request
43 and release the registry lock before Swift accesses the pasteboard.

**What if the user typed `dwp`?** Keep `p` queued until the deletion finishes.
In `Independent`, `p` reads `"one "` from the shared register, inserts it after
the `t` in `|two`, and lands on the space in `tone| wo`. In the proposed
`UnnamedPlus` flow, a successful reply to 43 lets `p` request the current
clipboard. The result is the same if nothing else copied text.

**What if something goes wrong?** Ignore stale or duplicate replies. A
matching deletion reply with unexpected text or selection retires the session
and leaves both stores unchanged. A clipboard failure after verified deletion
leaves `|two` in the field and `"one "` in the local register. Report the
failure without assuming what remains on the pasteboard or repeating the edit.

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

**Isolation in tests.** Share one register store across the app. For Rust
tests, create a fresh `SessionRegistry::new(ClipboardMode::Independent)`
per test. The registry tests save a value in session A, release A, and
create B in the same registry. B can read the saved value. A separate
registry starts empty.

Tests that call `FieldSession` directly can pass a local `Registers`.
Tests that go through the exported C functions still use the process-wide
registry. Give Swift tests a fake clipboard and avoid assumptions about the
initial contents of shared registers.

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
4. In `Independent`, finish any caret correction and resume queued input.
   A queued `p` can now see the new register value. In the proposed clipboard
   protocol, wait for Swift's write reply before any caret correction.
   If publication fails, report it and keep the verified edit and local
   value. Never replay the edit.

For local puts, [Rust](../crates/core/src/field_session.rs) resolves the
register when the destination snapshot arrives. Both put styles use
`request_put` to plan the range and any pending register write.
[Swift](../apps/macos/FieldSessionController.swift) verifies the requested
insertion point or selection, posts Unicode events, and reports the result.
Rust verifies the edit before correcting the caret or processing queued input.

## Decisions to revisit

1. **Text from other apps.** You copy `"cat\n"` in TextEdit. Should `p`
   insert a line below the caret or insert all four characters after it?
2. **A failed copy.** You type `dwp`. The word disappears, but macOS fails
   to copy it. Should we cancel that `p` or put the word from the local
   register? My preference is to cancel it and warn you. Otherwise you could
   paste something you copied an hour ago.
3. **Changing focus.** You type `dw` in Slack and switch to TextEdit before
   Swift finishes. What should happen if you press Cmd-V there immediately?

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

- [x] Switch the app registry to `ClipboardMode::Independent`.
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
- [ ] Verify a fast `dwp` with `p` queued before deletion completes.
- [ ] Confirm that external Cmd-C leaves local puts unchanged in `Independent`.
- [ ] Keep undo steps separate when `dd` empties the field. AppKit can
  group the following `p` with the deletion, so one undo reverses both.

### System clipboard

- [ ] Add clipboard writes through the FFI and Swift. Test failures with a
  fake clipboard, then verify `dw` followed by Cmd-V in another field.
- [ ] Read the current clipboard on `p` and `P`. Verify that an external
  Cmd-C wins and an unreadable or non-text clipboard leaves the field alone.
- [ ] Preserve register style across the round trip and decide how to
  interpret plain text copied by other apps.
- [ ] Verify that Visual `p` publishes displaced text after a successful
  replacement and Visual `P` preserves the clipboard.
- [ ] Decide how to order writes and reads across queued input, failed
  writes, and focus changes. Verify `yyp` and `dwp` in `UnnamedPlus`.
- [ ] Switch the app default to `UnnamedPlus`.

### Later

- [ ] Add explicit register prefixes, named registers, and uppercase append.
- [ ] Expose the clipboard policy as a user preference.

See Neovim's [register rules](https://neovim.io/doc/user/change/#registers)
and [clipboard option](https://neovim.io/doc/user/options/#clipboard-unnamedplus).
The [earlier transfer experiments](https://github.com/dbalatero/vim-experiments/blob/2e821e3956e98be0e26ccf2d9b42f874bd8ee03e/research/ARCHITECTURE.md#L327-L343)
describe rich content and host limitations. This draft covers plain text only.
