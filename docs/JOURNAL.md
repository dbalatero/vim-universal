# Planning journal

## 2026-12-29 — Track multiline Slack selection offsets separately

Filed [VIM-49](https://linear.app/vim-universal/issue/VIM-49) in the backlog.
After Shift-Return and text insertion, Slack reported caret offset 17 for
18 UTF-16 units of text. The ticket covers translating selection offsets in
Swift. Native newline delivery remains part of the linewise put work.

## 2026-12-14 — Reconcile Milestone 2 after the Slack fixes

Marked VIM-43, VIM-44, VIM-28 and VIM-31 Done in Linear. VIM-40 remains
in Todo for bounded recovery. This was a planning update. The pending-command
click behavior and tap interruption cleanup in VIM-28 remain unfinished.
VIM-32 still calls for independent verification of Visual delete followed by undo.

## 2026-11-24 — Reconcile Milestone 2 with the live editing loop

Closed the fixture, AX snapshot and verified caret-move tickets (VIM-24,
VIM-25 and VIM-27). The live statusline supersedes the visible fake-field
demo in VIM-33. VIM-28 now records the shipped session tap and tracks the
remaining shortcut, deferred-input and interruption work. Same-field text
changes before caret dispatch have a separate follow-up in
[VIM-46](https://linear.app/vim-universal/issue/VIM-46).

## 2026-11-24 — Follow the focused field when it moves

The statusline reads the field’s visible bounds when it first appears.
Follow-up: keep it aligned as the host window moves or resizes and as the
field scrolls. Verify in a nested scroll area with Normal mode active:
without another keystroke, the panel should follow the field, hide when it
scrolls fully out of view, and reappear when it returns.

## 2026-11-17 — Defer direction-aware selection entry

Narrowed [VIM-36](https://linear.app/vim-universal/issue/VIM-36) at the user's
request: use a nonempty selection's exclusive end as the insertion-caret origin,
then apply grapheme-safe Normal entry without crossing the line start. Selection
direction is not needed for this slice; nonempty ranges and invalid grapheme
positions still need tests. Reused [VIM-29](https://linear.app/vim-universal/issue/VIM-29)
as the existing enhancement ticket for direction-aware Visual adoption and
collapse, and clarified the boundary there rather than creating a duplicate.
Updated the state-machine policy. This is planning, not completed implementation.

## 2026-11-17 — Allow Normal entry with unknown composition

Updated [VIM-36](https://linear.app/vim-universal/issue/VIM-36) and the state-machine
policy at the user's request. Known active composition blocks entry and passes
Escape to the host. Inactive or unknown composition permits entry, subject to
field eligibility and caret verification. Unknown remains a distinct fact so
native testing can inform a later policy change. Tests must cover all three
states. This records a planning decision, not implemented mode-entry behavior.

## 2026-11-16 — Track slow direnv reloads separately

Created [VIM-45](https://linear.app/vim-universal/issue/VIM-45) to move
Bazel-backed Rust editor setup out of shell activation into an explicit command
and remove Bazel-file watches from `.envrc`. The local setup log showed a
15-second setup build, followed by project generation waiting for another Bazel
command and rebuilding tools. Acceptance includes metadata refresh documentation,
editor verification, and warm reload timing. Related to VIM-5 and VIM-9; this is
backlog planning, with no tooling changes implemented.

## 2026-11-16 — Verify the narrowed VIM-35 implementation

Completed local verification of the one-command Rust session. Invalid planning
context and mismatched/unavailable caret readback now report failure and retire.
Insert input passes through; busy Normal input is consumed with SessionBusy and
is not retained. Idle non-Shift modifiers clear the prefix and report unsupported
input. Mode entry (including the user's preferred jk gesture), queueing and
native shortcut behavior remain follow-up work.

Added session-level coverage for no/insufficient matches, wrong-session and
wrong-operation replies, duplicate successful replies during subsequent work,
retirement during acquisition, cancellation and counted Unicode finds in both
directions. A small fake field executes requests and reports its own modeled
selection; expected UTF-16 offsets are asserted independently. This does not
qualify native macOS editing or delivery.

All 74 Cargo tests pass. Strict Clippy and formatting pass; the macOS app builds,
and all 12 Bazel test targets pass. Removed obsolete lint expectations and scoped
unused-code expectations to pending ABI integration/reserved Defer behavior.
No remaining todo!() paths were found in the core sources.

The user owns commits, branches and stack submission. This entry records local
implementation and validation, not a PR merge or Linear status change. The next
step is the requested comprehensive code walkthrough and lightweight review quiz,
then a fresh ticket with its own explicit scope.

## 2026-11-15 — Split the session work into explicit ticket boundaries

The user approved narrowing [VIM-35](https://linear.app/vim-universal/issue/VIM-35)
to an already-Normal, one-command-at-a-time fake-adapter find. Existing parser,
request/reply, verification, refusal, read-failure and target-loss retirement work
is retained. Remaining closure work must eliminate reachable panic placeholders
within the limited API contract. Invalid planning context and mismatched or
unavailable readback will conservatively report failure and retire; that policy
is approved but not implemented by this planning update. Unresolved dispatched
work is never assumed complete.

Created six Rust follow-ups in Milestone 2:

- [VIM-36](https://linear.app/vim-universal/issue/VIM-36): mode entry/exit.
- [VIM-37](https://linear.app/vim-universal/issue/VIM-37): explicit invalidation.
- [VIM-38](https://linear.app/vim-universal/issue/VIM-38): bounded Normal-key FIFO.
- [VIM-39](https://linear.app/vim-universal/issue/VIM-39): acknowledged host delivery.
- [VIM-40](https://linear.app/vim-universal/issue/VIM-40): bounded recovery/timeouts.
- [VIM-41](https://linear.app/vim-universal/issue/VIM-41): interrupts/shortcuts.

Narrowed VIM-26 and VIM-33 to the initial find ABI and fake Swift demonstration.
Created [VIM-42](https://linear.app/vim-universal/issue/VIM-42) for control/recovery
ABI extensions, [VIM-43](https://linear.app/vim-universal/issue/VIM-43) for deferred
input ownership over C, and [VIM-44](https://linear.app/vim-universal/issue/VIM-44)
for the extended Swift mode/queue simulation. These follow-ups do not block the
minimal ABI/demo. VIM-28 now requires VIM-42/VIM-43 as well as VIM-27. Aligned
VIM-27's fixture preconditions, VIM-29's activation reference and VIM-32's
integration responsibilities with the split.

Existing statuses, milestones and completed tickets were preserved; new tickets
are Backlog in Milestone 2. VIM-35 stays In Progress. Ticket descriptions,
milestone assignments and dependency edges were read back after publication.
Numbered titles suggest stages; manual list ranking was not changed or verified.
This update changes planning and documentation only, not production code, Git
branches, commits or PRs. Continue user-authored work in small PRs and explain
each slice's behavior before its implementation.

## 2026-11-11 — Save the session API handoff and align Linear

Recorded the reviewed API-call diagram for `3feix`: named synchronous Rust
handlers, `KeyResponse` and `SessionUpdate`, ordered `Vec<Effect>`, adapter-owned
deferred input, and delivery acknowledgements. Input IDs are adapter-assigned
per-session `u64` counters, replacing the briefly considered UUID representation;
operation IDs are separate Rust-assigned `u64` counters. All references retain
session identity. First-slice caret acceptance requires a finished attempt,
full unchanged-text readback and the expected selection with valid identity and
coverage. The effect reply distinguishes refusal, finished readback and
unresolved work; finishing does not itself mean success.

Aligned VIM-35 and downstream VIM-26/27/28/33 descriptions with those decisions,
removing obsolete pending-display and optional-token wording. VIM-29 already
records selection-aware Visual activation. Statuses, milestones and dependencies
are unchanged. Preserved VIM-28's existing Tab/Shift-Tab host-navigation exception.
Added a resume note to the design doc: user-authored Rust types are the next
proposed step; exact recovery, delivery and caret-normalization details remain
explicitly open. No production code was written. Documentation is saved locally
but these updates have not been committed or published.

## 2026-11-11 — Set first-slice session policies

Consolidated the VIM-35 design discussion in
[VIM_STATE_MACHINE.md](VIM_STATE_MACHINE.md). Pending input clears at parser
completion; counts saturate at a named `999_999_999` limit and display their
effective value. Escape stays in FIFO order; Ctrl-C interrupts queued and
undispatched work while dispatched effects still require reconciliation.
No-match and unsupported commands continue queued input; unsupported outcomes
are silent in the UI. Confirmed platform refusal provisionally clears the queue.

Initial limits are 64 queued keys and one second per outstanding request.
Overflow/timeout recovery requires finished outstanding work and fresh usable
field state before resuming; otherwise retire. Native input remains with the
adapter, identified by opaque tokens; Rust requests ordered delivery with
acknowledgements. VIM-35 uses fake input/replies, not a native replay mechanism.

Blur, field switches and initially all left-clicks exit/reset the session.
Command shortcuts provisionally do the same and pass through. Composition must
be explicitly inactive before entering Normal. Same-field mouse semantics are
deferred. VIM-29 retains selection-aware Visual activation; VIM-35 remains
Insert/Normal. Exact receipt evidence, recovery bounds, deferred-input lifecycle
and first-slice caret normalization remain protocol details to resolve.

This records agreed and provisional design only. No production code, ticket
status or dependency changes were made.

## 2026-11-11 — Adopt native selections when activating Visual mode

Updated [VIM-29](https://linear.app/vim-universal/issue/VIM-29) so the entry
gesture activates Vim on the current field: an empty selection enters Normal;
a nonempty selection enters characterwise Visual without changing the highlighted
text. Escape from Visual collapses to its active endpoint, with the resulting
caret verified before committing Normal entry. Rust adopts adapter-reported
direction when available; the unknown-direction fallback remains to be settled.
Acceptance covers adoption, directed finds and grapheme-safe range conversion.

VIM-35's Insert/Normal first slice, ticket statuses, milestone and dependencies
are unchanged. This is a planning update, not implementation.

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

## 2026-11-16 — VIM-45 automatic Rust editor refresh

Revised VIM-45 with the user: retain automatic refresh and Bazel-file watches,
using a content hash to skip unchanged setup instead of requiring manual refresh.
Changed inputs may still wait for Bazel. `just editor-setup` forces regeneration.

Implemented shared Python input discovery, SHA-256 caching, output existence
checks, serialized setup, and success-only cache publication. Directory watches
include new/deleted build definitions while excluding generated directories.
Seven focused tests pass, covering cache hits, force, input changes, missing outputs,
failed setup, and inputs changing during generation. Real forced setup succeeded.
Warm `direnv reload` followed by `direnv export bash` took 0.48 seconds locally;
the cached script took 29–32 ms. Bash syntax and diff whitespace checks pass.
Live editor navigation/diagnostics after adding a source file remain unverified.
