# FR-1 UI prototypes

Clickable, throwaway UI prototypes for FR-1: Operator sign-in, Kiosk activation and lock, Admin settings, the DO 003 checklist, Operators, and the Audit Log.

Each file is a single self-contained HTML page. Open it in a browser; no build step or server is needed. State lives in `sessionStorage`, and a switcher in the bottom-left corner jumps between screens, roles, and failure scenarios.

## Chosen direction

[round-3/variant-b.html](round-3/variant-b.html) is the reference for following specs.

- Layout: the sidebar lists Kiosks with live status. Each Kiosk has its own page, and the admin pages sit below the list.
- Save and Discard sit in the top bar and appear only when there are unsaved changes.
- Settings use grouped rows: label and help on the left, control on the right. A changed row shows its saved value and a reset button.
- The Kiosk screen uses a slate background, a teal rounded-rectangle face guide, and squared Guard controls. It came from round 4, variant A.
- Font: Geist. Colors: canvas `#F6F7F9`, surface `#FFFFFF`, line `#E3E6EB`, text `#15181E`, muted `#5F6672`, action `#2856C8`, running `#14805E`, unsaved or locked out `#A35B00`, blocked `#C0352B`. Dark mode uses canvas `#0E1013` and surface `#16191E`.
- The round 4 color options can come back later as user-selectable themes. They don't change the layout.

## Demo data

All names, usernames, and devices are made up.

- Users: `areyes` (Admin), `dlim` (Guard), `cdizon` (locked out).
- The password `wrong` or the PIN `000000` fails. Any other value works.

## History

Earlier rounds are kept so later specs can point at what was tried and set aside.

- [Round 1](round-1/compare.html): three generic directions. Rejected.
- [Round 2](round-2/compare.html): three directions drawn from school objects. Rejected.
- [Round 3](round-3/compare.html): one design system in three layouts. Layout B was chosen.
- [Round 4](round-4/compare.html): five visual themes on layout B. Only the Kiosk screen from variant A was kept.
