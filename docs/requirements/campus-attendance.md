# Campus Attendance Monitoring requirements

Mode: rewrite · Legacy: legacy/ at 6cd8cb2d85cffd09b41c645304fdb8151af95f86 · Process: docs/process/campus-attendance.md · Updated: 2026-12-04

## Business

### BR-001 · Accurate daily campus attendance recording for Students, Personnel, and Visitors

Actor: Admin · Process: [campus-attendance T1–T5](../process/campus-attendance.md#to-be)
Evidence: `legacy/report_mod.py:19-215`, `legacy/admin_home.py:786-834`, `legacy/client_face_recog.py:295-303` · Confidence: inferred · Legacy: kept (R1 Q1)

**Rule:** Every campus entry and departure by an active `Student`, `Personnel`, or `Visitor` is captured accurately in real time—via face recognition or non-biometric `Manual Check-In`—producing verifiable `Attendance Records` and live campus headcounts.

- Given an active `Person` enters or leaves campus through an active `Kiosk`, when they complete a biometric scan or `Manual Check-In`, then a timestamped `Attendance Record` is stored and reflected on the `Admin` live dashboard.
- Given a `Person` declines biometric processing, when they arrive at a `Kiosk`, then they can still record campus attendance via `Manual Check-In` with the same daily reporting eligibility.

### BR-002 · Controlled walk-in Visitor registration and campus visit tracking

Actor: Guard · Process: [campus-attendance T6](../process/campus-attendance.md#to-be)
Evidence: `legacy/client_add_visitor.py:204-264`, `legacy/report_mod.py:153-215` · Confidence: inferred · Legacy: kept (R1 Q1)

**Rule:** Walk-in campus `Visitors` are identified without creating duplicate profiles, recorded with contact details, purpose/host, and a `PASS_NO` (plus optional consented biometrics), and checked in atomically upon arrival.

- Given a walk-in `Visitor` arrives at a `Kiosk`, when the `Guard` searches for an existing active `Visitor` or registers a new one, then one `Visitor` record and an initial `Attendance Record` check-in are persisted together.

### BR-003 · Reliable day-boundary finalization of daily attendance records

Actor: Admin · Process: [campus-attendance T7](../process/campus-attendance.md#to-be)
Evidence: `legacy/login_app.py:263-275`, `legacy/query_mod.py:1026-1123,1358-1368`, `legacy/generate_report.py:33` · Confidence: inferred · Legacy: kept (R1 Q1)

**Rule:** Prior-day open `Attendance Records` are finalized automatically at the configured day boundary without fabricating checkout timestamps, preserving integrity for downstream `Daily Attendance Status` and `Reports`.

- Given an `Attendance Record` from the prior day still has `time_out = NULL` when the day boundary passes, when the scheduled sweep runs, then the record is marked `missed_checkout` with `time_out` kept `NULL`.

---

## Functional

### FR-001 · Activate a named, locked web Kiosk

Parent: BR-001 · Actor: Guard · Process: [campus-attendance T1](../process/campus-attendance.md#to-be)
Source: R1 Q1 · Legacy: changed from "Security Guard desktop launch picking an OpenCV camera and verifying a local DataSet folder basename", `legacy/login_app.py:181-193`, `legacy/client_cam.py:238-248,292-353`, `legacy/client_home.py:401-430`

**Rule:** An authorized `Guard` or `Admin` activates a named web `Kiosk` by selecting a browser camera (`getUserMedia`), Kiosk mode (`Auto`, `Check-In`, or `Check-Out`), and lock mode (`Attended` or `Unattended`), passing the DepEd DO 003 Compliance Gate when enforced by the `Institution Profile`, and entering fullscreen locked mode.

- Given the `Institution Profile` enforces the DepEd DO 003 Compliance Gate and a compliance item is incomplete, when a `Guard` attempts to activate a `Kiosk`, then activation is blocked and a link to the compliance checklist is shown.
- Given a `Guard` selects a working browser camera, `Auto` mode, and `Attended` lock while compliance requirements are met, when they launch the `Kiosk`, then the station enters fullscreen mode and opens its WebSocket session.
- Given camera permission is denied or the camera disconnects, when the `Kiosk` attempts to capture video, then it displays an explicit camera error prompt with device re-selection and retry instead of freezing or crashing.

### FR-002 · Admin-only Kiosk recognition, cooldown, and rollover configuration

Parent: BR-001 · Actor: Admin · Process: [campus-attendance T1, T2, T4, T7](../process/campus-attendance.md#to-be)
Source: R1 Q1 · Legacy: changed from "Security Guard edits tolerance_lvl, data_set_fldr, detection_time, and fabricated timeout_time in HomeApp", `legacy/client_home.py:102-175,569-611`, `legacy/query_mod.py:1146-1185,1314-1325`

**Rule:** Only an `Admin` may configure recognition similarity thresholds, anti-spoofing thresholds, stability-lock duration (~0.5–1s), per-person scan cooldown (default 60s), Guard Undo window (default 30s), Kiosk photo display toggle, and day-boundary rollover time (default `04:00`).

- Given a `Guard` is signed into a `Kiosk`, when they view Kiosk controls, then recognition thresholds, anti-spoof thresholds, cooldown, undo window, and rollover time are not editable.
- Given an `Admin` updates the per-person cooldown from 60s to 90s in Settings, when the change is saved, then active `Kiosks` enforce the 90s cooldown and the change is recorded in the `Audit Log`.

### FR-003 · Manual Encode and Re-Encode of local encodings.pickle

Retired: 2026-12-04, replaced by transactional PostgreSQL pgvector embeddings (R1 Q1)
Parent: BR-001 · Actor: none
Evidence: `legacy/client_home.py:222-240,553-568`, `legacy/face_recog_mod.py:52-60,222-315`, `legacy/splash_screen.py:46,56-58` · Confidence: observed

**Rule:** Operators manually delete and rebuild `encodings.pickle` from local `DataSet/` image folders before attendance recognition can match updated enrollment photos.

### FR-004 · Guided alignment zone with YuNet stability lock and multi-face guard

Parent: BR-001 · Actor: Person · Process: [campus-attendance T2](../process/campus-attendance.md#to-be)
Source: R1 Q1 · Legacy: changed from "3-second MediaPipe FaceMesh single-face dwell box with silent camera freeze", `legacy/face_recog_mod.py:41,168-220`, `legacy/query_mod.py:1159`

**Rule:** The `Kiosk` streams frames over WebSocket for continuous `YuNet` tracking inside a guided alignment zone, triggering recognition after a steady ~0.5–1s stability lock; if two or more faces enter the alignment zone, locking pauses with `"One person at a time"`, and if the face leaves the zone before lock completes, the timer resets cleanly.

- Given one `Person` holds their face steady inside the guided alignment zone for the stability-lock duration, when the lock completes, then the `Kiosk` submits the stabilized frame to the Recognition Backend for anti-spoofing and matching.
- Given two faces appear simultaneously inside the alignment zone, when `YuNet` detects both faces, then the stability lock pauses and displays `"One person at a time"` until only one face remains.
- Given a `Person` moves out of the alignment zone before the stability lock finishes, when `YuNet` loses the aligned face, then the lock timer resets to zero.

### FR-005 · Passive anti-spoofing, 512-d pgvector matching, consent/status filtering, and Scan Events

Parent: BR-001 · Actor: Recognition Backend · Process: [campus-attendance T3](../process/campus-attendance.md#to-be)
Source: R1 Q1 · Legacy: changed from "128-d dlib matching over encodings.pickle with no anti-spoofing, no IsActive check, and silent unknown face resume", `legacy/face_recog_mod.py:101-145`, `legacy/client_face_recog.py:260-275`, `legacy/query_mod.py:291,332,373,850,890,933`

**Rule:** On a stabilized frame, the Recognition Backend runs single-shot `facenox` passive anti-spoofing, extracts an `AuraFace` 512-d embedding, and searches `pgvector` HNSW filtered to active `Person` records with a valid `Consent Record` and matching `model_version`. Spoof attempts, unrecognized faces, and inactive people are blocked from attendance, logged as `Scan Events` (`spoof_detected`, `unknown_face`, `inactive_person`) with 5-second deduplication suppression, shown non-accusing Kiosk prompts, and spoof events push live alert badges to `Guard`/`Admin`.

- Given `facenox` flags a spoof attempt, when verification runs, then no `Attendance Record` is written, a `Scan Event` (`spoof_detected`, scores only, no raw snapshot by default) is logged subject to 5s dedup, the `Kiosk` shows `"Verification failed — adjust lighting or see Guard"`, and a live spoof alert badge is pushed to `Guard` and `Admin`.
- Given a real face has no match above the similarity threshold, when matching runs, then a `Scan Event` (`unknown_face`, 5s dedup) is logged and the `Kiosk` displays `"Not recognized — see Guard"`.
- Given a face matches an archived or inactive `Person`, when matching runs, then no `Attendance Record` is created, a `Scan Event` (`inactive_person`, 5s dedup) is logged, and the `Kiosk` displays `"Not currently enrolled — see Guard"`.
- Given an active `Person` has no valid `Consent Record` (or has withdrawn consent), when matching runs, then biometric attendance is refused and the `Kiosk` directs them to `Manual Check-In`.
- Given ONNX inference or PostgreSQL fails mid-request, when the error occurs, then the transaction rolls back with no partial writes, logs a diagnostic error, and prompts retry or `Manual Check-In`.

### FR-006 · Instant auto-log confirmation and 30-second audited Guard Undo

Parent: BR-001 · Actor: Guard · Process: [campus-attendance T4, T5, T6](../process/campus-attendance.md#to-be)
Source: R1 Q1, R1 Q2 · Legacy: changed from "3-second pre-commit Cancel window with zero audit trail and un-locked Return button", `legacy/client_face_recog.py:123-138,210-291,306-314`

**Rule:** Verified scans log immediately with an instant confirmation card on the `Kiosk` and open a post-log **Guard Undo** window (default 30s). Tapping Undo opens a 1-tap preset reason picker (`"Wrong person matched"`, `"Accidental scan"`, `"Other..."`), never hard-deletes the row—marking a check-in `voided` or reverting a check-out's `time_out` to `NULL`—and appends a mandatory entry to the `Audit Log`.

- Given a `Person` is verified at a `Kiosk`, when the `Attendance Record` is persisted, then the confirmation card displays immediately alongside a 30-second Undo action (directly accessible in `Attended` mode, or behind `Operator` re-auth in `Unattended` mode).
- Given a `Guard` clicks Undo within 30 seconds of a check-in and selects `"Wrong person matched"`, when Undo executes, then the `Attendance Record` status becomes `voided` (not deleted) and an `Audit Log` entry records the `Guard`, timestamp, reason, and before/after state.
- Given a `Guard` clicks Undo within 30 seconds of a check-out and selects `"Accidental scan"`, when Undo executes, then `time_out` reverts to `NULL`, the session returns to `open`, and an `Audit Log` entry is appended.

### FR-007 · Multi-session Attendance Record persistence with cooldown and Kiosk mode rules

Parent: BR-001 · Actor: Recognition Backend · Process: [campus-attendance T4](../process/campus-attendance.md#to-be)
Source: R1 Q1 · Legacy: changed from "single-session per-category tbl_*_attendance rows with repeated time_out overwrites and no cooldown", `legacy/client_face_recog.py:295-303`, `legacy/query_mod.py:284-408`, `legacy/Database/seeku_database_schema.sql:28-38,82-92,132-142`

**Rule:** The Recognition Backend persists attendance in a single unified multi-session `Attendance Record` table, enforcing a configurable per-person cooldown (default 60s) and `Kiosk` mode (`Auto`, `Check-In`, or `Check-Out`): `Auto` opens a new session or closes an open one; dedicated `Check-In` with an already-open session (post-cooldown) marks the stale session `missed_checkout` (`time_out = NULL`) and opens a fresh session with a Guard notice; dedicated `Check-Out` with no open session rejects with `"No active check-in found — see Guard"`.

- Given a `Person` scanned in 20 seconds ago (within the 60s cooldown), when they present at any `Kiosk` again, then the scan is ignored with `"Already recorded just now"` and no row is mutated.
- Given a `Person` has an open session from earlier in the day (past cooldown) and scans at a dedicated `Check-In` `Kiosk`, when the scan commits, then the prior session is marked `missed_checkout` (`time_out = NULL`), a new `open` session is created, and a Guard notice is displayed.
- Given a `Person` has no open session and scans at a dedicated `Check-Out` `Kiosk`, when the scan runs, then no `Attendance Record` is created and the `Kiosk` displays `"No active check-in found — see Guard"`.
- Given a `Person` checks in, checks out, and returns later the same day in `Auto` mode, when they scan again past cooldown, then a second `Attendance Record` session for that date is created without overwriting the first.

### FR-008 · Live Admin dashboard attendance, alert, and exception feed

Parent: BR-001 · Actor: Admin · Process: [campus-attendance T4, E15, E21](../process/campus-attendance.md#to-be)
Source: R1 Q1 · Legacy: changed from "AdminHomeApp present counts and daily tables refreshed only on view navigation", `legacy/admin_home.py:151-215,786-834,1290-1315`, `legacy/query_mod.py:470-494,542-564,608-630,878-970`

**Rule:** The Recognition Backend pushes real-time SSE/WebSocket updates to the `Admin` dashboard whenever an `Attendance Record` is created/updated/undone, a `spoof_detected` `Scan Event` fires, or an offline sync replay parks an **Offline Sync Exception**.

- Given an `Admin` has the live dashboard open, when a `Person` checks in at a `Kiosk`, then today's attendance table and present headcount update automatically without a page refresh.
- Given a `spoof_detected` `Scan Event` is persisted at a `Kiosk`, when the event is emitted, then a live spoof alert badge appears on the `Admin` dashboard identifying the `Kiosk` and timestamp.

### FR-009 · Guard-initiated Manual Check-In at Kiosk

Parent: BR-001 · Actor: Guard · Process: [campus-attendance T5](../process/campus-attendance.md#to-be)
Source: R1 Q1 · Legacy: new

**Rule:** A `Guard` can record a `Manual Check-In` (or Check-Out) at a `Kiosk` by looking up an active `Person` via `Person Identifier` (`LRN`, `STUDENT_NO`, `EMPLOYEE_NO`, `PASS_NO`), name, or QR code—serving permanent non-biometric opt-outs and scan fallbacks. The system blocks inactive/archived people, prompts retry or Walk-in `Visitor` registration for unknown lookups, warns before confirming a duplicate within the 60s cooldown, flags the `Attendance Record` as manual, and records an `Audit Log` entry.

- Given a `Person` opted out of biometrics and provides their `STUDENT_NO`, when the `Guard` confirms `Manual Check-In`, then an `Attendance Record` flagged as manual is persisted, an `Audit Log` entry records the `Guard` and reason, and the 30s Guard Undo window opens.
- Given a `Guard` looks up an archived `Student` in `Manual Check-In`, when lookup runs, then check-in is blocked with `"Not currently enrolled"`.
- Given a `Guard` enters an unknown identifier, when no active `Person` matches, then the `Kiosk` offers retry or direct transition to the Walk-in `Visitor` drawer.
- Given the looked-up `Person` was already logged within the last 60 seconds, when the `Guard` submits `Manual Check-In`, then the `Kiosk` warns of a recent duplicate before allowing confirmation.

### FR-010 · Offline Kiosk zero-PII queue, chronological replay, and Sync Exceptions

Parent: BR-001 · Actor: Kiosk · Process: [campus-attendance T5, T6, E13, E21](../process/campus-attendance.md#to-be)
Source: R1 Q1 · Legacy: new

**Rule:** When the WebSocket/backend connection drops, the `Kiosk` displays `"Kiosk Offline — Reconnecting..."`, halts biometric scanning with exponential-backoff reconnect, and keeps Offline `Manual Check-In` (raw ID/QR/`PASS_NO` entry only) and non-biometric Walk-in `Visitor` queueing available in browser `IndexedDB`. On reconnect, queued entries replay chronologically flagged `offline_queued` with `Audit Log` entries; any entry failing server validation (e.g., unknown or archived ID) parks in an **Offline Sync Exceptions** panel for `Guard`/`Admin` resolution and is never silently dropped.

- Given the network disconnects from a running `Kiosk`, when the WebSocket drops, then biometric scanning stops, `"Kiosk Offline — Reconnecting..."` appears, and the `Guard` can still queue a `Manual Check-In` by raw `STUDENT_NO`/`PASS_NO` or a non-biometric Walk-in `Visitor` in `IndexedDB`.
- Given two valid offline entries and one entry with a mistyped ID were queued, when connectivity restores, then the two valid entries persist in chronological order flagged `offline_queued` with `Audit Log` records, and the invalid entry appears in **Offline Sync Exceptions** for `Guard`/`Admin` resolution.

### FR-011 · Opt-in Visitor biometric consent and instant pgvector indexing

Parent: BR-002 · Actor: Guard · Process: [campus-attendance T6](../process/campus-attendance.md#to-be)
Source: R1 Q1 · Legacy: changed from "mandatory single-frame Visitor snapshot requiring face_locations before form entry", `legacy/client_camera_app.py:188-204`

**Rule:** Biometric enrollment for a walk-in `Visitor` is strictly opt-in behind an explicit `Consent Record` (automatically requiring Guardian Consent when `age < 18`). When opted in online, captured photo(s) pass `YuNet` quality validation and are indexed immediately as 512-d `AuraFace` embeddings in `pgvector` so the `Visitor` can check out by face; when declined, lacking Guardian Consent, or offline, photo capture is skipped and a `PASS_NO` enables `Manual Check-In` check-out.

- Given a walk-in `Visitor` declines biometric processing (or is under 18 without Guardian Consent), when the `Guard` registers them, then photo capture is skipped, no embeddings are stored, and a `PASS_NO` is issued for `Manual Check-In` check-out.
- Given an adult walk-in `Visitor` grants explicit biometric consent and captures valid photo(s), when registration commits, then their 512-d embedding is immediately searchable in `pgvector` for same-day facial check-out without any manual re-encoding.
- Given a captured Visitor photo fails `YuNet` face quality validation, when the `Guard` attempts to continue, then inline feedback prompts a retake without leaving orphan temporary files on disk.

### FR-012 · Search-before-create Walk-in Visitor registration and atomic check-in

Parent: BR-002 · Actor: Guard · Process: [campus-attendance T6](../process/campus-attendance.md#to-be)
Source: R1 Q1 · Legacy: changed from "un-deduplicated AddVisitorApp with 32-bit int contact overflow, 4-field PK lookup, and non-atomic image rename", `legacy/client_add_visitor.py:204-281`, `legacy/query_mod.py:138-182,410-419`, `legacy/Database/seeku_database_schema.sql:114-125`

**Rule:** The Walk-in `Visitor` drawer searches active `Visitor` records before allowing new creation so returning visitors are reused. New `Visitor` creation stores contact info as text (never 32-bit `INT`), captures purpose/host and `PASS_NO`, and atomically persists the `Visitor`, `Person Identifier`, optional `Consent Record` and `pgvector` embeddings, and initial `Attendance Record` check-in in a single PostgreSQL transaction (or queues a non-biometric entry in `IndexedDB` while offline).

- Given an active returning `Visitor` already exists, when the `Guard` enters their name or phone number in the Walk-in `Visitor` drawer, then the existing `Visitor` profile is surfaced for reuse and check-in without creating a duplicate `Person` row.
- Given a new `Visitor` enters a 10- or 11-digit Philippine mobile number (e.g., `09171234567`), when registration submits, then the contact number is stored accurately as text alongside purpose/host and `PASS_NO`.
- Given the PostgreSQL transaction fails while persisting a new `Visitor` and initial check-in, when the error occurs, then neither the `Visitor` row, embeddings, nor `Attendance Record` are partially committed.

### FR-013 · Scheduled idempotent day-boundary missed-checkout sweep

Parent: BR-003 · Actor: Recognition Backend · Process: [campus-attendance T7](../process/campus-attendance.md#to-be)
Source: R1 Q1 · Legacy: changed from "login-triggered non-transactional turnin_report() fabricating 10:30:00 time_out and truncating tbl_*_attendance into tbl_*_report", `legacy/login_app.py:136,263-275`, `legacy/query_mod.py:1026-1123,1158,1358-1368`

**Rule:** A scheduled idempotent job runs daily at the configured day boundary (default `04:00`)—plus a catch-up run on server startup—to update all prior-day open `Attendance Records` (`status = 'open' AND time_out IS NULL`) to `status = 'missed_checkout'` while keeping `time_out = NULL` and never truncating or duplicating rows into separate report tables.

- Given three prior-day `Attendance Records` remain `open` with `time_out = NULL`, when the `04:00` sweep executes, then all three transition to `missed_checkout` with `time_out` still `NULL`.
- Given the server was powered off at `04:00` and restarts at `06:15`, when startup completes, then the catch-up sweep finalizes all prior-day open records automatically.
- Given the sweep runs twice for the same day boundary, when the second run executes, then zero additional rows are modified.

---

## Non-functional

### NFR-001 · Password hashing, session security, and server-side progressive lockout

Category: Authentication and credentials
Parent: system-wide · Actor: Operator
Source: R1 Q3 · Legacy: changed from "plaintext tbl_user.password, seeded user/admin default, empty DB credentials, and bypassable 15s local lockout", violated at `legacy/Database/seeku_database_schema.sql:102`, `legacy/query_mod.py:12-15,28,634,1005-1006`, `legacy/login_app.py:34,218-261`

**Rule:** `Operator` passwords are validated against NIST SP 800-63B / OWASP ASVS controls and stored exclusively as Argon2id hashes (never searchable or plaintext, with no hardcoded default credentials). Authentication uses PostgreSQL-backed `HttpOnly`/`SameSite`/`Secure` cookie sessions: idle `Admin`/`Registrar` sessions expire after 30 minutes, while activated `Kiosk` station sessions remain alive up to 16 hours. Five consecutive failed logins trigger server-side progressive lockout (`30s → 2m → 5m → 15m` backoff), with manual `Admin` unlock available.

- Given two `Operators` choose the same password, when both are stored, then their Argon2id hashes differ and neither plaintext password appears in database queries or logs.
- Given an attacker fails login 5 consecutive times and restarts the browser, when they attempt a 6th login immediately, then the server still enforces the lockout window.
- Given an `Admin` dashboard tab is idle for 31 minutes, when a request is sent, then the session is rejected with HTTP 401 and requires sign-in, while an active `Kiosk` continues scanning throughout a 16-hour shift.

### NFR-002 · Kiosk fullscreen lock and RBAC access boundary

Category: Authentication and credentials
Parent: BR-001 · Actor: Guard, Admin
Source: R1 Q1, R1 Q3 · Legacy: changed from "un-locked Return button exiting attendance and hardcoded role routing", violated at `legacy/client_face_recog.py:306-309`, `legacy/client_cam.py:240-248`

**Rule:** Access to Kiosk activation, Guard rail actions, and Admin settings is enforced server-side via RBAC (`Admin`, `Registrar`, `Guard` presets plus per-`Operator` toggles). Exiting fullscreen Kiosk mode, switching Kiosk mode (`Auto`/`Check-In`/`Check-Out`), or invoking Guard actions (`Undo`, `Manual Check-In`, Walk-in `Visitor`) on an `Unattended` `Kiosk` requires `Operator` password/PIN re-authentication.

- Given a `Kiosk` is in `Attended` mode, when the `Guard` taps Undo or `Manual Check-In`, then the action opens immediately, whereas attempting to exit fullscreen or switch Kiosk mode prompts for `Operator` re-authentication.
- Given a `Kiosk` is in `Unattended` mode, when someone taps `Manual Check-In` or Undo, then the action is blocked until an authorized `Operator` re-authenticates.

### NFR-003 · Transactional biometric storage, explicit consent, and privacy-first Kiosk display

Category: Personal and biometric data
Parent: BR-001 · Actor: Recognition Backend, Kiosk
Source: R1 Q1, R1 Q2 · Legacy: changed from "unencrypted local encodings.pickle and DataSet photos with no consent tracking and unrestricted PII display", violated at `legacy/face_recog_mod.py:52-60,228-262`, `legacy/Database/seeku_database_schema.sql`, `legacy/client_face_recog.py:219-256`

**Rule:** Face embeddings (`vector(512)` tagged with `model_version`) are stored exclusively in PostgreSQL `pgvector` accessible only to the Recognition Backend and require an active `Consent Record` (with Guardian Consent when `age < 18`) prior to enrollment. On a verified match, the public `Kiosk` confirmation card shows only the `Person`'s full name, attendance status/timestamp, and—if enabled by an `Admin` toggle (default on)—their enrollment photo; `LRN`, `date_of_birth`, and contact information are never displayed on a `Kiosk` screen.

- Given an `Admin` disables the Kiosk photo toggle for hallway privacy, when a `Person` scans in, then the confirmation card shows only their name, status, and timestamp with no photo and no `LRN`.
- Given a `Person` is under 18 without a recorded Guardian Consent, when biometric enrollment is attempted, then the backend refuses to store face embeddings.

### NFR-004 · Zero-PII browser offline storage and snapshot-free Scan Events

Category: Personal and biometric data
Parent: BR-001 · Actor: Kiosk, Recognition Backend
Source: R1 Q1 · Legacy: new

**Rule:** Under RA 10173 data minimization, an offline `Kiosk` never caches the school roster, names, photos, `LRN`s, or embeddings in browser storage—only unsynced raw `Manual Check-In` identifiers (`STUDENT_NO`/`PASS_NO`/QR) and pending non-biometric Walk-in `Visitor` payloads in `IndexedDB`, which are cleared immediately upon confirmed server sync. `Scan Events` persist only event type, `Kiosk` ID, timestamp, and model scores with no raw camera frame snapshots by default.

- Given a `Kiosk` has synced 50 scans and goes offline, when browser `IndexedDB` and `localStorage` are inspected, then zero roster entries, face embeddings, or `LRN` values are present.
- Given a `spoof_detected` or `unknown_face` `Scan Event` is persisted with default settings, when the database row and disk storage are inspected, then no raw frame image is stored.

### NFR-005 · Immutable append-only Audit Log for attendance mutations and Kiosk controls

Category: Auditability
Parent: system-wide · Actor: Operator, Recognition Backend
Source: R1 Q1 · Legacy: changed from "zero audit columns or history tables; un-audited Cancel, overwrites, and TRUNCATE", violated at `legacy/Database/seeku_database_schema.sql`, `legacy/client_face_recog.py:312-314`, `legacy/query_mod.py:306,347,388,1046-1123`

**Rule:** Every `Manual Check-In`, Guard Undo (`voided` or `time_out` revert), offline queue replay, **Offline Sync Exception** resolution, and Kiosk/settings configuration change appends an immutable `Audit Log` record capturing acting `Operator`, UTC timestamp, mandatory reason, and before/after values. Application database roles cannot `UPDATE` or `DELETE` `Audit Log` rows.

- Given a `Guard` performs an Undo or `Manual Check-In`, when the mutation commits, then a matching `Audit Log` row exists with actor, timestamp, reason, and before/after JSON payload.
- Given a database query from the application role attempts to `UPDATE` or `DELETE` an `Audit Log` row, when executed, then PostgreSQL rejects the statement.

### NFR-006 · Automated purge of Visitor opt-in biometrics and Scan Events; statutory retention for attendance and audit logs

Category: Retention and deletion
Parent: system-wide · Actor: Recognition Backend
Source: R1 Q5 · Legacy: changed from "no retention or deletion jobs anywhere in legacy system", violated at `legacy/login_app.py:136-137`

**Rule:** Scheduled retention jobs automatically purge expired opt-in `Visitor` biometric embeddings and photos after 30 days by default (Admin-configurable 7–90 days) while retaining the non-biometric visit log, and purge `Scan Events` after 90 days by default (Admin-configurable 30–365 days). `Attendance Records` and `Audit Log` entries have no automatic deletion in v1 pending statutory records-disposition research (`D1`).

- Given an opt-in `Visitor`'s last visit was 31 days ago under the 30-day default, when the daily purge job runs, then their `face_embeddings` and enrollment photo are deleted while their `Attendance Record` visit history remains intact.
- Given a `Scan Event` is 91 days old under the 90-day default, when the retention job runs, then the `Scan Event` is deleted while `Attendance Records` and `Audit Log` rows of the same age remain untouched.

### NFR-007 · Self-hosted cross-platform monolith and browser Kiosk runtime

Category: Environment
Parent: system-wide · Actor: Kiosk, Recognition Backend
Source: ADR 0001, ADR 0002, ADR 0003, R1 Q1 · Legacy: changed from "Windows-only Python 3.10 PyInstaller .exe with hand-compiled dlib, DirectShow, and SQL Server Express", `legacy/README.md:4,17-64`, `legacy/seeku_spec.spec:5-42`, `legacy/query_mod.py:10-15`, `legacy/face_recog_mod.py:72`

**Rule:** FaceRecog runs as a single self-hosted Rust monolith (`axum` + `ort` + `sqlx`) serving the built React/TypeScript SPA alongside PostgreSQL + `pgvector` via Docker Compose on commodity x86_64 CPU-only hardware (Linux, Windows, or macOS), with ONNX models (`YuNet`, `AuraFace`, `facenox`) fetched via `facerecog models download` (never committed to Git). `Kiosks` run in modern desktop/tablet browsers supporting `getUserMedia`, WebSocket, and `IndexedDB` over LAN/HTTPS.

- Given a fresh Linux or Windows host with Docker and no NVIDIA GPU, when the operator runs `facerecog models download` and starts the stack, then the backend, PostgreSQL + `pgvector`, and browser Kiosk operate without Python, `dlib`, or Windows-only drivers.

### NFR-008 · CPU-first recognition latency and concurrent Kiosk throughput

Category: Environment
Parent: BR-001 · Actor: Recognition Backend
Source: ADR 0003, R1 Q4 · Legacy: new

**Rule:** On the CPU-only baseline host (AMD Ryzen 7 7730U or equivalent) with 5,000 enrolled `Person` records, post-stability-lock recognition-to-confirmation latency (`facenox` + `AuraFace` + `pgvector` HNSW search + `Attendance Record` commit) is ≤ 500 ms at p95 while supporting at least 4 concurrent active `Kiosks`.

- Given 5,000 active enrolled `Person` embeddings in `pgvector` and 4 concurrent `Kiosks` streaming frames on the baseline CPU host, when a 100-scan benchmark runs, then p95 post-lock confirmation latency is ≤ 500 ms with zero dropped transactions.

### NFR-009 · Greenfield launch with zero legacy SeekU database migration

Category: Migration
Parent: system-wide · Actor: Admin
Source: R1 Q6 · Legacy: new

**Rule:** FaceRecog deploys greenfield with zero automated migration from legacy SeekU SQL Server tables (`tbl_student`, `tbl_personnel`, `tbl_visitor`, `tbl_*_attendance`, `tbl_*_report`) or `DataSet/` photos. `legacy/` remains read-only historical evidence only; schools onboard rosters through FaceRecog's own Person Lifecycle enrollment and consent flows.

- Given a new FaceRecog installation, when database migrations initialize, then no SQL Server driver, legacy import job, or unconsented `DataSet/` ingestion path is required or executed.

---

## Decisions

| # | Decision | Resolve by | Recommendation |
| --- | --- | --- | --- |
| D1 | Statutory retention periods and disposition workflows for `Attendance Records` and `Audit Log` under DepEd, CSC, and NPC RA 10173 schedules (`NFR-006`) | Research | Retain indefinitely with no automatic deletion in v1 until verified against official DepEd / CSC / NPC records disposition schedules |
