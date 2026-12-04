# Issue tracker: Jira (T3 Code)

Issues, specs, and tickets for this repo live in Jira, accessed through T3 Code's built-in issue tools (`list_issues`, `read_issue`, `create_issue`, `comment_on_issue`, `set_issue_state`, `link_issue`).

## Operations

- **Read**: `read_issue` with `key` (or `url`). Also returns valid workflow `states` for transitions.
- **List**: `list_issues` with `state` (`open`, `closed`, `all`), optional `query`, `limit`, and `cursors`.
- **Create**: `create_issue` with `title`, `body`, `labels`, and optional `assignees`/`scope`; follow immediately with `link_issue`.
- **Sub-issue**: T3 Code has no separate sub-issue tool; reference `Parent: <KEY>` at the top of the ticket `body` (and link as child/sub-task in Jira UI if needed).
- **Blocked by**: T3 Code has no separate dependency-link tool; list `Blocked by: <KEY>` in the ticket `body` (a ticket is unblocked when every listed blocker is closed).
- **Claim**: `set_issue_state` to an in-progress state reported by `read_issue` (set `assignees` at creation time via `create_issue` when known).
- **Comment**: `comment_on_issue` with `key` (or `url`) and `body`.
- **Label**: pass `labels` on `create_issue` using the strings in `triage-labels.md` (Jira creates labels on the fly; post-creation label edits happen in Jira UI).
- **Close**: post any closing note with `comment_on_issue`, then call `set_issue_state` to a done/closed state reported by `read_issue`.

## Skill actions

- **Publish a spec** (`specs`): comment the spec on its source issue with `comment_on_issue`.
- **Publish tickets** (`to-tickets`): create one issue per ticket via `create_issue` (referencing `Parent: <source-key>` and `Blocked by: <blocker-keys>` in the body and attaching triage labels), and call `link_issue` on each.
- **Claim a ticket** (`swarm-tickets`): transition it to the in-progress state via `set_issue_state` and link it to the thread via `link_issue`.
