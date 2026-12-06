-- FR-13 (T5): Admin Kiosk settings and the DepEd DO 003 checklist
-- (FR-001, FR-002, NFR-006).
--
-- 1. `school_timezone` holds the IANA time zone the day-boundary rollover
--    and retention windows run in. The application checks names against
--    PostgreSQL `pg_timezone_names` before saving, because a CHECK
--    constraint cannot query a catalog view. The constraint here only keeps
--    the column non-blank.
-- 2. Both thresholds become DOUBLE PRECISION. As REAL, 0.6 is stored as
--    0.6000000238..., which leaks into API responses and Audit Log values
--    and skews comparisons against double-precision similarity scores.
--    Existing values are rounded to 6 decimals while converting.
-- 3. The `AuraFace` recognition similarity threshold defaults to 0.60. The
--    `facenox` anti-spoofing threshold keeps its 0.50 default. The seeded
--    `Institution Profile` row moves to 0.60 only when it still holds the
--    old 0.5 default, so an Admin-chosen value is never overwritten.

ALTER TABLE institution_profile
    ADD COLUMN school_timezone TEXT NOT NULL DEFAULT 'Asia/Manila',
    ADD CONSTRAINT institution_profile_school_timezone_not_blank
        CHECK (length(btrim(school_timezone)) > 0);

ALTER TABLE institution_profile
    ALTER COLUMN recognition_similarity_threshold TYPE DOUBLE PRECISION
        USING round(recognition_similarity_threshold::numeric, 6)::double precision,
    ALTER COLUMN recognition_similarity_threshold SET DEFAULT 0.6,
    ALTER COLUMN anti_spoof_threshold TYPE DOUBLE PRECISION
        USING round(anti_spoof_threshold::numeric, 6)::double precision;

UPDATE institution_profile
SET recognition_similarity_threshold = 0.6
WHERE id = 1 AND recognition_similarity_threshold = 0.5;
