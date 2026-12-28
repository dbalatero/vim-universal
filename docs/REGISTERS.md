# Registers, yank, and put

Working draft. The first goal is to make `dw` save the deleted word. Start
with `|one two`, type `dw`, then press Cmd-V in another field. With clipboard
sharing enabled, you should get `"one "`, including the space.

Start with the operators we already have, `d`, `c`, and `x`. Get their register
and clipboard behavior working before adding yank and put. Explicit register
prefixes such as `"a` can wait.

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

## Two policies, one set of commands

| Default operation | `Independent` | `UnnamedPlus` |
| --- | --- | --- |
| Yank, delete, change | Record locally | Record locally and publish plain text |
| Put | Read the local unnamed register | Read the current system clipboard |
| Copy in another app | Leave the next put alone | Use the new clipboard on the next put |

Start the app with `Registers::new(ClipboardMode::UnnamedPlus)` in
`SessionRegistry::new()` once the Swift clipboard code is ready. Each test
can choose its own mode. We can add a user preference later. With this
default, even `x` replaces whatever the user copied, including rich text.

## What Rust remembers

Neovim calls `""` the **unnamed register**. Our `RegisterTarget::Default`
means the user omitted the prefix, as in `dw`. In `Independent`, that uses
the unnamed register. In `UnnamedPlus`, it also writes to the system
clipboard (`"+`), and plain `p` reads from there.

```rust
enum ClipboardMode { Independent, UnnamedPlus }
enum RegisterTarget { Default }
enum RegisterOperation { Yank, Delete, Change }

enum RegisterValue {
    Characterwise(Vec<u16>),
    Linewise(Vec<u16>),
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
    fn write(
        &mut self,
        target: RegisterTarget,
        operation: RegisterOperation,
        value: RegisterValue,
    ) -> Option<ClipboardWrite>
    fn put_source(&self, target: RegisterTarget) -> Option<PutSource>
}
```

- `y{motion}`, `yy`, and Visual `y` record a yank. `d` and `x` record a delete.
  `c` records a change. This includes their Visual forms. `r` and `p` leave
  the register alone.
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

### Can we capture the text in one place?

Yes. Have the deletion planner return the range to remove, the range to save,
and the caret destination. For characterwise edits, use the same range twice.
The [line planners](../crates/core/src/motion/line_edit.rs) already compute
`line_contents` before adjusting the range for the host. Keep that range for
the register. Two examples explain why we need it.

- In `one\n|two`, `dd` removes `\ntwo` but records linewise `two`. The
  leading newline belongs to the previous line.
- For `cc` on `  |two`, our editor keeps the indentation so you can type
  there. It removes `"two"` and saves the whole line, `"  two"`.

At the last step before requesting deletion, copy `text[plan.register_range]`
once into the pending operation. All motions share that step. Only update the
register after Swift confirms the edit.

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

`Registers` owns the clipboard policy. `FieldSession` owns the sequence of
platform requests. Swift reads and writes the macOS pasteboard.
`Registers::write` returns `Some(ClipboardWrite { text })` when the session
should issue `PlatformRequest::WriteClipboard` and `None` for a local write.

For plain `p`, `put_source(RegisterTarget::Default)` returns a local value,
`None` for an unset local register, or `Some(PutSource::SystemClipboard)`.
Only the last case triggers `PlatformRequest::ReadClipboard`. It works even
if the user copied text before Vim Universal started. Both requests own their
data so no register borrow survives a round trip through Swift.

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

Every plain `p` in `UnnamedPlus` requests the current clipboard text from
Swift. Rust waits for that read before planning the put. In `Independent`,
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
Rust and Swift already handle the snapshot and deletion. Register capture
and clipboard publication are proposed additions.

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
    Note over F: Save candidate "one " and expected result "two", caret 0
    F-->>S: DeleteRange(7, 42, start 0, length 4)
    S->>H: Select and verify [0, 4), check focus, post Backspace
    H-->>S: "two", caret 0
    S->>F: replyToDeletion(7, 42, "two", caret 0)
    Note over F: Verify IDs, exact UTF-16 text and collapsed caret
    F->>R: write(Default, Delete, Characterwise("one "))
    alt UnnamedPlus
        R-->>F: Some(ClipboardWrite("one "))
        F-->>S: WriteClipboard(7, 43, "one ")
        S->>H: Write plain text to the pasteboard
        H-->>S: Success
        S->>F: replyToClipboardWrite(7, 43, success)
    else Independent
        R-->>F: None
    end
    Note over F: No caret correction needed here
    F-->>S: Finish in Normal and drain queued keys
```

**Where does the text live between calls?** While planning operation 42,
Rust copies UTF-16 units `0..4` out of the borrowed snapshot into the pending
deletion. Swift receives just the deletion range and IDs. The previous
register value remains available until Rust verifies the deletion.

**Where do the registers enter the call?** The proposed change to
[`vu_session_reply_to_deletion`](../crates/core/src/ffi.rs) gives the handler
two mutable references for this call, one to the current `FieldSession` and
one to the shared `Registers`. Swift still sends only the observed result.

```rust
session_registry().with_session_and_registers(handle, |session, registers| {
    session.handle_deletion_reply(reply, registers)
})
```

On the verified path, `registers.write` updates the unnamed register and
returns an optional clipboard write. For `Some`, the session allocates ID 43,
replaces the pending deletion with a pending clipboard write, and returns an
owned request. Swift can now access the pasteboard with the registry unlocked.
For `None`, the session can finish immediately and the clipboard stays `"old"`.

**What if the user typed `dwp`?** Defer `p` while work is pending. In
`UnnamedPlus`, a successful reply to 43 lets Rust process `p` and request
the current clipboard. If nothing else copied text, the result is `tone| wo`.
The characterwise put inserts `"one "` after the `t` and lands on the space.

**What if something goes wrong?** Ignore stale or duplicate replies. A
matching deletion reply with unexpected text or selection retires the session
and leaves both stores unchanged. A clipboard failure after verified deletion
leaves `|two` in the field and `"one "` in the local register. Report the
failure without assuming what remains on the pasteboard or repeating the edit.

## Who owns the registers?

The [Swift controller](../apps/macos/FieldSessionController.swift) creates
a new field session when focus changes. A register stored in that session
would disappear between Slack and TextEdit.

**Proposal:** store one ordinary `Registers` next to the sessions in
[`SessionRegistryState`](../crates/core/src/ffi/session_registry.rs).
The app already has one registry. Borrow the session and registers together
for the synchronous Rust calls that need both. Keep register policy in the
portable core. No session stores a reference to the registry.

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
tests, use a helper in the test module that creates a fresh
`SessionRegistry::new()` and a session handle for each test. The registry
tests already create their own registries. A cross-field test can delete in
session A, release A, and create B in that same registry. B should see the
saved value. A fresh registry should be empty.

Tests that call `FieldSession` directly can pass a local `Registers`.
Tests that go through the exported C functions still use the process-wide
registry. Give Swift tests a fake clipboard and avoid assumptions about the
initial contents of shared registers.

## When does a write count?

1. Parse the entire command. A prefix like `y` needs no field snapshot.
2. Resolve the range against a fresh snapshot. For a yank, capture the value
   immediately. Visual yank also returns to Normal and collapses the selection.
3. For a delete or change, carry the candidate value in
   [`PendingFieldRequest::Deletion`](../crates/core/src/field_session/execution.rs).
   Record it once the matching reply verifies the edited text and host caret.
   A stale reply, refusal, or mismatch leaves the previous value intact.
4. In the version shown above, wait for Swift's clipboard reply before continuing
   to any caret correction. Keep queued input behind the operation so a fast
   `p` sees the completed write. If publication fails, report it and keep the
   verified edit and local value. Never replay the edit.

For put, resolve the source first, then acquire a fresh destination snapshot.
Rust plans characterwise insertion after the current grapheme or linewise
insertion below the current line. The host must verify a **collapsed** insertion
point. Today's Swift `replaceRange` requires a nonempty selection. Reuse Unicode
event delivery, with a separate insertion precondition and verified readback.
Rust owns final caret placement. Test empty fields, EOF, CRLF, and one-step undo.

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

**First milestone — delete a word and paste it with Cmd-V.**

1. Store a value in Rust. Test the two clipboard policies without macOS.
2. Share the store across field sessions. Test switching fields.
3. Connect existing deletes and changes. Verify `dw`, `x`, final-line `dd`,
   indented `cc`, and failed edits with a fake field.
4. Add clipboard writes through the FFI. Test with a fake clipboard first,
   then verify `dw` followed by Cmd-V in another field.

**Later milestones — yank and put.**

5. Add Normal and Visual yank using the same register code.
6. Add clipboard reads with `p`. Verify `yyp`, `dwp`, external Cmd-C,
   cross-field put, and native undo.

See Neovim's [register rules](https://neovim.io/doc/user/change/#registers)
and [clipboard option](https://neovim.io/doc/user/options/#clipboard-unnamedplus).
The [earlier transfer experiments](https://github.com/dbalatero/vim-experiments/blob/2e821e3956e98be0e26ccf2d9b42f874bd8ee03e/research/ARCHITECTURE.md#L327-L343)
describe rich content and host limitations. This draft covers plain text only.
