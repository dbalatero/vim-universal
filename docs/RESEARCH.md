# Research reference

Vim Universal's feasibility research lives in the separate
[vim-experiments repository](https://github.com/dbalatero/vim-experiments).
Keep a sibling checkout at `../vim-experiments` when working locally. Paths in
this document are relative to the root of `vim-universal` unless stated otherwise.
The product does not depend on that checkout to build or run.

Start implementation conversations in this repository. Use the research as
supporting evidence for design, implementation and review.

## Finding relevant evidence

Start with `../vim-experiments/research/README.md`, the complete research index.
Read the topical reports relevant to the current question and follow their
references to evidence and reproduction commands. There is no need to read the
entire research journal for every implementation task.

Useful entry points within the research checkout:

- `research/APP_COMPONENTS.md`: proposed component responsibilities and language ownership.
- `research/ARCHITECTURE.md`: transport recommendations and observed API boundaries.
- `research/EDITING_PORT.md`: proposed editing interface and completion contracts.
- `research/GAP_TRIAGE.md`: architectural concerns, host qualification and deferred polish.
- `research/README.md`: index of host-specific reports, experiments and evidence.

If the sibling checkout is unavailable, use the GitHub repository. If evidence
cannot be accessed, state that limitation rather than reconstructing findings
from memory.

## How to interpret the research

Research is authoritative about what was observed in its recorded environment.
Preserve the distinction between observed, documented, inferred and untested.
A successful primitive or prototype does not establish complete Vim behavior,
production readiness or support for every application and input type.

Architecture proposals and experimental code are references, not automatically
adopted product requirements. Carry forward relevant limitations and negative
results when evaluating an approach. A newer implementation must establish its
own correctness; it does not inherit a prototype's passing results.

The established product direction is:

- Use Rust for portable editing logic and application policy wherever practical.
- Keep Swift focused on macOS APIs, native UI and platform lifetimes; keep browser adapters focused on browser APIs and the DOM.
- Preserve the host application's undo history.
- Keep platform services outside the portable, WASM-compatible engine.

These decisions are recorded in the research's `docs/RESEARCH_WORKFLOW.md` and
`research/ARCHITECTURE.md`. Detailed interfaces and component boundaries remain
subject to product decisions here.

## Keeping the repositories connected

Record adopted product decisions and their rationale in this repository. Link
to supporting research using GitHub permalinks containing the full commit SHA,
so the evidence behind a decision remains identifiable as research evolves.
Use the sibling checkout for convenient exploration.

Keep experiments, raw findings and research corrections in `vim-experiments`.
Follow that repository's `AGENTS.md` and research workflow when doing work there.
Its experiment-running and journal-maintenance instructions do not become the
workflow for ordinary product implementation tasks here.

Keep live ticket status, dependencies and work order in Linear. Research plans
and historical ticket snapshots do not override the current Issues view.

The product repository's `AGENTS.md` governs collaboration here: the user authors
production code; agents explain, pair, review and help plan. Consult research as
needed without importing experimental scaffolding or imposing its repository
structure on the product.
