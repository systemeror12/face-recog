# Process maps

Process maps are source-of-truth docs for a process's actors, steps,
handoffs, systems of record, and exception paths. The `process-map` skill
writes them.

## Layout

- `docs/process/<process>.md` holds one process: its as-is, its to-be, and the
  gaps between them, with each unknown listed.

## Reading rules

- **Missing files**: carry on without them. The `process-map` skill writes
  them.
- **Actors**: a spec's or a requirement's actors come from the map's Actors
  table, by the same names.
- **Workflow**: the to-be is the workflow new work builds, and each gap row
  names one change it makes. Work that changes the process in a way no gap
  row names: raise it with the user.
