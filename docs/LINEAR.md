# Linear ticket guidance

User preferences, 2026-10-30: small units of work, concise descriptions and clear
acceptance. The user is learning Rust, Swift and Bazel and writes production code.

## Size and wording

- Give each ticket one observable outcome. Split different languages and separate
  setup, a first working target, integration and editor support.
- Aim for 50–120 words: one outcome sentence, then 2–4 acceptance checks.
  This is a guide, not a reason to omit an essential constraint.
- Use a concrete verb in the title. Say what runs, appears or changes.
- Make acceptance testable: name a command, target or visible result. Avoid
  “fully configured,” “production ready,” or “understands the system.”
- Keep implementation background and research in linked documentation. Add
  at most one short implementation note when needed.
- Do not repeat project-wide exclusions or learning requirements in every ticket.

## Project and milestone descriptions

- Name a project for its deliverable, such as “Milestone 1 — Rust–Swift hello
  world”; the workspace is Vim Universal.
- Describe purpose, broad scope and the finish line. Aim for 80–150 words for a
  project and 30–80 for a milestone; shorter is fine when clear.
- Do not copy ticket lists, execution order, acceptance checklists, current
  progress, completed items or “next ticket” into these descriptions.
- Tickets, their statuses and dependencies own that information. Maintain real
  issue-list order instead of a second backlog written into the overview.
- Update descriptions when scope changes, not whenever a ticket progresses.
  Put detailed technical decisions in linked documentation when needed.

## Ticket scope and order

- Put tickets in a recommended learning order. Use zero-padded step prefixes
  such as M1.02, M1.03 when an explicit order is needed.
- Record actual blocking dependencies; do not serialize independent work merely
  to force visual order. Numbered titles alone do not set Linear’s list order.
- Verify ordering in the actual requested view. Do not assume title sorting is
  available. Linear documents manual ordering; its connector exposes no rank or
  display-sort mutation. Use supported UI controls when available, then verify
  persistence. If blocked, state that actual list ordering remains unresolved.
- Read existing issues before editing. Preserve completed work, user changes,
  statuses and checked acceptance. Reuse relevant issue IDs when splitting.
- Verify descriptions, milestone assignments and dependencies after publication.
  Record planning updates in the journal; do not report them as implementation.
- These tickets guide user-authored work; they do not authorize AI to implement it.

## Example

**Create the Bazel workspace and first BUILD target**

Make one language-independent target build.

- [ ] Add MODULE.bazel and a root BUILD.bazel with a small filegroup.
- [ ] The documented query and build commands succeed.
- [ ] Ignore generated output and record the commands in README.

Rust and Swift rules belong in subsequent tickets.

For UI ordering, see [Linear display options](https://linear.app/docs/display-options)
and [reordering selected issues](https://linear.app/docs/select-issues).
