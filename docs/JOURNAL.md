# Planning journal

## 2026-11-11 — Separate motion search from ABI planning

Scoped [VIM-23](https://linear.app/vim-universal/issue/VIM-23) to pure Rust
character-find planning and regression tests. Created
[VIM-33](https://linear.app/vim-universal/issue/VIM-33) for the request/result ABI
and Swift sample. Rust owns mode/origin policy and returns a proposed selection
change; the internal position search is not itself the exported contract.
VIM-33 depends on VIM-23 and VIM-22, and replaces VIM-23 as the direct motion
dependency of VIM-27. Existing statuses were preserved. These are planning
changes, not claims that the ABI or host application work is implemented.

The Rust search uses ICU4X grapheme boundaries on borrowed UTF-16, printable-ASCII
targets and positive occurrence counts. Precomposed-accent matching remains a
documented future decision. No-match results propose no destination; they do not
describe an observed host selection change.

The connector cannot change manual list rank; the M2.03b prefix records the
intended placement, but manual view ordering has not been changed or verified.

## 2026-11-09 — UTF-16 snapshot contract

Updated [VIM-21](https://linear.app/vim-universal/issue/VIM-21) after design
discussion: use UTF-16 text and selection start/length throughout the initial
snapshot and motion work. A zero-length selection represents a caret. The first
export validates and returns the selection unchanged; it does not acquire host
state or execute motions. Added field comments, encoding/bounds checks and the
borrowed-memory contract. This is a planning change, not implementation.

The choice keeps text and selection in one coordinate system. The research
supports separating planning from host execution but does not mandate this ABI:
[editing interface proposal](https://github.com/dbalatero/vim-experiments/blob/2e821e3956e98be0e26ccf2d9b42f874bd8ee03e/research/EDITING_PORT.md),
[prototype evidence](https://github.com/dbalatero/vim-experiments/blob/2e821e3956e98be0e26ccf2d9b42f874bd8ee03e/research/PROTOTYPE_SLICE.md).
Selection direction, rich-position mapping and session/freshness contracts remain
separate concerns.

Reviewed the workspace tickets and aligned all twelve M2 descriptions (VIM-21
through VIM-32). Swift passes UInt16 storage and a full selection; Rust motion
planning uses UTF-16 text and offsets; queued Select effects carry selection
start/length. Acquisition, fixture witnesses, Visual mode, deletion, undo and
integration checks now state the same units. Validation results remain distinct
from motion plans and execution outcomes. Existing nonempty selections remain
valid observations; mode-entry behavior is a separate policy to define and test.
Completed M1 greeting tickets retain their historical UTF-8 API contract.

Named the observation a field snapshot because it includes text and selection:
`VUFieldSnapshot` at the C boundary, and `FieldSnapshot` in `field_snapshot.rs`
for ordinary Rust validation. Updated the affected ticket examples accordingly.
