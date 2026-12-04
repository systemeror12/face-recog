# Requirements

Requirements are source-of-truth docs. The `requirements` skill writes them,
and `specs` builds from them. Read the area's requirements before writing a
spec or a ticket for it.

## Layout

- `docs/requirements/<area>.md` holds one area's requirements: its business,
  functional, and non-functional rungs, then its Decisions table.
- `docs/requirements/trace.md` holds the trace matrix, which `trace-matrix`
  keeps current.

## Legacy

- **Path**: `legacy/` (git submodule: `https://github.com/Jocriaus/SeekU-Face-Recognition-Attendance-Monitoring-System`)
- **Pinned commit**: `6cd8cb2d85cffd09b41c645304fdb8151af95f86`

The `requirements` and `process-map` skills read it as evidence and leave it
unchanged.

## IDs

- `BR-NNN` for business, `FR-NNN` for functional, and `NFR-NNN` for
  non-functional requirements, numbered across the repo after the highest
  existing ID of each kind.
- Each entry opens with a heading `### <ID> · <title>`.
- An ID is never reused. A requirement that no longer holds keeps its entry,
  with a `Retired: <date>, <reason>` line under its heading.

## Citing

- **Specs**: a rule built from a requirement cites its ID as its source, such
  as "(FR-012)".
- **Tickets**: a build ticket's header line names the requirement IDs its
  stories cover.
- **Tests**: a test that proves a requirement's acceptance criteria carries
  its ID in its name.

## Reading rules

- **Missing files**: carry on without them. The `requirements` skill writes
  them.
- **Gaps**: a requirement tagged `unknown`, or one with an open Decisions row,
  is a gap. Carry it into the spec's Decisions.
- **Violated**: an `NFR` marked **Violated** is a rule the system breaks today.
  Its fix is work for a spec, not a change to the requirement.
