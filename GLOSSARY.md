# Glossary — FaceRecog

Canonical ubiquitous language for FaceRecog (provisional name). Every spec, schema, API, and UI label should use these terms.

**Person**:
An individual tracked by the campus attendance system—either a `Student`, `Personnel`, or `Visitor`—keyed by an internal UUID (`person_id`), with demographics (`sex`, `date_of_birth`) and optional biometric enrollment.
_Avoid_: Client, Member, Subject

**Person Identifier**:
A typed, multi-valued external identifier attached to a `Person` (`LRN`, `STUDENT_NO`, `EMPLOYEE_NO`, or `PASS_NO`), never used as the database primary key; `LRN` is treated as Sensitive Personal Information (SPI) and masked in the UI.
_Avoid_: Primary ID, Natural Key

**Student**:
A `Person` enrolled at an academic `level` (`Elementary`, `JHS`, `SHS`, or `College`) whose campus attendance is monitored and subject to end-of-term archiving.
_Avoid_: Client, Pupil

**Personnel**:
A `Person` employed by the school—subtyped as `Faculty` or `Non-Teaching`—whose campus attendance feeds DTR reporting (never automated appraisal) and remains active across academic terms.
_Avoid_: Staff, Employee, Professor (as top-level category)

**Visitor**:
A non-member `Person` visiting campus who may be registered in advance or as a walk-in at a `Kiosk` (capturing contact info, purpose/host, optional opt-in biometrics with 30-day default purge, and automatic initial check-in).
_Avoid_: Guest

**Placement**:
A `Student`'s academic assignment for a given school year and term, linking to versioned reference tables (`Track`, `Strand`, `Program`, `Section` with `effective_from`/`effective_to`).
_Avoid_: Hardcoded program/section string, Enrollment (ambiguous with biometric enrollment)

**Operator**:
A staff member with a system login account whose permissions start from a role preset (`Admin`, `Registrar`, or `Guard`) and may be customized via granular per-Operator toggles in Settings; distinct from a `Person`.
_Avoid_: User, Account

**Admin**:
The default full-privilege `Operator` role preset with access to people, attendance, reports, operator/permission management, Institution Profile, compliance settings, academic term lifecycle, and the Audit Log.
_Avoid_: System Admin, Superuser

**Registrar**:
The default mid-tier `Operator` role preset managing people, placements, attendance logs, manual corrections, archived records, and reports, without access to operator accounts or security/system settings.
_Avoid_: Staff, Clerk, Moderator

**Guard**:
The default front-line `Operator` role preset scoped to `Kiosk` operations (live scanning, short-window undo, `Manual Check-In` fallback, and walk-in `Visitor` registration).
_Avoid_: Security Guard

**Kiosk**:
A named fullscreen camera scanning station (configured in `Auto`, `Check-In`, or `Check-Out` mode with a lock prompt to exit) that captures faces, runs stability + anti-spoofing + recognition checks, and records attendance.
_Avoid_: Client App, Terminal, Gate

**Attendance Record**:
A single unified record representing one campus visit session (`time_in`, `time_out`, status such as `missed_checkout`) for a `Person` on a given date; a `Person` may have multiple Attendance Records on the same day.
_Avoid_: Daily Attendance vs. Report table split

**Daily Attendance Status**:
A derived view over `Attendance Records` classifying a `Person`'s attendance day as `PRESENT`, `TARDY` (against a school-configured cutoff), `ABSENT`, or `EXCUSED`, with early departure captured as a remark only.
_Avoid_: Duplicate daily summary table

**Report**:
An exported attendance summary document (PDF via Typst, Excel via `rust_xlsxwriter`, or CSV—including SF2-style monthly summaries for K-12/SHS and gate/DTR logs for College/Personnel) generated from filtered Attendance Records.
_Avoid_: Historical attendance table

**Institution Profile**:
Admin-configured school identity and regulatory preset (`DepEd K-12`, `CHED Higher Ed`, or `Mixed SHS + College`), holding school name, address, uploaded logo, attendance cutoffs, and optional DepEd DO 003 compliance metadata.
_Avoid_: Hardcoded school assets, Theme config

**Consent Record**:
An explicit, timestamped record of a `Person`'s authorization for biometric processing (automatically requiring Guardian Consent when `age < 18` and supporting withdrawal), required before face embeddings may be enrolled.
_Avoid_: Implicit consent

**Manual Check-In**:
A Guard-initiated attendance entry at a `Kiosk` via ID/name or QR/pass lookup (serving both non-biometric opt-out and face-scan fallback), flagged distinctly on the `Attendance Record` and logged in the `Audit Log`.
_Avoid_: Override scan, Force log

**Scan Event**:
A persisted non-attendance `Kiosk` security/diagnostic log entry (`spoof_detected`, `unknown_face`, or `inactive_person`) storing timestamp, Kiosk ID, and model scores without raw frame snapshots by default.
_Avoid_: Failed attendance record

**Audit Log**:
An append-only, immutable record of sensitive administrative mutations, attendance overrides, `Manual Check-In` entries, and `Kiosk` undos, capturing acting `Operator`, timestamp, mandatory reason, and before/after values.
_Avoid_: Activity log, System history
