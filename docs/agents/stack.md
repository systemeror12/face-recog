# Tech stack

The stack file is a source-of-truth doc for what the system is built on, one
row per layer. The `tech-stack` skill writes it, with an ADR for each
hard-to-reverse choice, and `specs` and `implement` build on it.

## Layout

- `docs/stack.md` holds the stack: each layer's choice, version, and drivers,
  the candidates each layer weighed, and its Decisions table.
- Its ADRs live in the ADR directory `docs/agents/domain.md` names.

## Reading rules

- **Missing file**: carry on with what the code already uses. The `tech-stack`
  skill writes the file.
- **Provisional**: a layer marked provisional waits on its Decisions row. Work
  that depends on it is a gap until the row is resolved.
- **New layers**: work that adds a layer the stack doesn't list, such as a
  queue or a search engine, or replaces a chosen one, goes to the user before
  it is built, or to `tech-stack` in its change mode.
