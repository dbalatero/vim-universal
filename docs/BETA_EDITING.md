# Core beta editing checklist

The beta goal is to revise a paragraph in a native macOS text field using familiar Vim commands. The order below is a proposed build order based on the commands we reach for most.

## Working today

- [x] `Esc` enters Normal mode in an eligible field. `i` returns to Insert so typing goes to the host.
- [x] `w` and `b` move to word starts, including counted motions such as `3w` and `2b`.
- [x] `f{char}` and `F{char}` find a character on the current line, forward or backward. Both accept counts. Targets currently include printable ASCII and space.

The [command parser](../crates/core/src/pending_command.rs) and [session tests](../crates/core/src/field_session.rs) cover these commands. Fast `wix` and `3feix` have also been tried in TextEdit.

## 1. Make a useful edit

- [x] `dw` deletes to the next word start using the existing `w` motion and stays in Normal mode.
- [x] `e` moves to word end
- [x] `cw` changes from the caret through the end of the current word and enters Insert. From `|one two`, typing `cwred` gives `red| two`.
- [x] `ciw` changes the inner word and enters Insert. Preserve the surrounding spaces and punctuation when changing a word between them.
- [x] `diw` deletes the same word and stays in Normal.
- [x] Extend `d{motion}` and `c{motion}` to the other existing motions. Try `df,` in the middle of a sentence.
- [x] `dd` deletes a whole line.
- [x] `cc` replaces its contents and leaves you typing on that line.
- [x] `x` removes under cursor, characterwise
- [x] `r` replaces under cursor

## 2. Position the caret and edit a line

- [x] `h` and `l` move one character left or right.
- [x] `0` and `$` move to the start and end of a line. Try `d$` and `c$` once both motions and operators work.
- [x] `j` and `k` move between lines, preserving the desired column across a shorter line.
- [ ] In Normal mode, `o` opens a new line below the current line and enters Insert mode.
- [x] `t{char}` stops just before the target. Try `dt,` to delete up to a comma and keep the comma.
- [x] `T{char}` searches backward on the current line and stops just after the target.

## 3. Reuse text and edit delimited content

- [ ] `y{motion}` yanks a range, and `yy` yanks a whole line.
- [ ] `p` puts the yanked text back. Pair this with yank so a tester can actually duplicate a line with `yyp`.
- [x] `i"` targets the contents of double quotes. Try `di"` to empty a quoted string and `ci"` to replace its contents while keeping both quotes.
- [x] `i'` targets the contents of single quotes.
- [x] `` i` `` targets the contents of backticks.
- [ ] `i(`, `i[`, and `i{` target the contents of the innermost enclosing pair. From `bar(fo|o(baz))`, `di(` should leave `bar(|)`.
- [ ] Around text objects include surrounding text. Try `aw` for a word with adjacent whitespace, `a"` for a string with its quotes, and `a(` for a pair with its parentheses.
- [x] `u` fires undo (should it just fire cmd z?)
- [x] `ctrl r` fires redo

## 4. See the range before editing

- [x] `v` enters characterwise Visual mode. Motions such as `w` extend the selection, and `Esc` returns to Normal.
- [x] Pressing `v` again returns to Normal at the active end of the selection.
- [x] `d` and `x` delete the selection and return to Normal.
- [x] `c` deletes the selection and enters Insert.
- [x] `iw`, `i"`, `i'`, and `` i` `` expand the selection. Inside `"hello"`, try `vi"` to select `hello`, then `i"` again to include both quotes.
- [ ] `y` yanks the selection.
- [ ] A host word selection, such as a double-clicked word, can become a Visual selection that `w` extends. Revisit mouse behavior with this slice.

## 5. Navigate longer fields

- [ ] `gg` and `G` jump to the first and last lines. Use Vim's counted forms `{number}gg` or `{number}G` to jump to a specific line.
- [ ] `Ctrl-d` and `Ctrl-u` move down and up by half a screen in a scrollable field.

**Beta tryout:** Give someone a few lines of their own text. Ask them to replace a word, trim a line, duplicate another line, and change a quoted phrase. Watch where they have to abandon Vim to finish the edit. Use that to reorder the remaining boxes.
