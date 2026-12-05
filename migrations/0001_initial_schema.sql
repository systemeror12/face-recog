-- FR-6 (T1): initial Campus Attendance Monitoring schema.
--
-- Greenfield schema (NFR-009): nothing here reads, mirrors, or imports legacy
-- SeekU SQL Server tables or DataSet/ photos.
--
-- Conventions:
--   * Primary keys are UUIDs from gen_random_uuid(), except the Audit Log,
--     which uses a BIGINT identity so append order is explicit.
--   * Closed value sets are TEXT columns with CHECK constraints (lower snake
--     case), except Person Identifier types, which keep the glossary spelling.
--   * All timestamps are TIMESTAMPTZ and stored in UTC.
--
-- Reserved follow-up migrations stacked on this one:
--   0002 (FR-7 / T2): Audit Log append-only trigger and application role grants.
--   0003 (FR-9 / T3): Operator auth additions, if any.

CREATE EXTENSION IF NOT EXISTS vector;

-- Shared trigger function that keeps updated_at current on mutable tables.
CREATE FUNCTION set_updated_at() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    NEW.updated_at := now();
    RETURN NEW;
END;
$$;

-- ---------------------------------------------------------------------------
-- Operators: staff login accounts (distinct from a Person). NFR-001, NFR-002.
-- ---------------------------------------------------------------------------
CREATE TABLE operators (
    id                    UUID        PRIMARY KEY DEFAULT gen_random_uuid(),
    username              TEXT        NOT NULL,
    display_name          TEXT        NOT NULL,
    role_preset           TEXT        NOT NULL,
    -- Per-Operator permission toggles layered over the role preset,
    -- for example {"kiosk.activate": true, "reports.export": false}.
    permissions           JSONB       NOT NULL DEFAULT '{}'::jsonb,
    -- Argon2id PHC strings. Never plaintext.
    password_hash         TEXT        NOT NULL,
    -- Optional 6-digit Kiosk re-authentication PIN, also Argon2id (FR-1 D2).
    pin_hash              TEXT,
    -- Progressive lockout state shared by password and PIN attempts
    -- (5 failures, then 30s -> 2m -> 5m -> 15m).
    failed_login_attempts INTEGER     NOT NULL DEFAULT 0,
    lockout_tier          SMALLINT    NOT NULL DEFAULT 0,
    locked_until          TIMESTAMPTZ,
    is_active             BOOLEAN     NOT NULL DEFAULT TRUE,
    last_login_at         TIMESTAMPTZ,
    created_at            TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at            TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT operators_username_not_blank CHECK (length(btrim(username)) > 0),
    CONSTRAINT operators_username_length CHECK (length(username) <= 64),
    CONSTRAINT operators_display_name_not_blank CHECK (length(btrim(display_name)) > 0),
    CONSTRAINT operators_role_preset_valid CHECK (role_preset IN ('admin', 'registrar', 'guard')),
    CONSTRAINT operators_permissions_is_object CHECK (jsonb_typeof(permissions) = 'object'),
    CONSTRAINT operators_password_hash_not_blank CHECK (length(password_hash) > 0),
    CONSTRAINT operators_failed_login_attempts_non_negative CHECK (failed_login_attempts >= 0),
    CONSTRAINT operators_lockout_tier_non_negative CHECK (lockout_tier >= 0)
);

CREATE UNIQUE INDEX operators_username_lower_key ON operators (lower(username));

CREATE TRIGGER operators_set_updated_at
    BEFORE UPDATE ON operators
    FOR EACH ROW EXECUTE FUNCTION set_updated_at();

-- ---------------------------------------------------------------------------
-- Institution Profile: single-row school identity, regulatory preset, and
-- Admin-only Kiosk settings (FR-002, NFR-006). Seeded below with defaults.
-- ---------------------------------------------------------------------------
CREATE TABLE institution_profile (
    id                              SMALLINT    PRIMARY KEY DEFAULT 1,
    school_name                     TEXT        NOT NULL DEFAULT '',
    address                         TEXT        NOT NULL DEFAULT '',
    -- Relative path of the uploaded logo inside the mounted media volume.
    logo_path                       TEXT,
    regulatory_preset               TEXT        NOT NULL DEFAULT 'deped_k12',
    -- Daily Attendance Status TARDY cutoff.
    tardy_cutoff                    TIME,
    -- Day-boundary rollover for the missed-checkout sweep (FR-013).
    day_rollover_time               TIME        NOT NULL DEFAULT '04:00',
    -- Recognition thresholds. Provisional defaults, tuned with the model stack.
    recognition_similarity_threshold REAL       NOT NULL DEFAULT 0.5,
    anti_spoof_threshold            REAL        NOT NULL DEFAULT 0.5,
    stability_lock_ms               INTEGER     NOT NULL DEFAULT 750,
    scan_cooldown_seconds           INTEGER     NOT NULL DEFAULT 60,
    undo_window_seconds             INTEGER     NOT NULL DEFAULT 30,
    kiosk_photo_display             BOOLEAN     NOT NULL DEFAULT TRUE,
    -- Retention windows (NFR-006).
    visitor_biometric_retention_days INTEGER    NOT NULL DEFAULT 30,
    scan_event_retention_days       INTEGER     NOT NULL DEFAULT 90,
    -- DepEd DO 003 Compliance Gate (FR-001, FR-1 D1). The checklist holds the
    -- four Admin-attested items, each with a date and reference.
    do003_gate_enforced             BOOLEAN     NOT NULL DEFAULT FALSE,
    do003_checklist                 JSONB       NOT NULL DEFAULT '{}'::jsonb,
    updated_by_operator_id          UUID        REFERENCES operators (id),
    created_at                      TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at                      TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT institution_profile_singleton CHECK (id = 1),
    CONSTRAINT institution_profile_regulatory_preset_valid
        CHECK (regulatory_preset IN ('deped_k12', 'ched_higher_ed', 'mixed_shs_college')),
    CONSTRAINT institution_profile_similarity_range
        CHECK (recognition_similarity_threshold > 0 AND recognition_similarity_threshold < 1),
    CONSTRAINT institution_profile_anti_spoof_range
        CHECK (anti_spoof_threshold > 0 AND anti_spoof_threshold < 1),
    CONSTRAINT institution_profile_stability_lock_range CHECK (stability_lock_ms BETWEEN 500 AND 1000),
    CONSTRAINT institution_profile_cooldown_positive CHECK (scan_cooldown_seconds > 0),
    CONSTRAINT institution_profile_undo_window_positive CHECK (undo_window_seconds > 0),
    CONSTRAINT institution_profile_visitor_retention_range
        CHECK (visitor_biometric_retention_days BETWEEN 7 AND 90),
    CONSTRAINT institution_profile_scan_event_retention_range
        CHECK (scan_event_retention_days BETWEEN 30 AND 365),
    CONSTRAINT institution_profile_do003_checklist_is_object
        CHECK (jsonb_typeof(do003_checklist) = 'object')
);

CREATE TRIGGER institution_profile_set_updated_at
    BEFORE UPDATE ON institution_profile
    FOR EACH ROW EXECUTE FUNCTION set_updated_at();

INSERT INTO institution_profile (id) VALUES (1);

-- ---------------------------------------------------------------------------
-- Kiosks: named fullscreen scanning stations (FR-001, NFR-002).
-- ---------------------------------------------------------------------------
CREATE TABLE kiosks (
    id           UUID        PRIMARY KEY DEFAULT gen_random_uuid(),
    name         TEXT        NOT NULL,
    mode         TEXT        NOT NULL DEFAULT 'auto',
    lock_mode    TEXT        NOT NULL DEFAULT 'attended',
    is_active    BOOLEAN     NOT NULL DEFAULT TRUE,
    last_seen_at TIMESTAMPTZ,
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT kiosks_name_not_blank CHECK (length(btrim(name)) > 0),
    CONSTRAINT kiosks_mode_valid CHECK (mode IN ('auto', 'check_in', 'check_out')),
    CONSTRAINT kiosks_lock_mode_valid CHECK (lock_mode IN ('attended', 'unattended'))
);

CREATE UNIQUE INDEX kiosks_name_lower_key ON kiosks (lower(name));

CREATE TRIGGER kiosks_set_updated_at
    BEFORE UPDATE ON kiosks
    FOR EACH ROW EXECUTE FUNCTION set_updated_at();

-- ---------------------------------------------------------------------------
-- Sessions: PostgreSQL-backed Operator cookie sessions (NFR-001).
-- The cookie carries a random token; only its SHA-256 digest is stored.
-- Dashboard sessions expire after 30 minutes idle; Kiosk sessions live up to
-- 16 hours. One live session per Kiosk (takeover revokes the prior one).
-- ---------------------------------------------------------------------------
CREATE TABLE sessions (
    id           UUID        PRIMARY KEY DEFAULT gen_random_uuid(),
    token_hash   BYTEA       NOT NULL,
    operator_id  UUID        NOT NULL REFERENCES operators (id) ON DELETE CASCADE,
    session_kind TEXT        NOT NULL,
    kiosk_id     UUID        REFERENCES kiosks (id) ON DELETE CASCADE,
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    last_seen_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    -- Idle deadline, pushed forward on activity.
    idle_expires_at     TIMESTAMPTZ NOT NULL,
    -- Hard deadline that activity never extends.
    absolute_expires_at TIMESTAMPTZ NOT NULL,
    revoked_at   TIMESTAMPTZ,
    CONSTRAINT sessions_token_hash_length CHECK (octet_length(token_hash) = 32),
    CONSTRAINT sessions_kind_valid CHECK (session_kind IN ('dashboard', 'kiosk')),
    CONSTRAINT sessions_kiosk_matches_kind CHECK ((session_kind = 'kiosk') = (kiosk_id IS NOT NULL)),
    CONSTRAINT sessions_idle_before_absolute CHECK (idle_expires_at <= absolute_expires_at)
);

CREATE UNIQUE INDEX sessions_token_hash_key ON sessions (token_hash);
CREATE INDEX sessions_operator_id_idx ON sessions (operator_id);
CREATE INDEX sessions_absolute_expires_at_idx ON sessions (absolute_expires_at);
CREATE UNIQUE INDEX sessions_one_live_per_kiosk
    ON sessions (kiosk_id) WHERE kiosk_id IS NOT NULL AND revoked_at IS NULL;

-- ---------------------------------------------------------------------------
-- People: Students, Personnel, and Visitors keyed by internal UUID.
-- ---------------------------------------------------------------------------
CREATE TABLE people (
    id                    UUID        PRIMARY KEY DEFAULT gen_random_uuid(),
    person_type           TEXT        NOT NULL,
    personnel_subtype     TEXT,
    academic_level        TEXT,
    given_name            TEXT        NOT NULL,
    middle_name           TEXT,
    family_name           TEXT        NOT NULL,
    name_suffix           TEXT,
    sex                   TEXT,
    date_of_birth         DATE,
    -- Free-text contact info, never a 32-bit integer (FR-012).
    contact_info          TEXT,
    -- Relative path of the UUID-named enrollment photo in the media volume.
    enrollment_photo_path TEXT,
    status                TEXT        NOT NULL DEFAULT 'active',
    archived_at           TIMESTAMPTZ,
    created_at            TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at            TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT people_person_type_valid CHECK (person_type IN ('student', 'personnel', 'visitor')),
    CONSTRAINT people_personnel_subtype_valid
        CHECK (personnel_subtype IS NULL OR personnel_subtype IN ('faculty', 'non_teaching')),
    CONSTRAINT people_personnel_subtype_only_for_personnel
        CHECK (personnel_subtype IS NULL OR person_type = 'personnel'),
    CONSTRAINT people_academic_level_valid
        CHECK (academic_level IS NULL OR academic_level IN ('elementary', 'jhs', 'shs', 'college')),
    CONSTRAINT people_academic_level_only_for_students
        CHECK (academic_level IS NULL OR person_type = 'student'),
    CONSTRAINT people_given_name_not_blank CHECK (length(btrim(given_name)) > 0),
    CONSTRAINT people_family_name_not_blank CHECK (length(btrim(family_name)) > 0),
    CONSTRAINT people_sex_valid CHECK (sex IS NULL OR sex IN ('male', 'female')),
    CONSTRAINT people_status_valid CHECK (status IN ('active', 'inactive', 'archived')),
    CONSTRAINT people_archived_at_matches_status CHECK ((status = 'archived') = (archived_at IS NOT NULL))
);

CREATE INDEX people_name_search_idx ON people (lower(family_name), lower(given_name));
CREATE INDEX people_person_type_status_idx ON people (person_type, status);

CREATE TRIGGER people_set_updated_at
    BEFORE UPDATE ON people
    FOR EACH ROW EXECUTE FUNCTION set_updated_at();

-- ---------------------------------------------------------------------------
-- Person Identifiers: typed external IDs, never the primary key.
-- LRN is Sensitive Personal Information and is masked in the UI.
-- ---------------------------------------------------------------------------
CREATE TABLE person_identifiers (
    id               UUID        PRIMARY KEY DEFAULT gen_random_uuid(),
    person_id        UUID        NOT NULL REFERENCES people (id) ON DELETE CASCADE,
    identifier_type  TEXT        NOT NULL,
    identifier_value TEXT        NOT NULL,
    created_at       TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT person_identifiers_type_valid
        CHECK (identifier_type IN ('LRN', 'STUDENT_NO', 'EMPLOYEE_NO', 'PASS_NO')),
    CONSTRAINT person_identifiers_value_not_blank CHECK (length(btrim(identifier_value)) > 0)
);

CREATE UNIQUE INDEX person_identifiers_type_value_key
    ON person_identifiers (identifier_type, identifier_value);
CREATE INDEX person_identifiers_person_id_idx ON person_identifiers (person_id);

-- ---------------------------------------------------------------------------
-- Consent Records: explicit biometric processing consent (NFR-003).
-- Guardian Consent is mandatory when the Person is a minor. A Person has at
-- most one active (not withdrawn) Consent Record per scope.
-- ---------------------------------------------------------------------------
CREATE TABLE consent_records (
    id                      UUID        PRIMARY KEY DEFAULT gen_random_uuid(),
    person_id               UUID        NOT NULL REFERENCES people (id),
    consent_scope           TEXT        NOT NULL DEFAULT 'biometric_processing',
    granted_at              TIMESTAMPTZ NOT NULL DEFAULT now(),
    privacy_notice_version  TEXT,
    is_minor                BOOLEAN     NOT NULL,
    guardian_name           TEXT,
    guardian_relationship   TEXT,
    guardian_consented_at   TIMESTAMPTZ,
    recorded_by_operator_id UUID        REFERENCES operators (id),
    withdrawn_at            TIMESTAMPTZ,
    withdrawal_reason       TEXT,
    created_at              TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT consent_records_scope_valid CHECK (consent_scope IN ('biometric_processing')),
    CONSTRAINT consent_records_guardian_required_for_minor CHECK (
        NOT is_minor
        OR (guardian_consented_at IS NOT NULL
            AND guardian_name IS NOT NULL
            AND length(btrim(guardian_name)) > 0)
    ),
    CONSTRAINT consent_records_withdrawn_after_granted
        CHECK (withdrawn_at IS NULL OR withdrawn_at >= granted_at),
    -- Lets face_embeddings pin both the Consent Record and its Person.
    CONSTRAINT consent_records_id_person_key UNIQUE (id, person_id)
);

CREATE UNIQUE INDEX consent_records_one_active_per_scope
    ON consent_records (person_id, consent_scope) WHERE withdrawn_at IS NULL;

-- ---------------------------------------------------------------------------
-- Face embeddings: 512-d AuraFace vectors in pgvector only (NFR-003,
-- ADR 0002, ADR 0003). Each embedding is tied to the Consent Record of the
-- same Person that authorized it.
-- ---------------------------------------------------------------------------
CREATE TABLE face_embeddings (
    id                UUID        PRIMARY KEY DEFAULT gen_random_uuid(),
    person_id         UUID        NOT NULL REFERENCES people (id) ON DELETE CASCADE,
    consent_record_id UUID        NOT NULL,
    embedding         vector(512) NOT NULL,
    model_version     TEXT        NOT NULL,
    source_photo_path TEXT,
    -- Set for opt-in Visitor biometrics purged after the retention window.
    expires_at        TIMESTAMPTZ,
    created_at        TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT face_embeddings_model_version_not_blank CHECK (length(btrim(model_version)) > 0),
    CONSTRAINT face_embeddings_consent_same_person
        FOREIGN KEY (consent_record_id, person_id) REFERENCES consent_records (id, person_id)
);

CREATE INDEX face_embeddings_embedding_hnsw_idx
    ON face_embeddings USING hnsw (embedding vector_cosine_ops);
CREATE INDEX face_embeddings_person_id_idx ON face_embeddings (person_id);
CREATE INDEX face_embeddings_model_version_idx ON face_embeddings (model_version);
CREATE INDEX face_embeddings_consent_record_id_idx ON face_embeddings (consent_record_id);
CREATE INDEX face_embeddings_expires_at_idx ON face_embeddings (expires_at) WHERE expires_at IS NOT NULL;

-- ---------------------------------------------------------------------------
-- Attendance Records: one row per campus visit session (FR-006, FR-007,
-- FR-013). Rows are never hard-deleted; Guard Undo marks them voided or
-- reverts time_out.
-- ---------------------------------------------------------------------------
CREATE TABLE attendance_records (
    id                    UUID        PRIMARY KEY DEFAULT gen_random_uuid(),
    person_id             UUID        NOT NULL REFERENCES people (id),
    -- School day the session belongs to, per the day-boundary rollover.
    attendance_date       DATE        NOT NULL,
    time_in               TIMESTAMPTZ NOT NULL,
    time_out              TIMESTAMPTZ,
    status                TEXT        NOT NULL DEFAULT 'open',
    check_in_method       TEXT        NOT NULL,
    check_out_method      TEXT,
    check_in_kiosk_id     UUID        REFERENCES kiosks (id),
    check_out_kiosk_id    UUID        REFERENCES kiosks (id),
    check_in_operator_id  UUID        REFERENCES operators (id),
    check_out_operator_id UUID        REFERENCES operators (id),
    -- Replayed from a Kiosk offline queue (FR-010).
    offline_queued        BOOLEAN     NOT NULL DEFAULT FALSE,
    -- Walk-in Visitor purpose and host for this visit (FR-012).
    visit_purpose         TEXT,
    visit_host            TEXT,
    created_at            TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at            TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT attendance_records_status_valid
        CHECK (status IN ('open', 'closed', 'missed_checkout', 'voided')),
    CONSTRAINT attendance_records_check_in_method_valid CHECK (check_in_method IN ('face', 'manual')),
    CONSTRAINT attendance_records_check_out_method_valid
        CHECK (check_out_method IS NULL OR check_out_method IN ('face', 'manual')),
    CONSTRAINT attendance_records_time_out_after_time_in CHECK (time_out IS NULL OR time_out >= time_in),
    CONSTRAINT attendance_records_closed_has_time_out CHECK (status <> 'closed' OR time_out IS NOT NULL),
    CONSTRAINT attendance_records_open_has_no_time_out
        CHECK (status NOT IN ('open', 'missed_checkout') OR time_out IS NULL),
    CONSTRAINT attendance_records_check_out_method_with_time_out
        CHECK ((time_out IS NULL) = (check_out_method IS NULL))
);

CREATE INDEX attendance_records_person_date_idx ON attendance_records (person_id, attendance_date);
CREATE INDEX attendance_records_date_idx ON attendance_records (attendance_date);
-- At most one open session per Person (FR-007).
CREATE UNIQUE INDEX attendance_records_one_open_per_person
    ON attendance_records (person_id) WHERE status = 'open';

CREATE TRIGGER attendance_records_set_updated_at
    BEFORE UPDATE ON attendance_records
    FOR EACH ROW EXECUTE FUNCTION set_updated_at();

-- ---------------------------------------------------------------------------
-- Scan Events: non-attendance Kiosk security and diagnostic log (FR-005).
-- Event type, Kiosk, timestamp, and model scores only. No raw camera frame,
-- snapshot, image, or Person reference columns (NFR-004).
-- ---------------------------------------------------------------------------
CREATE TABLE scan_events (
    id               UUID        PRIMARY KEY DEFAULT gen_random_uuid(),
    kiosk_id         UUID        NOT NULL REFERENCES kiosks (id),
    event_type       TEXT        NOT NULL,
    occurred_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    anti_spoof_score REAL,
    similarity_score REAL,
    model_version    TEXT,
    CONSTRAINT scan_events_event_type_valid
        CHECK (event_type IN ('spoof_detected', 'unknown_face', 'inactive_person'))
);

CREATE INDEX scan_events_dedup_idx ON scan_events (kiosk_id, event_type, occurred_at DESC);
CREATE INDEX scan_events_occurred_at_idx ON scan_events (occurred_at);

-- ---------------------------------------------------------------------------
-- Offline Sync Exceptions: offline queue entries that failed server
-- validation on replay, parked for Guard or Admin resolution (FR-010).
-- ---------------------------------------------------------------------------
CREATE TABLE offline_sync_exceptions (
    id                            UUID        PRIMARY KEY DEFAULT gen_random_uuid(),
    kiosk_id                      UUID        NOT NULL REFERENCES kiosks (id),
    -- Idempotency key generated by the Kiosk offline queue.
    client_entry_id               UUID        NOT NULL,
    entry_kind                    TEXT        NOT NULL,
    queued_at                     TIMESTAMPTZ NOT NULL,
    received_at                   TIMESTAMPTZ NOT NULL DEFAULT now(),
    queued_by_operator_id         UUID        REFERENCES operators (id),
    payload                       JSONB       NOT NULL,
    failure_code                  TEXT        NOT NULL,
    failure_detail                TEXT,
    status                        TEXT        NOT NULL DEFAULT 'pending',
    resolved_at                   TIMESTAMPTZ,
    resolved_by_operator_id       UUID        REFERENCES operators (id),
    resolution_note               TEXT,
    resolved_attendance_record_id UUID        REFERENCES attendance_records (id),
    CONSTRAINT offline_sync_exceptions_entry_kind_valid
        CHECK (entry_kind IN ('manual_check_in', 'manual_check_out', 'walk_in_visitor')),
    CONSTRAINT offline_sync_exceptions_payload_is_object CHECK (jsonb_typeof(payload) = 'object'),
    CONSTRAINT offline_sync_exceptions_failure_code_not_blank CHECK (length(btrim(failure_code)) > 0),
    CONSTRAINT offline_sync_exceptions_status_valid CHECK (status IN ('pending', 'resolved', 'dismissed')),
    CONSTRAINT offline_sync_exceptions_resolution_matches_status CHECK (
        (status = 'pending') = (resolved_at IS NULL)
        AND (status = 'pending') = (resolved_by_operator_id IS NULL)
    ),
    CONSTRAINT offline_sync_exceptions_client_entry_key UNIQUE (kiosk_id, client_entry_id)
);

CREATE INDEX offline_sync_exceptions_pending_idx
    ON offline_sync_exceptions (received_at) WHERE status = 'pending';

-- ---------------------------------------------------------------------------
-- Audit Log: append-only record of sensitive mutations (NFR-005).
-- Migration 0002 (FR-7) adds the immutability trigger and role grants.
-- ---------------------------------------------------------------------------
CREATE TABLE audit_log (
    id                BIGINT      GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    occurred_at       TIMESTAMPTZ NOT NULL DEFAULT now(),
    -- NULL only for system or CLI actions (for example the day-boundary sweep).
    actor_operator_id UUID        REFERENCES operators (id),
    actor_type        TEXT        NOT NULL,
    action            TEXT        NOT NULL,
    entity_type       TEXT        NOT NULL,
    -- Text so it can hold UUIDs, the Institution Profile singleton id, or
    -- other keys without one foreign key per entity type.
    entity_id         TEXT,
    reason            TEXT        NOT NULL,
    before_state      JSONB,
    after_state       JSONB,
    CONSTRAINT audit_log_actor_type_valid CHECK (actor_type IN ('operator', 'system', 'cli')),
    CONSTRAINT audit_log_operator_actor_has_id
        CHECK (actor_type <> 'operator' OR actor_operator_id IS NOT NULL),
    CONSTRAINT audit_log_action_not_blank CHECK (length(btrim(action)) > 0),
    CONSTRAINT audit_log_entity_type_not_blank CHECK (length(btrim(entity_type)) > 0),
    CONSTRAINT audit_log_reason_not_blank CHECK (length(btrim(reason)) > 0)
);

CREATE INDEX audit_log_occurred_at_idx ON audit_log (occurred_at);
CREATE INDEX audit_log_entity_idx ON audit_log (entity_type, entity_id);
CREATE INDEX audit_log_actor_operator_id_idx ON audit_log (actor_operator_id);
