-- FR-7 (T2): make the Audit Log append-only (NFR-005).
--
-- Two independent guards protect `audit_log`:
--
-- 1. Privileges. The `facerecog_app` role may only SELECT and INSERT rows.
--    UPDATE, DELETE, and TRUNCATE are revoked from it and from PUBLIC, so
--    PostgreSQL rejects them with `insufficient_privilege` (42501).
-- 2. Triggers. Statement-level BEFORE triggers reject UPDATE, DELETE, and
--    TRUNCATE for every role, including the table owner, with
--    `prohibited_sql_statement_attempted` (2F003). Statement-level triggers
--    fire even when no row matches. Only a superuser or the owner can bypass
--    them, and only by explicitly disabling the triggers.
--
-- `facerecog_app` is a NOLOGIN group role. Deployments either grant it to the
-- login role the server uses or switch to it with `SET ROLE facerecog_app`.

-- ---------------------------------------------------------------------------
-- Application role. Roles are cluster-global, while every test creates its own
-- throwaway database on one shared server and runs this migration there. The
-- `pg_roles` check skips the common case, and the exception handler absorbs
-- the race where two databases migrate at once: the loser sees either
-- `duplicate_object` or a `unique_violation` on `pg_authid`.
-- ---------------------------------------------------------------------------
DO $$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'facerecog_app') THEN
        BEGIN
            CREATE ROLE facerecog_app NOLOGIN;
        EXCEPTION
            WHEN duplicate_object OR unique_violation THEN
                NULL;
        END;
    END IF;
END
$$;

-- ---------------------------------------------------------------------------
-- Privileges on existing tables. Later migrations that add tables must grant
-- on them explicitly; there are no default privileges, so a new append-only
-- table never picks up UPDATE or DELETE by accident.
-- ---------------------------------------------------------------------------
GRANT USAGE ON SCHEMA public TO facerecog_app;

GRANT SELECT, INSERT, UPDATE, DELETE ON
    operators,
    institution_profile,
    kiosks,
    sessions,
    people,
    person_identifiers,
    consent_records,
    face_embeddings,
    attendance_records,
    scan_events,
    offline_sync_exceptions
TO facerecog_app;

GRANT USAGE, SELECT ON ALL SEQUENCES IN SCHEMA public TO facerecog_app;

-- Audit Log: read and append only.
REVOKE ALL ON audit_log FROM PUBLIC;
REVOKE ALL ON audit_log FROM facerecog_app;
GRANT SELECT, INSERT ON audit_log TO facerecog_app;

-- ---------------------------------------------------------------------------
-- Immutability triggers.
-- ---------------------------------------------------------------------------
CREATE FUNCTION audit_log_reject_mutation() RETURNS trigger
    LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'audit_log is append-only: % is not allowed', TG_OP
        USING ERRCODE = 'prohibited_sql_statement_attempted';
END;
$$;

CREATE TRIGGER audit_log_reject_update_delete
    BEFORE UPDATE OR DELETE ON audit_log
    FOR EACH STATEMENT EXECUTE FUNCTION audit_log_reject_mutation();

CREATE TRIGGER audit_log_reject_truncate
    BEFORE TRUNCATE ON audit_log
    FOR EACH STATEMENT EXECUTE FUNCTION audit_log_reject_mutation();
