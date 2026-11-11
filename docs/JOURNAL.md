# Planning journal

## 2026-11-11 — Serialize sessions and separate input deferral

Recorded an actor-style session without requiring an async runtime: one owner,
synchronous event handling, asynchronous adapter work and a bounded key FIFO.
Replies/invalidation must progress while keys wait. Rust queue tests belong to
VIM-35, ABI serialization to VIM-26, and native-input deferral/ordering to VIM-28.
An opaque deferred-event token is a candidate contract, not a chosen API or a
claim that replay preserves typing/IME behavior. Failure, timeout, cancellation
and overflow UX remain open; buffered keys must not move to another field.

Reopened pending-display timing in the design and VIM-35/VIM-33: completed
syntax may clear immediately or remain visible during execution. Parser
completion stays separate from edit acceptance either way. These are planning
updates only; no state-machine or adapter implementation was added.

## 2026-11-11 — Separate observations from command acceptance

Added [VIM_STATE_MACHINE.md](VIM_STATE_MACHINE.md) as a compact design map for
VIM-35: modes, pending syntax, command memory, execution and field-session
validity are separate dimensions. Broader Vim behavior is reference scope, not
an instruction to implement every mode in the first slice.

Agreed that Rust defines expected outcomes, compares reported observations and
commits associated Vim state. Swift selects platform APIs, executes semantic
requests and reports observed text/selection plus limits and failures. Rust does
not own app/API routing; the adapter does not decide Vim command acceptance.
Readback is not an atomic transaction, and uncertain/partial changes cannot be
treated as confirmed no-effect or safely replayed. Exact reply types, evidence
requirements and busy-session policy remain open. This records design only.

Added a counted-find sequence diagram with accepted, refused and uncertain
branches. Updated VIM-35, VIM-26 and VIM-33 to reference the design and explicitly
test Rust-owned comparison/acceptance rather than trusting adapter success flags.
The document is a local draft until committed and published; ticket status and
dependencies are unchanged.

## 2026-11-11 — Put key interpretation and UI state in Rust

Revised the earlier VIM-33 split after design discussion. Swift forwards neutral
keys and platform facts; Rust owns modes, counts, command buffering, selection
policy and sequencing. Each input returns an immediate pass/consume decision and
post-input UI state separately from platform effects. `3` and then `f` display
`3` and `3f` without reading the field; the target completes the sequence, clears
pending display and requests a snapshot. Completion of that request can produce
a selection effect. All replies are correlated to their session and operation.
Platform adapters perform requests and report results; Rust does not call Swift
directly or accept pre-parsed Vim motion commands from it.

Created [VIM-35](https://linear.app/vim-universal/issue/VIM-35) for the pure Rust
session and fake-reply tests. Moved [VIM-26](https://linear.app/vim-universal/issue/VIM-26)
to M2.03b for the C ABI/effect round trip; it now depends on VIM-35.
[VIM-33](https://linear.app/vim-universal/issue/VIM-33) is M2.03c: synthetic key
input, fake effects and Rust-provided mode/pending-input display in Swift, after
VIM-26. VIM-24/VIM-25 remain an independent fixture/acquisition branch. VIM-27
joins that branch with the session protocol; VIM-28 connects native keys rather
than implementing a second command parser. VIM-29 and VIM-32 now explicitly
extend and verify Rust-owned UI state. Existing statuses and completed work were
preserved. Nonempty-selection, unsupported-key and busy-session policies remain
explicit design/test decisions in VIM-35, not assumed implementation.

Created [VIM-34](https://linear.app/vim-universal/issue/VIM-34), M2.13, as the P2
(Medium) end-of-milestone search-memory cleanup: early return for forward search,
two passes for backward search and O(1) extra search memory. Scheduling it last
does not create a false technical dependency on VIM-32.

These are planning updates, not implementation. Titles and dependency edges
record the recommended sequence; the MCP cannot change manual list rank, and no
computer interaction was used to reorder issues. The platform split is also
recorded in AGENTS.md. The portable-core/effect separation is consistent with the
[editing-port research](https://github.com/dbalatero/vim-experiments/blob/2e821e3956e98be0e26ccf2d9b42f874bd8ee03e/research/EDITING_PORT.md);
additional operating-system adapters remain future work.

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
