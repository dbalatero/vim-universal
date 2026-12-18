# Vim state machine

Design map for the Rust session and its incremental follow-ups, starting with
[VIM-35](https://linear.app/vim-universal/issue/VIM-35). The parser and basic
snapshot/caret request-reply path exist and have Rust tests. Broader behaviors
below remain design targets; their presence here is not evidence of implementation.
This maps state families and transitions, not every command or configurable mapping.

## Resume here

On 2026-11-15, VIM-35 was narrowed to an already-Normal, one-command-at-a-time
fake-adapter find. Counts, f/F, pending display, correlated snapshot/caret replies,
verified completion, refusal, acquisition failure and target-loss retirement are
implemented. As of 2026-11-16, invalid planning context and mismatched/unavailable
caret readback report failure and retire. There are no remaining todo!() paths in
the core sources. All 74 Rust tests, strict Clippy, formatting, the macOS build
and all 12 Bazel test targets passed. This records local verification, not PR
merge or Linear completion.

The implemented input boundary passes all Insert input through, including Escape
and the user's preferred future jk entry gesture. Normal input while busy is
consumed with SessionBusy; it is not queued, retained or replayed. While idle,
Ctrl/Alt/Meta input clears pending syntax and reports UnsupportedModifiedInput;
Shift is allowed with the adapter-translated character. These temporary policies
are for the synthetic harness, not native capture qualification. Ordinary
construction remains Insert; tests explicitly arrange Normal. Mode entry is
VIM-36, queueing VIM-38 and shortcut policies VIM-41.

Unresolved work remains suspended; retirement cannot establish that dispatched
work stopped. Automatic reconciliation and timeout bounds remain VIM-40. Snapshot
and readback payloads in this slice mean full validated field observations; they
do not support partial coverage or prove atomicity. Native adapters must preserve
the target identity/coverage contract before using this protocol.

The user writes production code and wants small stacked PRs, with the behavior
explained before adding types or methods. Do not create branches, commits or
worktrees without explicit instructions. The latest slice completes validation
of the narrowed VIM-35 contract. Finish documentation and stack review, then give
the requested comprehensive walkthrough and lightweight one-question-at-a-time
quiz before starting another ticket. Linear owns status, dependencies and work order.

## Scope after the ticket split

- VIM-35: one-command find and conservative failure handling.
- VIM-36: Insert/Normal entry and exit; VIM-37: explicit invalidation.
- VIM-38: bounded Normal-key FIFO; VIM-39: deferred host-input delivery receipts.
- VIM-40: bounded reconciliation/timeouts; VIM-41: interrupts and shortcuts.
- VIM-26 / VIM-33: minimal C ABI and Swift fake-field demonstration, independent
  of the queue and automatic recovery follow-ups.
- VIM-42 / VIM-43: session-control and deferred-input ABI extensions;
  VIM-44: extended Swift mode/queue simulation.

The longer sequences and policies below describe these combined tickets, not the
acceptance scope of VIM-35 alone. In particular, the 3feix diagram needs VIM-39,
VIM-42/VIM-43 and VIM-44. Full observation coverage and target identity remain
requirements for accepting edits in every slice.

## Keep these states separate

| State | Answers | Examples |
| --- | --- | --- |
| Mode | How are keys interpreted? | Normal, Insert, Visual |
| Pending command | What input is still missing? | `3`, `3f`, `d`, `"a2d` |
| Command memory | What survives a completed command? | Last find/search, registers, last change, macro recording |
| Execution | What platform work is outstanding? | Waiting for snapshot, waiting for edit result |
| Session | Does this state still belong to the same field? | Identity, active/retired, observed context |

`Normal + AwaitFindTarget` is different from `Normal + WaitingForSnapshot`.
The former needs another key; the latter has a complete command awaiting data.
The pending-input display clears as soon as syntax is complete. Execution is
tracked separately; clearing the display does not confirm an edit.

## Mode families

| Mode/context | Common entry | Common exit | Scope here |
| --- | --- | --- | --- |
| Normal | Escape from Insert | `i`, `v`, `R`, `:`, etc. | First slice |
| Insert | `i/a/I/A/o/O`, successful change | Escape → Normal | Host typing in first slice; only `i` entry initially |
| Visual: character / line / block | `v` / `V` / Ctrl-V | Escape; operator; change → Insert | Characterwise in VIM-29; others later |
| Select: character / line / block | `gh/gH/gCtrl-H`, configured selection gestures | Typed text replaces selection → Insert; Escape | Later |
| Replace / Virtual Replace | `R` / `gR` | Escape → Normal | Later |
| Command-line | `:`, `/`, `?`; operator filter forms | Enter executes; cancellation restores context | Later |
| Operator-pending | `d`, `c`, `y`, etc. | Motion/text object completes; Escape cancels | Later; parser context below |
| Temporary Normal / Visual / Select | Insert Ctrl-O, then optional selection | Completed temporary command/selection → Insert | Later; retain return context |
| Ex, terminal input, prompts | Editor-specific workflows | Workflow-specific | Outside current product scope |

Vim's [mode overview](https://neovim.io/doc/user/intro/#vim-modes) names the mode
families; [Insert](https://neovim.io/doc/user/insert/),
[Visual/Select](https://neovim.io/doc/user/visual/) and
[command-line](https://neovim.io/doc/user/cmdline/) docs define their details.
For our project, ordinary Insert text belongs to the host/IME. A native selected
range does not by itself mean Rust is in Visual or Select mode.

In VIM-29, the entry gesture will activate Vim on the current field: no selection
enters Normal; an existing selection is adopted as characterwise Visual without
changing the highlighted text. Escape from Visual collapses to its active
endpoint and enters Normal after verification. This is an explicit activation
policy, not an automatic inference from every observed native selection.
VIM-36 owns initial Insert/Normal activation; VIM-35 assumes Normal in its fake
harness. Selection-aware Visual activation remains deferred to VIM-29.

## Pending syntax

Use a small parser with explicit context, rather than a separate mode for every
prefix. Retain parsed fields and enough bounded syntax to render pending input.
For first-slice counts, display the effective count, including saturation at the
configured maximum, rather than retaining an unbounded string of typed digits.

| Context / waiting for | Example | Next input does |
| --- | --- | --- |
| Count digits | `3`, `20` | Extends count or starts a command; initial `0` is itself a motion |
| Find target | `3f`, `F`, later `t/T` | Completes a character-find motion |
| Register name | `"` | Sets the register for the following command |
| Operator's motion or text object | `d`, `2d3`, `ci` | Supplies the operated range |
| Command suffix | `g`, `z`, Ctrl-W, `[` | Selects a command in that family |
| Character/name argument | `r`, `m`, `'`, `` ` ``, `q`, `@` | Supplies replacement, mark or register name |
| Command-line text | `/foo`, `:...` | Edits the prompt or submits/cancels it |

These contexts compose: `dfe` uses the same find parser as `fe`, but its result
feeds an operator. `2d3w` multiplies operator and motion counts; `dd` supplies a
linewise range. `i` is Insert entry in Normal but begins an inner text object
after an operator. See [motions/operators](https://neovim.io/doc/user/motion/#operator)
and [delete/change syntax](https://neovim.io/doc/user/change/).

```text
Ready → Prefix/count → AwaitArgument → Complete command → Ready
  └───────────────→ OperatorPending → motion/text object ──┘
Any unfinished command ── Escape ──→ Ready
```

This is a parser sketch, not the execution loop. Keep the mode/context while
waiting: `fi` means find `i`, not enter Insert. The same motion moves a Normal
caret, extends Visual's active endpoint or supplies an operator's range.

Mapping-prefix ambiguity is a separate input stage with timeout/remapping rules;
do not give a built-in `f` target the timeout of a user mapping. Macro playback
feeds the parser; recording observes input. Neither replaces the current mode.
These are later layers. See [mappings](https://neovim.io/doc/user/map/) and
[recording/repeat](https://neovim.io/doc/user/repeat/).

## Abstractions to grow toward

Names are design vocabulary, not committed Rust declarations.

| Piece | Responsibility | First implementation |
| --- | --- | --- |
| `KeyInput` | Neutral key, character/modifiers, input kind | Characters and Escape needed by the first commands |
| `Mode` | Persistent interpretation context | Insert / Normal |
| `PendingCommand` | Count, operator/register context, expected next input | Count + optional f/F target wait |
| `Command` | Complete semantic intent, with no host API details | Find character with direction and occurrence |
| `MotionResult` | Destination and, later, range semantics | Existing UTF-16 destination |
| `Session` | Own parser, mode, command memory and outstanding work | One field, correlated requests/replies |
| `UiState` | Renderable mode and unfinished input | `Normal`, `3f` |
| `Effect` / `Reply` | Requested platform work / reported result | Snapshot acquisition and selection change |

The adapter supplies keys, not `Command::FindCharacter`. That command exists
inside Rust. The parser produces it; the planner uses field data to resolve it.

Future operators need more than a destination: motion ranges have inclusive,
exclusive and linewise semantics. Visual state needs anchor, active endpoint and
selection shape; a sorted host range loses direction. Block selections may need
layout and multiple ranges. A single native range cannot describe these.
[Motion semantics](https://neovim.io/doc/user/motion/#inclusive),
[Visual shapes](https://neovim.io/doc/user/visual/#visual-block).

Keep last-find state (`;`/`,`), last-search state (`n`/`N`), last-change state
(`.`), registers and macro state distinct. They have different update/replay
rules. The host still owns undo history; reproducing a Vim command does not mean
replacing that history. [Find repeat](https://neovim.io/doc/user/motion/#;),
[change repeat](https://neovim.io/doc/user/repeat/#dot-repeat).

## First slice: counts and f/F

Assume an eligible Normal session and occurrence 3:

| Event | Pending display after event | Rust work |
| --- | --- | --- |
| `3` | `3` | Remember count; no field read |
| `f` | `3f` | Await target; no field read |
| `e` | Empty | Finish command; request snapshot |
| Matching snapshot reply | Empty | Find third `e`; request caret change, or no change |
| Matching effect result | Empty | Reconcile session using reported outcome |
| Escape while `3f` is pending | Empty | Cancel prefix; no find executes |

`F` changes search direction. Search remains within the logical line, starts
strictly beyond the origin and returns UTF-16 offsets at grapheme boundaries.
VIM-23 currently accepts printable ASCII targets: decomposed `e` + accent can
match `e`; precomposed `é` does not. This is a project limitation.

An immediately complete command such as future `w` has no unfinished syntax.
Insert-mode ordinary typing passes through unless it has already been deferred;
deferred input must use the ordered delivery protocol below.

### Agreed input policies

These are design decisions across the split session tickets; not all are
implemented. See the scope and resume notes above.

- Counts saturate at a named constant, initially `999_999_999`, matching
  [Neovim's count parser](https://github.com/neovim/neovim/blob/master/src/nvim/normal.c).
  Further digits remain part of the same count. Display the effective number:
  an oversized prefix followed by `f` displays `999999999f`. There is no
  count-overflow error or unbounded raw-prefix history.
- Unsupported commands consume their input, clear the unfinished prefix and
  return an unsupported outcome without a UI error, snapshot or edit. Continue
  queued input. Interpret input in parser context: `fw` is a supported find
  target, even though standalone `w` is outside the first slice.
- Escape remains in the key FIFO. When processed, it cancels unfinished syntax;
  it does not bypass earlier commands or cancel an executing find.
- Ctrl-C in Normal is a separate interrupt: bypass queued keys, discard queued
  input and unfinished syntax, prevent undispatched work, and reconcile any
  edit already dispatched. Stay in Normal for this case.
- Entry requires adapter-reported eligibility. If composition is known active,
  remain in Insert and let the host handle Escape. Inactive or unknown
  composition permits entry, subject to caret planning and verification.
  Preserve unknown as a distinct fact so the policy can be revisited if native
  testing reveals composition interference; missing composition information
  alone must not disable Normal entry.
- Provisionally, Command-modified shortcuts exit/reset Vim and pass through to
  the host. Other unsupported combinations are consumed silently in Normal;
  supported Vim control keys retain their explicit behavior. Ordinary Insert
  input and shortcuts belong to the host.
  VIM-28 already specifies Tab/Shift-Tab as host-navigation exceptions that
  release ownership and pass through; preserve that existing requirement.

Neovim is the default reference for ordinary Vim semantics. Native selection
adoption, host shortcut ownership and external-effect recovery require product
policies. Use its ordinary Insert-to-Normal caret behavior as the reference while
respecting the project's grapheme boundaries. The first slice still collapses
an existing selection on entry: use its exclusive range end as the insertion-caret
origin, then move back one grapheme without crossing the current line start.
At line start or in empty text, stay at the origin. Reject an origin inside a
grapheme. This VIM-36 policy does not require selection-direction metadata.
VIM-29 owns the later Visual-adoption behavior, active-endpoint preference, and
an explicit unknown-direction fallback for that behavior.

### Session invalidation

Keep each dispatched request bound to its original field and session through
completion. Before activating a fresh session for the same field, establish
that the old request has finished or can no longer change the field.

Blur or a change of field exits Vim and retires the session. Reset all session
state, including pending syntax, queued input and command memory; late replies
cannot revive it. Returning to the same field starts fresh in Insert.

For the first slice, any left-click also exits/resets Vim and passes through to
the host, even in the same field. This replaces the earlier idea of keeping
Normal mode after a same-field click. Mouse positioning, operator-plus-click
behavior and staying in Vim after clicking are deferred. VIM-37 tests generic
invalidation; VIM-28 wires native events. Retiring a session cannot undo a host
operation already dispatched, and old work must never be retargeted to a new
session.

## Execution is a separate state machine

Rust owns the expected outcome and acceptance checks. The adapter owns API
selection, execution and acquiring observations. The exact receipt types remain
to be designed; the responsibility split is agreed.

```text
Ready → AwaitSnapshot → AwaitEffectResult → Ready
          │                  │
          └─ invalidated ────┴─→ Retired / reconciliation
```

A search with no match returns directly from `AwaitSnapshot` to `Ready`. Receiving a key,
accepting a command and confirming its effect are different events. A request
must not update Rust's believed host selection as though it already happened.
Replies carry session/operation identity; a late reply cannot revive a retired
session. Cancellation cannot retract work already dispatched to the host.
These distinctions follow the
[editing-port research](https://github.com/dbalatero/vim-experiments/blob/2e821e3956e98be0e26ccf2d9b42f874bd8ee03e/research/EDITING_PORT.md).

### Who verifies what?

| Rust engine | Platform adapter (Swift on macOS) |
| --- | --- |
| Plan semantic operations and expected results | Choose a qualified implementation for the app/field |
| Compare observed text/selection with expectations | Execute requests and read back state |
| Accept, reject or reconcile the command | Report failures, coverage and observation limits |
| Commit the associated Vim-state transition | Retain platform objects and enforce target/freshness checks |

Rust knows nothing about AX, IMK or per-app API routing. It does need portable
facts: same target/session, snapshot coverage, unavailable operations and whether
an attempt may already have changed the host. Unsupported operations may be
refused; silently weakening an operation's meaning is not a fallback.

Examples:

- `fe`: expected caret `{start: 12, length: 0}`; compare with observed selection.
- Delete `[0, 6)` from `hello world`: expected text `world`; compare fresh text
  and the expected selection. Whole-field comparison is a reasonable first
  implementation for bounded plain-text fields.
- `ce`: stage the transition to Insert; commit it after accepting the deletion.
  Clearing the completed key prefix does not require waiting for that edit.

Request `DeleteRange` as one semantic operation. The adapter may select text,
establish native readiness and post Delete internally. Rust should not sequence
platform-specific intermediate steps or assume selection readback proves readiness.

### Session API and identity

Use named synchronous methods on the Rust session: `handle_input_key`,
`handle_snapshot_reply`, `handle_effect_reply`, `handle_timeout`, and
`invalidate`. Swift serializes access to the same session. A public all-purpose
event enum is not required.

`handle_input_key` returns `KeyResponse { disposition, update }`. Other handlers
return `SessionUpdate`, containing post-event UI state and `Vec<Effect>`.
Effects are ordered; a dependent request is emitted only after its prerequisite
has completed. Multiple effects can express retained-input cleanup followed by
new work. These are Rust design names, not C ABI declarations; VIM-26 defines
C-compatible representations and storage lifetimes instead of exposing `Vec`.

The adapter assigns `InputId(u64)` using a counter unique within the session.
Rust assigns separate `OperationId(u64)` counters to platform requests. Every request
and reply belongs to a session identity; reusing an input counter in a new
session must not make old references valid. A snapshot reply carries session ID,
operation ID and the existing field-snapshot payload. Stale, duplicate or
wrong-kind replies cannot advance the session.

`SetSelection` carries a UTF-16 start and length. A zero length places the
caret at the start. Rust retains the planning text and requested range until
the adapter replies. It accepts a finished change only when the session and
operation IDs, full text, selection start and selection length all match.
Selection outcomes distinguish `RefusedBeforeChange`, `Finished { readback }`
and `Unresolved`. Readback may be a full snapshot or an acquisition failure.
`Finished` describes completion, not semantic success; `Unresolved` cannot
establish that outstanding work has finished.

### API flow: counted find and deferred Insert input

Arrows from Rust are state and effects returned by each event-handler call, not
callbacks into Swift. Swift does not poll or await a Rust output queue.
Names describe the protocol; VIM-26 covers the minimal find ABI and VIM-42/VIM-43
cover the mode/control and delivery extensions.

```mermaid
sequenceDiagram
    participant A as Swift adapter
    participant R as Rust session
    participant H as Host field
    Note over A,R: Session S is already Normal; example input is 3feix
    A->>R: handle_input_key(1, '3')
    R-->>A: Consume; Normal, pending "3"; effects []
    A->>R: handle_input_key(2, 'f')
    R-->>A: Consume; Normal, pending "3f"; effects []
    A->>R: handle_input_key(3, 'e')
    R-->>A: Consume; pending empty; [ReadSnapshot(S, 10)]
    A->>H: Acquire text and selection asynchronously
    A->>R: handle_input_key(4, 'i')
    R-->>A: Defer; Normal; effects []
    A->>R: handle_input_key(5, 'x')
    R-->>A: Defer; Normal; effects []
    Note over A,R: Swift retains inputs 4 and 5; Rust queues their keys and IDs
    H-->>A: Snapshot
    A->>R: handle_snapshot_reply(S, 10, snapshot)
    R->>R: Validate, find third e, retain text and expected caret
    R-->>A: Normal; [SetSelection(S, 11, target, 0)]
    A->>H: Revalidate target, set selection, acquire full readback
    H-->>A: Attempt finished, with readback
    A->>R: handle_selection_change_reply(S, 11, Finished(readback))
    R->>R: Verify unchanged text and expected caret; accept
    R->>R: Drain i into Insert; x becomes deferred host input
    R-->>A: Insert; [DiscardInputs(S, [4]), DeliverInputs(S, 12, [5])]
    A->>A: Release retained input 4
    A->>H: Deliver retained input 5 using a qualified mechanism
    Note over A,R: Later input stays deferred until delivery is acknowledged
    H-->>A: Delivery outcome
    A->>R: handle_effect_reply(S, 12, delivery outcome)
    R-->>A: Insert; effects [] if delivered and queue empty
```

The diagram shows successful operations. `DiscardInputs` releases adapter-owned
input with no host delivery; `DeliverInputs` requests delivery and requires a
correlated outcome before dependent input proceeds. These effect names are a
sketch of the agreed token contract, not implemented APIs. Confirmed delivery
allows retained storage to be released; uncertain delivery is not blindly
replayed. Exact partial-delivery receipts remain part of native qualification.

Other paths use the same handlers:

- No find match: finish without a selection effect and drain queued input.
- Refused before change: clear queued input, return discard effects and report
  the failure; do not claim movement occurred.
- Finished with mismatch or unavailable readback: reconcile using fresh state;
  do not accept the requested selection or repeat the edit automatically.
- Unresolved attempt: suspend dependent work until completion is established;
  retire if bounded recovery cannot establish usable state.
- `handle_timeout(session_id, operation_id)`: clear queued input and enter the
  agreed recovery path. A timeout is not proof that a host edit stopped.
- `invalidate(reason)`: retire/reset the session, release queued retained input
  and prevent undispatched work. Already-dispatched work cannot be undone.

Reacquisition is a new read, not an edit retry. A stale reply cannot advance a
different session. Matching readback supports acceptance only within the
operation's evidence contract; it does not establish causality or atomicity.

An API success code is not proof that the requested edit happened. Matching a
text slice is also insufficient if its location, coverage or field identity is
unknown. Text and selection may be acquired separately; readback is evidence,
not an atomic transaction or proof that no external edit intervened. Rich fields
may require stronger evidence than plain-text equality to preserve their meaning.

Rust may accept a verified result, discard a confirmed no-effect operation, or
remain uncertain and reacquire state. Partial changes must not be called
"not applied". Never automatically replay an operation that may have applied.
Here, **commit** means accepting the outcome and updating Rust's state; it does
not commit a host transaction, guarantee undo grouping or provide rollback.

### Sequential processing and buffered keys

Start with an actor-style session: one owner calls a synchronous event handler,
which updates state and emits effects. No actor framework, Tokio or Rust threads
are required. The adapter executes effects asynchronously and submits replies.
Each synchronous handler call returns promptly with UI state, any newly available
effects and, for key input, its immediate disposition. An empty effect list means
there is no new work from that event, not necessarily that the session is idle.

- Keep one dependent operation in flight and a bounded FIFO of neutral keys.
- While busy, queue keys but continue processing replies and invalidations.
  Putting the awaited reply behind blocked keys would deadlock progress.
- After resolving an operation, process queued keys in order until another
  operation must be awaited. Reinterpret them using the resulting mode.
- Never deliver queued input to a new field after focus/session invalidation.

| Event | First-slice policy |
| --- | --- |
| Find has no match | Complete without movement; continue queued input and obtain a fresh snapshot for the next find. |
| Unsupported command | Silent editing no-op; clear its prefix and continue queued input. |
| Confirmed platform refusal before any change | Clear queued input and report the failure. This queue policy is provisional and separate from the reported outcome. |
| Queue overflow | Initial capacity: 64 neutral keys. On another key, clear queued input, stop command acceptance and report an explicit queue-full error; reconcile dispatched work. |
| Outstanding request timeout | Initial limit: 1 second per request, internally tunable after native testing. Clear queued input and enter recovery; never blindly retry an uncertain edit. |

Overflow/timeout recovery can resume automatically in Normal with an empty queue
only after outstanding work has finished and fresh state establishes that the
same field is usable. If the adapter cannot establish completion, keep execution
suspended and retire the session when recovery cannot establish a usable state.
A fresh snapshot alone does not make resumption safe if an older edit can still
finish afterward. Exact recovery bounds and input disposition while recovering
remain protocol details to settle. This timeout applies to platform requests,
not an unfinished built-in prefix waiting for another key.

Rust command buffering is not native-event replay. For `feihello`, `hello` may
arrive while the find is in flight and become Insert input after queued `i` is
processed. Swallowed events can no longer pass through naturally.

Use opaque input identifiers and delivery acknowledgements: the adapter retains
native input; Rust queues neutral keys plus identifiers. When deferred keys
become Insert text, Rust requests ordered delivery and waits for acknowledgement
before later input can overtake them. `PassThrough / Consume / Defer` refers to
the incoming input ID; exact Rust declarations and the ABI are not chosen. Token release,
partial-delivery evidence and failure receipts remain to be specified. Retired
session input must never be delivered into a new field. Native delivery requires
a qualified mechanism; event replay is not assumed safe for IME/dead-key input.

VIM-38/VIM-39 test the queue and delivery with fake input/replies; VIM-43
transports that protocol across the serialized C ABI. Native deferral belongs to VIM-28's adapter qualification, starting with
ordinary keys. Fake-backend success does not establish native typing fidelity.

### Details to resolve while shaping the protocol

- Exact Rust declarations for snapshot/selection receipts, identity and coverage.
  The first-slice evidence contract requires finished work, full unchanged text
  and the expected selection. Readback still does not establish causality or
  atomicity.
- Bounded recovery, input disposition during recovery, and outstanding host work
  across retirement/reactivation. Retirement itself cannot cancel a dispatched
  host effect or prove it has finished.
- Deferred-input token lifecycle, delivery acknowledgements and partial failure.
- First-slice Normal-entry selection fallback and caret/grapheme conversion.
- Staged mode changes associated with verified caret changes. Broader command
  memory and edit-command transitions remain later-ticket work.

The 64-key capacity, 1-second request timeout, refusal queue policy and shortcut
policy are initial choices. Keep outcome facts separate from policy so those
choices can change without redesigning platform observations. Basic session types
and fake-reply behavior exist; native delivery and mode entry remain follow-ups.

## Implementation stages

The minimal demonstration path is VIM-35 → VIM-26 → VIM-33. VIM-27 adds real
fixture effects without requiring native input capture or automatic recovery.

The Rust follow-ups VIM-36–VIM-41 add mode entry, invalidation, input ordering,
delivery and recovery. VIM-42/VIM-43 transport those controls; VIM-44 extends the
fake Swift demonstration. VIM-28 needs both ABI extensions before qualifying
native capture and deferred delivery. VIM-29 onward adds Visual and edit/history
commands through the same Rust-owned interpretation protocol.

These are scope boundaries, not a second task backlog. Linear owns dependencies
and live work order. Broader modes, operators, mappings, registers and repeat are
extension points, not requirements to implement in VIM-35.
