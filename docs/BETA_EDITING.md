# Core beta editing checklist

The beta goal is to revise a paragraph in a native macOS text field using familiar Vim commands. The order below is a proposed build order based on the commands we reach for most.

## Working today

- [x] `Esc` enters Normal mode in an eligible field. `i` returns to Insert so typing goes to the host.
- [x] `w` and `b` move to word starts, including counted motions such as `3w` and `2b`.
- [x] `f{char}` and `F{char}` find a character on the current line, forward or backward. Both accept counts. Targets currently include printable ASCII and space.

The [command parser](../crates/core/src/pending_command.rs) and [session tests](../crates/core/src/field_session.rs) cover these commands. Fast `wix` and `3feix` have also been tried in TextEdit.

## 1. Make a useful edit

- [x] `dw` deletes to the next word start using the existing `w` motion and stays in Normal mode.
- [x] `e` moves to the end of a word.
- [x] `cw` changes from the caret through the end of the current word and enters Insert. From `|one two`, typing `cwred` gives `red| two`.
- [x] `ciw` changes the inner word and enters Insert. Preserve the surrounding spaces and punctuation when changing a word between them.
- [x] `diw` deletes the same word and stays in Normal.
- [x] Extend `d{motion}` and `c{motion}` to the other existing motions. Try `df,` in the middle of a sentence.
- [x] `dd` deletes a whole line.
- [x] `cc` replaces its contents and leaves you typing on that line.
- [x] `x` deletes the character under the caret. Try `2x` to delete two characters.
- [x] `r{char}` replaces the character under the caret. From `|abc!`, `3rx` gives `xx|x!`.

## 2. Position the caret and edit a line

- [x] `h` and `l` move one character left or right.
- [x] `0` and `$` move to the start and end of a line. Try `d$` and `c$` to edit through the end of the line.
- [x] `j` and `k` move between lines, preserving the desired column across a shorter line.
- [x] In Normal mode, `o` opens a line below the current line and `O` opens one above it. Both enter Insert mode.
- [x] `a`, `A`, and `I`
- [x] `C` and `D`
- [x] `t{char}` stops just before the target. Try `dt,` to delete up to a comma and keep the comma.
- [x] `T{char}` searches backward on the current line and stops just after the target.

## 3. Reuse text and edit delimited content

- [x] `y{motion}` yanks a range, and `yy` yanks a whole line. Try `2yy` to yank two lines.
- [x] Yank, delete, and change save text in the unnamed register, which survives switching fields.
- [x] `p` puts characterwise text after the caret and `P` puts it before. Both accept counts.
- [x] In a multiline field, `yyp` duplicates a line below and `yyP` duplicates it above.
- [x] In a single-line field, puts replace each line break with a space and keep the original register intact.
- [x] Yank, delete, and change copy plain text to the [system clipboard](REGISTERS.md#system-clipboard). A fresh Cmd-C supplies the next `p` or `P`.
- [ ] Flash a highlight over yanked text without changing the native selection. Swift currently logs the requested range.
- [x] `i"` targets the contents of double quotes. Try `di"` to empty a quoted string and `ci"` to replace its contents while keeping both quotes.
- [x] `i'` targets the contents of single quotes.
- [x] `` i` `` targets the contents of backticks.
- [ ] `i(`, `i[`, and `i{` target the contents of the innermost enclosing pair. From `bar(fo|o(baz))`, `di(` should leave `bar(|)`.
- [ ] Around text objects include surrounding text. Try `aw` for a word with adjacent whitespace, `a"` for a string with its quotes, and `a(` for a pair with its parentheses.
- [x] `u` requests native undo with Cmd-Z.
- [x] `Ctrl-r` requests native redo with Cmd-Shift-Z.

## 4. See the range before editing

- [x] `v` enters characterwise Visual mode. Motions such as `w` extend the selection, and `Esc` returns to Normal.
- [x] Pressing `v` again returns to Normal at the active end of the selection.
- [x] `d` and `x` delete the selection and return to Normal.
- [x] `c` deletes the selection and enters Insert.
- [x] `r{char}` replaces each selected character with the same character and preserves line breaks.
- [x] `iw`, `i"`, `i'`, and `` i` `` expand the selection. Inside `"hello"`, try `vi"` to select `hello`, then `i"` again to include both quotes.
- [x] `y` yanks the selection, collapses it to its start, and returns to Normal.
- [x] Visual `p` replaces the selection and saves the displaced text. Visual `P` keeps the original register.
- [x] A linewise put splits the surrounding text onto separate lines. Try `yyjvl2p` to insert two copies in a single replacement.
- [ ] A host word selection, such as a double-clicked word, can become a Visual selection that `w` extends. Revisit mouse behavior with this slice.

## 5. Navigate longer fields

- [ ] `gg` and `G` jump to the first and last lines. Use Vim's counted forms `{number}gg` or `{number}G` to jump to a specific line.
- [ ] `Ctrl-d` and `Ctrl-u` move down and up by half a screen in a scrollable field.

## 6. Keep editing reliable across apps

- [ ] [VIM-40](https://linear.app/vim-universal/issue/VIM-40) Recover from uncertain edits when safe, without requiring the user to refocus the field.
- [ ] [VIM-41](https://linear.app/vim-universal/issue/VIM-41) Handle interrupts and host shortcuts while a command is pending.
- [ ] [VIM-46](https://linear.app/vim-universal/issue/VIM-46) Skip a caret move if the field text has changed since planning.
- [ ] [VIM-49](https://linear.app/vim-universal/issue/VIM-49) Correct selection offsets across line breaks in Slack.
- [ ] Keep `dd` and `p` as separate undo steps when deletion empties the field. After `ddpu`, the field should be empty.
- [ ] Keep the statusline aligned as the window moves, resizes, or scrolls. Hide it when the field scrolls out of view.
- [ ] [VIM-32](https://linear.app/vim-universal/issue/VIM-32) Verify the editing loop and interruption behavior, including undo after a Visual delete.

## Beta tryout

Give someone a few lines of their own text. Ask them to replace a word, trim a line, duplicate another line, and change a quoted phrase. Watch where they have to abandon Vim to finish the edit. Use that to reorder the remaining boxes.
