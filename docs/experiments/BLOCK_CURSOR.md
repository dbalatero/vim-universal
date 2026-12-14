# A Normal-mode block cursor on macOS

2026-12-13 · Local prototype based on `9223860`. Only this note is retained.

Source code still lives in the `prototype/block-cursor` Git branch.

**The best result was a translucent blue block exactly the width of the
character, with the native caret free to blink.** At `o|ne`, the overlay
tints the `n`. The host still has a collapsed selection before it. Returning
to Insert mode or leaving the field removes the overlay.

## What we tried

The [original VimMode.spoon cursor][spoon] drew a 20% black rectangle over
one UTF-16 unit and polled Accessibility (AX) at 60 Hz. We tried matching
the blue of Vim Universal's Normal-mode statusline and hiding the blink.

| Trial | What we saw in the native field fixture |
| --- | --- |
| Add a solid two-point strip over the caret | A sliver blinked through on some letters. Rounding a character's left edge from 839.996 to 839 points shifted the strip almost a full point. |
| Round both sides of the strip outward | The strip covered the measured caret position, but left very little of an `i` or `.` visible. |
| Align the strip to pixels and widen the block to at least 44% of line height | The tint spilled onto the next character. It became harder to tell which character a command would affect. |
| Remove the strip and minimum width | Narrow letters stayed readable. We preferred the blink to the overlap. |

The [native caret API investigation][native] found no public AX control for
hiding another app's insertion bar. AppKit lets an app [hide its own
indicator][indicator]. macOS also offers [Prefer non-blinking cursor][motion],
which leaves a steady bar across supporting apps, including in Insert mode.
We left that system setting alone.

## How to rebuild it

The experiment was entirely in Swift under `apps/macos`. Rust already
reported the mode and drove caret movement. Drawing the block required no
extra text snapshot, selection write, or change to the Rust protocol.

1. In `FieldSessionController`, keep one `FieldBlockCursor` beside the
   statusline. After `fulfillPlatformRequests` drains the updates, check
   that the same session still has focus. Track the field if the final mode
   is Normal. Cancel tracking and hide the panel on Insert or focus change.
2. In `AXFieldAdapter`, read `AXSelectedTextRange` and require a valid,
   collapsed selection. Pass its UTF-16 location to `AXRangeForIndex`, then
   pass the returned range to `AXBoundsForRange`. This lets the host supply
   the full range for characters such as 😀. Require the range to start at
   the caret.
3. Convert AX screen coordinates to AppKit points using
   `y = CGDisplayBounds(CGMainDisplayID()).height - rect.maxY`. Hide the
   block if geometry is unavailable, height is zero, or the cell falls
   outside `readVisibleBounds()`. For a valid zero-width rectangle we tried
   half the reported height as a fallback.
4. Add `FieldBlockCursor.swift` to `BRIDGE_SOURCES` in `BUILD.bazel`. Use a
   clear, shadowless, floating `NSPanel` with `.borderless` and
   `.nonactivatingPanel`. Set `ignoresMouseEvents = true` and
   `hidesOnDeactivate = false`. Show it with `orderFrontRegardless()`.

The key drawing detail was preserving fractional edges. Give the panel a
whole-point frame and fill only the original rectangle inside its content
view. In `NSView.draw(_:)`, use the statusline blue at 38% opacity.

```swift
// Position the panel using the character's AppKit screen rectangle.
let frame = cell.integral
cursor.block = cell.offsetBy(dx: -frame.minX, dy: -frame.minY)
cursor.needsDisplay = true
panel.setFrame(frame, display: true)

// Inside the cursor view's draw(_:) method.
NSColor(srgbRed: 129 / 255, green: 175 / 255, blue: 250 / 255, alpha: 0.38)
    .setFill()
block.fill()
```

Refresh immediately after key processing. While in Normal mode, repeat the
geometry read after a 125 ms sleep to follow clicks, scrolling, and window
movement. The prototype used an `@concurrent` reader holding the AX handle
and updated AppKit on the main actor. Cancel the previous task on refresh
and check cancellation again after the read so a late result cannot bring
back an old cursor.

## What we verified

With the prototype and two additional tests, all 55 tests passed under
`bazel test //apps/macos:bridge_test`.

- `AXFieldAdapterTests` compared each character in `First line. W😀` with
  AppKit's `firstRect(forCharacterRange:actualRange:)` in single-line and
  multiline fields. The selection stayed unchanged. Selecting a range
  suppressed the block.
- `FieldSessionControllerTests` started at `si|x two`. Escape placed the
  block on the `i` in `s|ix two`. Pressing `w` moved it to `six |two`.
  The panel ignored clicks, stayed out of key focus, and disappeared on
  Insert and on blur.

To repeat the visual check after rebuilding, run `just run` and
`just fixture` in separate terminals. Pause on the `i` and period in
`First line.` and watch a full blink cycle. The tests checked geometry
and visibility. We judged readability by eye.

Open questions include empty lines, wrapped and bidirectional text, hosts
that return unusable AX rectangles, and the cost of polling large fields.

[spoon]: https://github.com/dbalatero/VimMode.spoon/blob/a428e1ae9cc5d937fa6d148da6e2a779c7594abd/lib/block_cursor.lua
[native]: https://github.com/dbalatero/vim-experiments/blob/2e821e3956e98be0e26ccf2d9b42f874bd8ee03e/research/NATIVE_CARET_APIS.md
[indicator]: https://developer.apple.com/documentation/appkit/nstextinsertionindicator
[motion]: https://support.apple.com/guide/mac-help/mchlc03f57a1/mac
