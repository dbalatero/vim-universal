# Vim state machine

Design map for [VIM-35](https://linear.app/vim-universal/issue/VIM-35).
The character-find planner exists; the session does not yet. This structure is proposed;
the Vim behaviors cited are the compatibility reference, not implemented features.
This maps state families and transitions, not every command or configurable mapping.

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
The UI may show unfinished syntax or retain the executing command. Clear timing
is a product decision still open; clearing the display does not confirm an edit.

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

## Pending syntax

Use a small parser with explicit context, rather than a separate mode for every
prefix. Preserve the typed prefix for display and parsed fields for meaning.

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
layout and multiple ranges. Do not force these into today's zero-length caret.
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
| `e` | Clear or retain `3fe` (TBD) | Finish command; request snapshot |
| Matching snapshot reply | Execution display (TBD) | Find third `e`; request caret change, or no change |
| Matching effect result | Clear when command finishes | Reconcile session using reported outcome |
| Escape while `3f` is pending | Empty | Cancel prefix; no find executes |

`F` changes search direction. Search remains within the logical line, starts
strictly beyond the origin and returns UTF-16 offsets at grapheme boundaries.
VIM-23 currently accepts printable ASCII targets: decomposed `e` + accent can
match `e`; precomposed `é` does not. This is a project limitation.

An immediately complete command such as future `w` has no unfinished syntax.
Insert-mode ordinary typing passes through. Escape/i transitions, unsupported
keys, count overflow and nonempty-selection entry require explicit Rust policy.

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

### API flow: counted character find

Arrows from Rust are returned state or drained effects, not callbacks into Swift.
Names describe the protocol; exact C declarations are deferred to VIM-26.

```mermaid
sequenceDiagram
    participant A as Platform adapter
    participant R as Rust session
    participant H as Host field
    Note over A,R: Eligible Normal session; replies carry session/operation IDs
    A->>R: Key('3'), then Key('f')
    R-->>A: Consume keys; UI pending: "3", then "3f"; no effects
    A->>R: Key('e')
    R-->>A: Consume key; execution UI state; ReadSnapshot
    A->>H: Acquire text and selection
    H-->>A: Observed state
    A->>R: Snapshot reply with identity and coverage
    R->>R: Validate snapshot and plan find
    alt No match or unusable snapshot
        R-->>A: No edit; UI state / reason
    else Destination found
        R->>R: Retain expected selection and staged state
        R-->>A: SetSelection request
        A->>H: Revalidate target; attempt edit; read back
        H-->>A: Observations or failure
        A->>R: Report observations, limits and attempt outcome
        R->>R: Check identity, evidence and expected result
        alt Sufficient evidence matches expectation
            R->>R: Accept outcome; commit associated Vim state
            R-->>A: Updated UI state
        else Confirmed refusal before any change
            R->>R: Discard staged change
            R-->>A: Updated UI state / reason
        else Mismatch, partial change or insufficient evidence
            R->>R: Do not commit or replay the edit
            R-->>A: Request fresh state, or retire invalid session
        end
    end
```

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

- Keep one dependent operation in flight and a bounded FIFO of neutral keys.
- While busy, queue keys but continue processing replies and invalidations.
  Putting the awaited reply behind blocked keys would deadlock progress.
- After resolving an operation, process queued keys in order until another
  operation must be awaited. Reinterpret them using the resulting mode.
- Never deliver queued input to a new field after focus/session invalidation.
  Overflow, timeout, cancellation and failure recovery need explicit policies.

Rust command buffering is not native-event replay. For future `cehello`, `hello`
may become Insert input after deletion succeeds, but swallowed events can no
longer pass through naturally. The adapter must deliver them using a qualified
mechanism. Later live input must not overtake earlier deferred input.

One candidate contract is `PassThrough / Consume / Defer(token)`: the adapter
retains native input, while Rust stores only a neutral key and an opaque token.
Token lifetime, ordered delivery, acknowledgement and failure handling are not
settled. Replaying key events is not assumed safe for IME/dead-key composition.

VIM-35 tests the queue with fake input/replies; VIM-26 serializes access across the
ABI. Native deferral belongs to VIM-28's adapter qualification, starting with
ordinary keys. Fake-backend success does not establish native typing fidelity.

Before implementing VIM-35, settle:

- Queue size/time limits and treatment of Escape, failures and overflow.
- Whether the UI retains a complete command while its effects are pending.
- Which mode/command-memory changes are provisional until an edit is confirmed?
- What evidence does each operation require, and how do replies represent it?
- How does entering Normal handle a nonempty selection and grapheme position?
- What facts invalidate the session, and what state survives reconciliation?

## Implementation order

1. VIM-35: pure Rust session, minimal parser and fake replies; keep f/F planners.
2. VIM-26: transport those inputs, UI states, effects and replies through C.
3. VIM-33: Swift renders state and exercises the protocol with a fake field.
4. VIM-27/28: real field effects and input capture use the same protocol.
5. VIM-29 onward: add Visual, then edit/history commands without a second parser.

Broader modes, operators, mappings, registers and repeat are extension points,
not requirements to implement in VIM-35. Linear owns the live work order.
