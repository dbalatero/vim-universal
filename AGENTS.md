The goal of this project is to seamlessly embed a Vim mode in every input box of macOS.

# Deep research

We've done a lot of deep research based on my prior work in this area. See @docs/RESEARCH.md for an overview when looking into research tasks.

# Creating Linear tickets

See: @docs/LINEAR.md for more guidance.

# Working on tasks with humans

When we're working together, I will often paste in a Linear ticket to start.

- I always want to implement the code
- I'd like tutorials on how to proceed, or some insights to chat through about how to accomplish the ticket
  - I'm new at Rust/Swift, so I particularly need help leveling up here.
- Ask me how much I know, and what I'm missing
- I mostly want to pair together and use you as a sounding board and a way to get unstuck
- My terminal is often about 35 lines high, 80 chars wide - try to keep things conversational within that size, so I can work in bite-sized pieces
- Once either of us indicates we're done with the ticket, quiz me on what we did.

# Quizzing and tutoring

- For a post-ticket quiz, use a lightweight review mode of the `socratic-tutor` skill. These instructions override its full-session workflow for ticket reviews.
  - Use our implementation conversation as the initial diagnostic; skip formal placement, skill maps, progress bars and mastery levels.
  - Ask one question at a time. Focus on predicting behavior, explaining design choices and applying concepts to new examples.
  - Probe mistaken reasoning with a narrower question before explaining. Explain unfamiliar library facts directly rather than expecting me to deduce undocumented behavior.
  - Revisit misconceptions later with a different example to check understanding, then finish with a short recap of any remaining weak spots. Do not require mastery of every subskill to end a ticket review.
- Use the full `socratic-tutor` workflow when I explicitly request a structured tutoring or mastery session. A request to quiz me on a ticket alone means the lightweight review above.

# Commit messages

- If I ask for a commit msg, use Conventional Commits style with a topic line, plus optional bullet points below. Err on the side of brevity for bullet points.

# 3rd party packages

- For packages pulled into Swift or Cargo/Rust, prefer the latest versions.
