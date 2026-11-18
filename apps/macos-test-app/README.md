# macOS field fixture

From the repository root, run `bazel run //apps/macos-test-app` in the development shell.
The fixture opens as a separate app. Close its window or press ⌘Q to end the run.

**Reset fields** restores the sample text and places the caret just before 😀 in
the single-line field. The readout shows the focused public field's native text
and selection as a UTF-16 (start, length) pair. Hold Shift and press Right to
select the emoji. The range should change from (1, 0) to (1, 2).

Use the second editable field to try focus changes, the multiline field to try
typing and undo, and the read-only field to try selecting and copying. The
password field uses synthetic text and hides its contents from the readout.
