The goal of this project is to seamlessly embed a Vim mode in every input box of macOS.

# Git

- Never branch or commit for me

# Deep research

We've done a lot of deep research based on my prior work in this area. See @docs/RESEARCH.md for an overview when looking into research tasks.

# Creating Linear tickets

See: @docs/LINEAR.md for more guidance. Always use the Linear MCP.

# Running tests

- We use `cargo nextest run` to run the entire Rust suite

# Rust and platform responsibilities

- Rust owns Vim key interpretation, command buffering/counts, modes, selection policy and operation sequencing. Platform adapters forward neutral key inputs and platform facts, not pre-parsed Vim commands.
- Rust returns UI state (including mode and pending input), an immediate key pass/consume decision, and zero or more platform-neutral effects. Pending input describes an unfinished sequence, not keystroke history.
- Swift owns macOS event translation, text/selection acquisition, native UI rendering and effect execution. It reports snapshots/completions back to Rust with session/operation identity; it does not reconstruct Vim semantics or decide the next editing operation.
- Keep platform types and APIs outside the portable Rust engine. Test with a fake adapter so another operating system can implement the same narrow protocol later. Avoid speculative cross-platform infrastructure.
- Prefix-only input should not require a field snapshot. Rust requests acquisition when needed; platform work must not block input capture. Keep requested edits distinct from observed completion.

# Working on tasks with humans

When we're working together, I will often paste in a Linear ticket to start.

I want to work out the ticket with you, back and forth. Start by asking how I think the behavior should work and what I’m unsure about. Let’s walk through one concrete example, then build a short TODO list together from what we learn. Leave open questions on the list until we’ve talked them through.

Take one small step at a time. Give me room to propose an approach, explain unfamiliar Rust or Swift details directly, and help me test my understanding against the code. Keep implementation and verification separate. When we check something off, show the updated current-PR list and agree with me on the next step.

- I always want to implement the code
- I'd like tutorials on how to proceed, or some insights to chat through about how to accomplish the ticket
  - I'm new at Rust/Swift, so I particularly need help leveling up here.
- Ask me how much I know, and what I'm missing
- I mostly want to pair together and use you as a sounding board and a way to get unstuck
- My terminal is often about 35 lines high, 80 chars wide - try to keep things conversational within that size, so I can work in bite-sized pieces
- Once either of us indicates we're done with the ticket, quiz me on what we did.
- Maintain a concise, living TODO checklist for the current PR in the chat. Update it as we complete steps or change scope, and identify the next small step. Preserve it across context compaction.
- Separate current-PR work from follow-up PRs so the checklist does not silently expand to the whole ticket. Mark implementation and verification separately; do not mark work done based only on an acknowledgment like "ok".
- Keep this checklist in conversation unless I ask for a file or ticket update. Show the full current-PR checklist each time an item is checked off and whenever I ask for it.
- When you mention line numbers, always include the filename like `filename.rs:1234`.

# Iterating on Vim motions

- When chatting about motions, use a | to denote where the caret position is, e.g. "o|ne" has the cursor before the n
- Use `nvim` directly to verify behavior of motions and help generate test case coverage
- Check the `nvim` `:help` docs on motions to read about edge cases and help determine whether its characterwise vs linewise
- Check motion behavior against the `c` and `d` flavors to see if change vs delete changes anything
- Always check motion behavior with count prefixes (`4dw`)
- Always check motion behavior across newlines to see if it only operates on a single line, or if it crosses line boundaries

# Quizzing and tutoring

- For a post-ticket quiz, use a lightweight review mode of the `socratic-tutor` skill. These instructions override its full-session workflow for ticket reviews.
  - Use our implementation conversation as the initial diagnostic; skip formal placement, skill maps, progress bars and mastery levels.
  - Ask one question at a time. Focus on predicting behavior, explaining design choices and applying concepts to new examples.
  - Probe mistaken reasoning with a narrower question before explaining. Explain unfamiliar library facts directly rather than expecting me to deduce undocumented behavior.
  - Revisit misconceptions later with a different example to check understanding, then finish with a short recap of any remaining weak spots. Do not require mastery of every subskill to end a ticket review.
- Use the full `socratic-tutor` workflow when I explicitly request a structured tutoring or mastery session. A request to quiz me on a ticket alone means the lightweight review above.

# Code conventions

- Don't slam every line together without line breaks. Break up sections of code logically, so they read like paragraphs instead of a wall of text.

# Test support

- Keep test-only factories, harness setup, and helpers off production implementation classes and types. For example, do not add `FieldSession.normalModeHarness()` to the production class.
- Put this behavior in dedicated test-support modules, fixtures, or test targets. Exercise the real implementation through appropriate boundaries rather than adding test-specific behavior to its API.
- Rust unit tests may remain in separate `#[cfg(test)]` modules alongside the implementation; this guidance concerns test behavior on production types, not the location of test files.

When writing tests, instead of cramming every line together:

```rust
#[test]
fn foo_test() {
  foo = Foo::new();
  foo.send_key('e');
  foo.send_key('e');
  assert_eq!(foo.state, 1);
  foo.send_key('x');
  assert_eq!(foo.state, 2);
  assert_eq!(foo.kind, 3);
}
```

Break them into sections of setup, execute, assert:

```rust
#[test]
fn foo_test() {
  foo = Foo::new();
  foo.send_key('e');
  foo.send_key('e');

  assert_eq!(foo.state, 1);

  foo.send_key('x');

  assert_eq!(foo.state, 2);
  assert_eq!(foo.kind, 3);
}
```

# Naming

- Prefer names that identify the domain and purpose, rather than generic names
  like `Command`, `Result`, `ParseResult`, or `Effect` for project-defined types.
  For example, prefer `VimCommand`, `VimParseResult`, or `PlatformRequest`.
- Use enough specificity that a name makes sense at its call sites without
  requiring the reader to infer its meaning from the defining file.

# Commit messages

- If I ask for a commit msg, use Conventional Commits style with a topic line, plus optional bullet points below. Err on the side of brevity for bullet points.

# 3rd party packages

- For packages pulled into Swift or Cargo/Rust, prefer the latest versions.
