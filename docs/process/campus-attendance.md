# Campus Attendance Monitoring

Trigger: A `Person` presents at a `Kiosk` to enter or leave campus (or the daily day-boundary rollover fires) · Outcome: Finalized `Attendance Records` (plus `Scan Events` and `Audit Log` entries for overrides, undos, and walk-ins) for the day · Mode: derived · Updated: 2026-12-04

## Actors

| Actor | Person or system | Source |
| --- | --- | --- |
| `Person` | Person (`Student`, `Personnel`, or `Visitor`) | [GLOSSARY.md](../../GLOSSARY.md); `legacy/client_face_recog.py:216-256` (observed) |
| `Guard` | Person (`Operator` preset; legacy `Security Guard`) | [GLOSSARY.md](../../GLOSSARY.md); `legacy/login_app.py:181-193` (observed) |
| `Admin` | Person (`Operator` preset; may activate `Kiosk`, monitors live attendance/spoof alerts, resolves sync exceptions) | [GLOSSARY.md](../../GLOSSARY.md); settled direction, `R1 Q3-Q4`, `R2 Q1` |
| `Kiosk` | System (As-is: Tkinter desktop app `HomeApp` / `ClientFaceRecogApp` / `CameraApp`; To-be: fullscreen React SPA browser webcam station) | [GLOSSARY.md](../../GLOSSARY.md); `legacy/client_home.py:13`, `legacy/client_face_recog.py:10` (observed) |
| Recognition Backend | System (As-is: local `FaceRecognition` dlib/MediaPipe + `encodings.pickle` + `LoginApp.turnin_report` + SQL Server Express; To-be: Rust `axum` + `ort` ONNX service + PostgreSQL/`pgvector` + scheduler) | [ADR 0001](../adr/0001-rust-onnx-monolith-backend.md), [ADR 0002](../adr/0002-postgres-pgvector-storage.md), [ADR 0003](../adr/0003-onnx-model-stack.md); `legacy/face_recog_mod.py:10`, `legacy/query_mod.py:5` (observed) |

## As-is

```mermaid
flowchart TD
    TR(["Trigger: Person arrives/departs or next-day LoginApp starts"])
    OUT(["Outcome: Rows archived in tbl_*_report"])

    subgraph Guard["Guard"]
        A1["A1: Sign in, pick USB camera & DataSet, launch Attendance"]
        A6["A6: Register walk-in visitor snapshot & form"]
    end

    subgraph Person["Person"]
        A2["A2: Hold face inside alignment box for 3s"]
    end

    subgraph Kiosk["Kiosk (Tkinter Desktop)"]
        A4["A4: Display matched name, photo & time for 3s window"]
    end

    subgraph Backend["Recognition Backend (dlib + SQL Server)"]
        A3["A3: Encode face & match encodings.pickle"]
        A5["A5: Insert time_in or overwrite time_out in tbl_*_attendance"]
        A7["A7: turnin_report fabricates time_out, copies to tbl_*_report & truncates"]
    end

    E1["E1: Invalid login -> 15s local lock; non-Guard -> AdminHomeApp"]
    E2["E2: No camera crashes; wrong folder hides app; missing pickle crashes on 0-face img"]
    E3["E3: Face leaves box resets timer; camera drop freezes silently"]
    E4["E4: Unknown face silently resumes; stale pickle misaligns IDs"]
    E5["E5: No anti-spoof or IsActive check; archived/spoof accepted"]
    E6["E6: Guard clicks Cancel in 3s (un-audited); missing DB ID blank"]
    E7["E7: No cooldown overwrites time_out; no post-save undo; DB error unhandled"]
    E8["E8: 0-face snapshot error; int contact overflows PH 10-digit numbers"]
    E9["E9: Non-atomic save/rename; duplicate visitor rows; pickle not updated"]
    E10["E10: No rollover if LoginApp stays open; fabricates 10:30:00 time_out"]
    E11["E11: Non-transactional copy+TRUNCATE risks loss & PK collision"]

    TR --> A1
    A1 -->|"vid_source, tolerance, DataSet path"| A2
    A1 -->|"Add Visitors + snapshot"| A6
    A2 -->|"stabilized camera frame"| A3
    A3 -->|"matched ID stem & photo path"| A4
    A4 -->|"un-cancelled ID & timestamp after 3s"| A5
    A6 -->|"tbl_visitor + initial time_in"| A7
    A5 -->|"tbl_*_attendance rows"| A7
    A7 -->|"tbl_*_report rows"| OUT

    A1 -.->|"refused"| E1
    A1 -.->|"bad input / fails partway"| E2
    A2 -.->|"bad input / fails partway"| E3
    A3 -.->|"bad input"| E4
    A3 -.->|"missing guard"| E5
    A4 -.->|"reversed in 3s / fails partway"| E6
    A5 -.->|"runs twice / fails partway"| E7
    A6 -.->|"bad input / refused"| E8
    A6 -.->|"fails partway / runs twice"| E9
    A7 -.->|"refused / bad input"| E10
    A7 -.->|"fails partway / runs twice"| E11
```

| Step | Does | Actor | System of record | Hands off to, and what | Source |
| --- | --- | --- | --- | --- | --- |
| `A1` | Sign in (`Security Guard`), pick USB webcam, verify `DataSet` folder, and open Attendance mode | `Guard` | SQL Server `tbl_user`, `tbl_setting` | `Kiosk`: `vid_source`, `tolerance_lvl`, `detection_time`, `DataSet` path | `legacy/login_app.py:181-193`, `legacy/client_cam.py:238-243`, `legacy/client_home.py:401-428` (observed) |
| `A2` | Stand in front of `Kiosk` and hold face inside drawn box for `detection_time` (default 3s) | `Person` | none (ephemeral video stream) | Recognition Backend: stabilized camera frame | `legacy/face_recog_mod.py:168-220`, `legacy/query_mod.py:1159` (observed) |
| `A3` | Load `encodings.pickle` + `DataSet/` filenames, compute 128-d dlib encoding, and pick nearest match within `tolerance_lvl` (default 0.5) with no anti-spoofing or active-status check | Recognition Backend | Local disk `encodings.pickle`, `DataSet/` | `Kiosk`: matched filename stem (`student_no` / `personnel_no` / `visitor_no`) & photo path | `legacy/face_recog_mod.py:52-60,101-145,228-245`, `legacy/query_mod.py:1157` (observed) |
| `A4` | Look up name in SQL Server and display name, enrollment photo, and timestamp for a 3s pre-commit window (`Cancel` available; `Return` exits with no lock) | `Kiosk` | SQL Server `tbl_student`, `tbl_personnel`, `tbl_visitor` (read) | Recognition Backend: un-cancelled match ID & current date/time after 3s | `legacy/client_face_recog.py:210-291,306-314` (observed) |
| `A5` | Insert `time_in` row into `tbl_*_attendance` if no row exists for that ID, else overwrite `time_out` (single session, no cooldown, no status filter) | Recognition Backend | SQL Server `tbl_student_attendance`, `tbl_personnel_attendance`, `tbl_visitor_attendance` | `Kiosk`: green canvas flash, resume camera after 1s | `legacy/client_face_recog.py:283-286,295-304`, `legacy/query_mod.py:284-408` (observed) |
| `A6` | Register walk-in `Visitor` via `Add Visitors` (single snapshot + form), insert `tbl_visitor`, save `<visitor_no>.jpg`, and write initial `time_in` without updating `encodings.pickle` | `Guard` | SQL Server `tbl_visitor`, `tbl_visitor_attendance`; disk `DataSet/Visitors/<visitor_no>.jpg` | Recognition Backend: new visitor & initial check-in (unsearchable by face until manual `Re-Encode`/`Encode`) | `legacy/client_home.py:433-453,553-568`, `legacy/client_camera_app.py:188-204`, `legacy/client_add_visitor.py:204-264`, `legacy/query_mod.py:138-182,410-419` (observed) |
| `A7` | On next-day `LoginApp` launch (`current_date != today_date`), run `turnin_report()`: fill `NULL` `time_out` with `timeout_time` (default `10:30:00`), copy rows into `tbl_*_report` with synthetic PKs, `TRUNCATE` + `RESEED` `tbl_*_attendance`, update `today_date` | Recognition Backend | SQL Server `tbl_*_report`, `tbl_*_attendance`, `tbl_setting` | Historical report tables (`tbl_student_report`, `tbl_personnel_report`, `tbl_visitor_report`) | `legacy/login_app.py:136,263-275`, `legacy/query_mod.py:1026-1123,1158,1358-1368` (observed; `tbl_*_report` column shapes inferred from queries — legacy schema dropped for greenfield rewrite) |

| Exception | At step | When | Then | Source |
| --- | --- | --- | --- | --- |
| `E1` | `A1` | Invalid credentials (`refused`) or non-`Security Guard` role | Decrements tries and locks login locally for 15s (bypassable by restart); `System Admin`/`Staff` open `AdminHomeApp` instead of Kiosk | `legacy/login_app.py:181-261`, `legacy/client_cam.py:240-248` (observed) |
| `E2` | `A1` | No camera found (`bad input`), wrong `DataSet` folder basename, or missing `encodings.pickle` (`fails partway`) | `OPEN` remains clickable and crashes with `ValueError`; wrong basename hides `HomeApp` permanently; missing pickle blocks Splash Screen and crashes with `IndexError` if any photo has 0 faces | `legacy/client_cam.py:326-353`, `legacy/client_home.py:418-430`, `legacy/face_recog_mod.py:52-60,73-74,257` (observed) |
| `E3` | `A2` | Face leaves box before 3s (`bad input`) or camera disconnects (`fails partway`) | Timer resets (`enter = False`); camera disconnect returns `(False, None)` and freezes canvas silently | `legacy/face_recog_mod.py:88-98,202-220`, `legacy/client_face_recog.py:189` (observed) |
| `E4` | `A3` | Unknown face (`bad input`) or stale `encodings.pickle` vs `DataSet/` | Unknown face sets `cancelled = True` and silently resumes after 1s with no alert or log; added/removed photos without re-encode silently misalign vector indices with wrong `classNames` | `legacy/face_recog_mod.py:52-55,128-140`, `legacy/client_face_recog.py:271-274` (observed) |
| `E5` | `A3` | Photo/screen spoof or archived/deleted `Person` (`refused` — missing guard) | Neither anti-spoofing nor `*_status = 'IsActive'` is checked; spoofed and archived/deleted identities are accepted and logged | `legacy/face_recog_mod.py:101-145`, `legacy/query_mod.py:284-408,849-940` (observed) |
| `E6` | `A4` | Guard clicks `Cancel` within 3s (`reversed later`) or matched ID missing in DB (`fails partway`) | Canvas turns red and save is skipped with no audit trail; missing DB ID leaves blank/stale label without logging | `legacy/client_face_recog.py:216-256,287-290,312-314` (observed) |
| `E7` | `A5` | Rapid re-scan (`runs twice`), post-save mistake (`reversed later`), or DB failure (`fails partway`) | No cooldown — 2nd scan seconds later overwrites `time_out`, 3rd+ scans keep overwriting `time_out`; no post-commit undo; DB errors unhandled with no retry or offline fallback | `legacy/query_mod.py:298-405`, `legacy/client_face_recog.py` (observed) |
| `E8` | `A6` | Snapshot detects 0 faces (`bad input`), Guard cancels (`refused`), or 10-digit PH phone number entered | Error dialog leaves temp `000000000.jpg` on disk; cancel aborts save; SQL `int` column `visitor_contact_no` overflows 10-digit numbers > `2,147,483,647` | `legacy/client_camera_app.py:194-204`, `legacy/client_add_visitor.py:215-281`, `legacy/Database/seeku_database_schema.sql:118` (observed) |
| `E9` | `A6` | Partial failure (`fails partway`), duplicate visitor (`runs twice`), or visitor attempts face checkout | DB insert + `os.rename` are non-atomic; PK lookup by `(first, last, contact, address)` collides; reopening `Add Visitors` creates duplicate rows; `encodings.pickle` is never updated so face checkout fails until manual re-encode | `legacy/client_add_visitor.py:241-260`, `legacy/query_mod.py:138-182`, `legacy/client_home.py:553-568` (observed) |
| `E10` | `A7` | `LoginApp` not restarted on new day (`refused`) or open sessions exist (`bad input`) | Rollover never runs and next day's scans overwrite prior day's rows; open sessions receive fabricated `time_out = 10:30:00` | `legacy/login_app.py:136,263-275`, `legacy/query_mod.py:1158,1358-1368` (observed) |
| `E11` | `A7` | Crash mid-rollover (`fails partway`), retry (`runs twice`), or undo (`reversed later`) | No transaction wraps updates + copy + `TRUNCATE` + `RESEED` (`update_*_time_out` omits `commit()`); retry hits synthetic PK collision; `TRUNCATE` is irreversible | `legacy/query_mod.py:1026-1123,1358-1368` (observed) |

## To-be

```mermaid
flowchart TD
    classDef gap stroke-width:3px
    TR(["Trigger: Person presents at Kiosk or 04:00 day-boundary sweep fires"])
    OUT(["Outcome: Finalized Attendance Records, Scan Events & Audit Log"])

    subgraph Guard["Guard"]
        T1["T1: Activate locked named Kiosk (mode, lock & DO 003 gate)"]:::gap
        T5["T5: Manual Check-In (ID/name/QR/PASS_NO) + Audit Log"]:::gap
        T6["T6: Walk-in Visitor drawer (search/register, consent, PASS_NO)"]:::gap
    end

    subgraph Person["Person"]
        T2["T2: Align face in guided zone (0.5-1s stability lock)"]:::gap
    end

    subgraph Kiosk["Kiosk (Browser SPA + WebSocket)"]
        K_CONF["Display instant confirmation + 30s Guard Undo rail"]
    end

    subgraph Backend["Recognition Backend (Rust axum/ort + Postgres/pgvector)"]
        T3["T3: facenox anti-spoof + AuraFace 512-d + pgvector match"]:::gap
        T4["T4: Enforce cooldown/mode, persist Attendance Record, emit events"]:::gap
        T7["T7: 04:00 sweep marks open sessions missed_checkout (time_out NULL)"]:::gap
    end

    subgraph Admin["Admin"]
        A_LIVE["Live dashboard receives SSE/WS attendance & alert feed"]
    end

    E12["E12: DO 003 gate / RBAC blocks launch; exit or Unattended rail needs Operator re-auth"]
    E13["E13: Camera error retry; WS drop -> Offline overlay + local Manual/Visitor queue"]
    E14["E14: 2+ faces pauses with 'One person at a time'; leaving box resets lock"]
    E15["E15: Spoof -> Scan Event (5s dedup, no snapshot), non-accusing msg + live alert"]
    E16["E16: Unknown/inactive -> Scan Event (5s dedup) + 'see Guard'; no consent -> T5"]
    E17["E17: ONNX/DB failure rolls back cleanly -> retry or Manual Check-In"]
    E18["E18: <60s cooldown ignored; Check-In closes stale missed_checkout; Check-Out w/o open -> reject"]
    E19["E19: Guard Undo in 30s + 1-tap preset reason -> voided / revert time_out + Audit Log"]
    E20["E20: Inactive blocked; unknown ID retries or opens T6; 60s duplicate warning"]
    E21["E21: Offline IndexedDB queue (zero PII) replays offline_queued; failures -> Sync Exceptions"]
    E22["E22: Opt-out or under-18 w/o Guardian Consent -> PASS_NO only; search-before-create; 30d purge"]
    E23["E23: Startup catch-up sweep (idempotent); Registrar/Admin audited fix in Map 3"]

    TR --> T1
    T1 -->|"active WS Kiosk session & mode"| T2
    T1 -->|"Guard rail: opt-out / fallback"| T5
    T1 -->|"Guard rail: walk-in visitor"| T6
    T2 -->|"stabilized frame over WebSocket"| T3
    T3 -->|"verified person_id (active + consented)"| T4
    T4 -->|"confirmation + Undo token"| K_CONF
    T4 -->|"live Attendance Record SSE/WS"| A_LIVE
    T5 -->|"flagged Manual Check-In + Audit Log"| T7
    T6 -->|"atomic Visitor + embeddings + check-in"| T7
    T4 -->|"open/closed Attendance Records"| T7
    T7 -->|"finalized Attendance Records"| OUT

    T1 -.->|"refused"| E12
    T1 -.->|"camera / WS offline"| E13
    T2 -.->|"camera / WS offline"| E13
    T2 -.->|"bad input"| E14
    T3 -.->|"refused: spoof"| E15
    E15 -.->|"spoof alert badge"| A_LIVE
    T3 -.->|"bad input / refused"| E16
    T3 -.->|"fails partway"| E17
    T4 -.->|"fails partway"| E17
    T4 -.->|"cooldown / mode mismatch"| E18
    K_CONF -.->|"reversed in 30s"| E19
    T5 -.->|"reversed in 30s"| E19
    T6 -.->|"reversed in 30s"| E19
    T5 -.->|"bad input / refused"| E20
    T5 -.->|"offline queue & sync"| E21
    T6 -.->|"offline queue & sync"| E21
    E21 -.->|"sync exceptions"| A_LIVE
    T6 -.->|"opt-out / validation / dedup"| E22
    T7 -.->|"downtime / retry / edit"| E23
```

| Step | Does | Actor | System of record | Hands off to, and what | Source |
| --- | --- | --- | --- | --- | --- |
| `T1` | Activate a named `Kiosk`, select browser webcam (`getUserMedia`), Kiosk mode (`Auto`/`Check-In`/`Check-Out`), and `Attended`/`Unattended` lock setting, pass the DepEd DO 003 Compliance Gate (when enforced), and enter fullscreen locked mode | `Guard` *(or `Admin`)* | PostgreSQL `kiosks`, `institution_profile`, `sessions` | `Kiosk`: active WebSocket session, mode, and lock state | Settled direction §2, §4–5; `R1 Q4` |
| `T2` | Enter the `Kiosk` guided alignment zone and hold steady (~0.5–1s) while `Kiosk` streams frames over WebSocket for continuous `YuNet` tracking and stability lock | `Person` | none (ephemeral frame stream; no raw snapshots persisted by default) | Recognition Backend: single stabilized aligned face frame via WebSocket | Settled direction §2–3; [ADR 0001](../adr/0001-rust-onnx-monolith-backend.md), [ADR 0003](../adr/0003-onnx-model-stack.md); `R1 Q3` |
| `T3` | Run single-shot passive anti-spoofing (`facenox`), extract 512-d embedding (`AuraFace`), and query `pgvector` HNSW cosine similarity filtered to active `Person` records with valid `Consent Record` and current `model_version` | Recognition Backend | PostgreSQL + `pgvector` (`face_embeddings`, `people`, `consent_records`, `scan_events`) | Recognition Backend (`T4`): verified `person_id` + similarity score | Settled direction §3–4; [ADR 0002](../adr/0002-postgres-pgvector-storage.md), [ADR 0003](../adr/0003-onnx-model-stack.md); `R1 Q3` |
| `T4` | Enforce per-person cooldown (default 60s) and `Kiosk` mode (`Auto`/`Check-In`/`Check-Out`), atomically persist unified `Attendance Record`, push instant confirmation + 30s Guard Undo window to `Kiosk` and live update to `Admin` dashboard via SSE/WS | Recognition Backend | PostgreSQL `attendance_records`, `audit_log` | `Kiosk`: confirmation card + 30s Undo token; `Admin`: live SSE/WS attendance update | Settled direction §2–4; `R1 Q1–Q2` |
| `T5` | Record a `Manual Check-In` (or Check-Out) at the `Kiosk` via ID/name or QR/`PASS_NO` lookup—serving non-biometric opt-outs, face-scan fallbacks, and offline backup—persisting a flagged `Attendance Record` and append-only `Audit Log` entry | `Guard` | PostgreSQL `attendance_records`, `audit_log` (or browser `IndexedDB` while offline) | Recognition Backend: manual check-in/out mutation + mandatory audit record (or `offline_queued` replay on reconnect) | Settled direction §4–5; `R1 Q4–Q6`, `R2 Q1` |
| `T6` | Open Walk-in `Visitor` drawer, search active `Visitor` records first, or register new `Visitor` (text contact, purpose/host, `PASS_NO`, optional opt-in `Consent Record` + multi-angle photos) to atomically persist `Visitor`, searchable `pgvector` embeddings (if opted in), and initial `Attendance Record` check-in | `Guard` | PostgreSQL `people`, `person_identifiers`, `consent_records`, `face_embeddings`, `attendance_records` (or `IndexedDB` non-biometric queue while offline) | Recognition Backend: atomic visitor + optional embeddings + initial check-in (or non-biometric `offline_queued` replay on reconnect) | Settled direction §1, §3–4; `R1 Q4–Q6`, `R2 Q2` |
| `T7` | Run scheduled idempotent day-boundary sweep (default `04:00`) marking all prior-day open `Attendance Records` (`time_out IS NULL`) as `missed_checkout` without fabricating `time_out` timestamps | Recognition Backend | PostgreSQL `attendance_records` | Finalized daily `Attendance Records` feeding `Daily Attendance Status` derived view and `Reports` (Map 3) | Settled direction §4 |

| Exception | At step | When | Then | Source |
| --- | --- | --- | --- | --- |
| `E12` | `T1` | DO 003 Compliance Gate incomplete (when enforced), missing permission, fullscreen exit, or `Unattended` Guard rail tap (`refused`) | Activation blocked with compliance checklist link; fullscreen exit / mode change (and Guard rail actions in `Unattended` mode) require `Operator` password/PIN re-auth | Settled direction §4–5; `R1 Q4` |
| `E13` | `T1`, `T2` | Camera permission denied/disconnected (`bad input`/`fails partway`) or WebSocket/backend unreachable (`fails partway`) | Camera error prompts device selection/retry; WS drop displays `"Kiosk Offline — Reconnecting..."`, halts biometric scanning with exponential-backoff reconnect, and exposes Offline `Manual Check-In` (`T5`) and non-biometric Walk-in `Visitor` (`T6`) | `R1 Q5`, `R2 Q1–Q2` |
| `E14` | `T2` | 2+ faces enter alignment zone or face leaves before stability lock (`bad input`) | Multi-face pauses lock with `"One person at a time"`; leaving zone resets lock timer cleanly | `R1 Q3` |
| `E15` | `T3` | `facenox` flags spoof attempt (`refused`) | Persists `Scan Event` (`spoof_detected`, scores only, no raw snapshot by default, 5s dedup suppression), displays `"Verification failed — adjust lighting or see Guard"`, and pushes live spoof alert badge to `Guard`/`Admin` | Settled direction §3–4; `R1 Q3` |
| `E16` | `T3` | No match above threshold (`bad input`), archived/inactive `Person`, or missing/withdrawn `Consent Record` (`refused`) | Unknown logs `Scan Event` (`unknown_face`, 5s dedup) + `"Not recognized — see Guard"`; archived logs `Scan Event` (`inactive_person`, 5s dedup) + `"Not currently enrolled — see Guard"` (no attendance); missing consent blocks biometric logging and directs to `Manual Check-In` (`T5`) | Settled direction §4; `R1 Q3` |
| `E17` | `T3`, `T4` | ONNX inference error or PostgreSQL transaction failure (`fails partway`) | Rolls back cleanly with no partial writes, logs diagnostic error, and prompts retry or `Manual Check-In` (`T5`) | [ADR 0002](../adr/0002-postgres-pgvector-storage.md); settled direction §4 |
| `E18` | `T4` | Re-scan within per-person cooldown (`runs twice`) or dedicated `Check-In`/`Check-Out` session mismatch (`refused`/`runs twice`) | <60s scan ignored (`"Already recorded just now"`); dedicated `Check-In` with open session marks stale session `missed_checkout` (`time_out = NULL`) and opens new session with Guard notice; dedicated `Check-Out` with no open session rejects with `"No active check-in found — see Guard"` | Settled direction §3–4; `R1 Q1` |
| `E19` | `T4`, `T5`, `T6` | Guard clicks **Undo** within window (default 30s) (`reversed later`) | Pops 1-tap preset reason picker (`"Wrong person matched"`, `"Accidental scan"`, `"Other..."`); marks check-in `voided` or reverts checkout `time_out -> NULL` and appends mandatory `Audit Log` entry | Settled direction §3, §5; `R1 Q2` |
| `E20` | `T5` | Archived/inactive `Person` (`refused`), unknown ID/`PASS_NO`/QR (`bad input`), or duplicate within 60s (`runs twice`) | Blocks inactive person (`"Not currently enrolled"`); unknown lookup prompts retry or Walk-in `Visitor` (`T6`); warns Guard before confirming duplicate within cooldown | `R1 Q6` |
| `E21` | `T5`, `T6` | Entry recorded while `Kiosk` is offline (`fails partway`) or reconnect replay encounters invalid/archived ID | Browser `IndexedDB` queues raw ID/QR/`PASS_NO` or non-biometric Walk-in `Visitor` (zero cached roster/SPI); on reconnect, replays chronologically flagged `offline_queued` + `Audit Log`; failing entries park in **Offline Sync Exceptions** panel for `Guard`/`Admin` resolution (never silently dropped) | `R1 Q5`, `R2 Q1–Q2` |
| `E22` | `T6` | Visitor declines biometrics or under-18 lacks Guardian Consent (`refused`), bad form/photo (`bad input`), repeat visit (`runs twice`), or retention expiry | Non-biometric path skips photos and issues `PASS_NO` for `Manual Check-In` checkout; inline validation stores contact as text and checks `YuNet` photo quality; search-before-create reuses active returning `Visitor`; opt-in biometrics auto-purge after 30d (configurable 7–90d, visit log retained) | Settled direction §1, §4; `R1 Q6` |
| `E23` | `T7` | Server offline at `04:00` (`fails partway`), sweep retried (`runs twice`), or missing checkout clarified later (`reversed later`) | Startup runs idempotent catch-up sweep (`WHERE status = 'open' AND time_out IS NULL`); re-runs are no-ops; `Registrar`/`Admin` can later supply verified `time_out` via audited correction in Map 3 | Settled direction §4–5 |

## Gaps

| Gap | As-is | To-be | Change | Source |
| --- | --- | --- | --- | --- |
| `G1` | `A1` | `T1` | Replace Windows Tkinter `Security Guard` desktop launch & folder picker with named web `Kiosk` (`getUserMedia` + WebSocket), configurable `Auto`/`Check-In`/`Check-Out` modes, `Attended`/`Unattended` lock boundary requiring `Operator` re-auth to exit fullscreen, and toggleable DepEd DO 003 Compliance Gate | Settled direction §2, §4–5; `R1 Q4` |
| `G2` | `A2` | `T2` | Replace 3s MediaPipe `FaceMesh` desktop loop with browser-streamed `YuNet` tracking (~0.5–1s stability lock), multi-face `"One person at a time"` guard, and explicit camera-disconnect / offline overlays | Settled direction §2–3; [ADR 0003](../adr/0003-onnx-model-stack.md); `R1 Q3`, `R1 Q5` |
| `G3` | `A3` | `T3` | Replace `dlib` 128-d + flat `encodings.pickle` (no anti-spoofing, no status check, silent index drift) with CPU-first `facenox` anti-spoofing + `AuraFace` 512-d + `pgvector` HNSW search filtered by active status, valid `Consent Record`, and `model_version`, persisting privacy-first `Scan Events` (5s dedup, live spoof alerts) | Settled direction §3–4; [ADR 0002](../adr/0002-postgres-pgvector-storage.md), [ADR 0003](../adr/0003-onnx-model-stack.md); `R1 Q3` |
| `G4` | `A4`, `A5` | `T4` | Replace 3s pre-commit `Cancel` + un-audited single-row `tbl_*_attendance` overwrites (no cooldown) with unified multi-session `Attendance Records`, configurable per-person cooldown (60s), dedicated mode mismatch handling, instant auto-log + live Admin SSE/WS updates, and audited 30s post-log Guard Undo (`voided` / revert `time_out` + 1-tap preset reason in `Audit Log`) | Settled direction §2–5; `R1 Q1–Q2` |
| `G5` | — | `T5` | Add `Kiosk` `Manual Check-In` (ID/name/QR/`PASS_NO` lookup for permanent non-biometric opt-out & fallback, logged in `Audit Log`) plus zero-PII `IndexedDB` offline queue with `offline_queued` replay and **Offline Sync Exceptions** reconciliation on reconnect | Settled direction §4–5; `R1 Q4–Q6`, `R2 Q1` |
| `G6` | `A6` | `T6` | Replace legacy `Add Visitors` (`int` contact overflow, duplicate rows, stale `encodings.pickle`, no consent) with search-before-create Walk-in `Visitor` drawer, text contact + purpose/host + `PASS_NO`, explicit opt-in biometric `Consent Record` (Guardian Consent if under 18) with instant `pgvector` indexing and 30d auto-purge, atomic initial check-in, and offline non-biometric queueing | Settled direction §1, §3–4; `R1 Q6`, `R2 Q2` |
| `G7` | `A7` | `T7` | Replace login-triggered, non-transactional `turnin_report()` (which fabricated `10:30:00` `time_out` and truncated `tbl_*_attendance` into `tbl_*_report`) with an idempotent scheduled day-boundary sweep (`04:00` + startup catch-up) on unified `Attendance Records` that marks open prior-day sessions `missed_checkout` keeping `time_out = NULL` | Settled direction §4; [ADR 0002](../adr/0002-postgres-pgvector-storage.md) |

## Unknowns

| Element | Question | Evidence |
| --- | --- | --- |
| none | — | — |
