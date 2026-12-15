-- FR-28 (T19): reusable walk-in Visitor passes and the adult/minor check
-- (FR-012, FR-4 D1 and D2).
--
-- 1. `attendance_records.pass_no` is the physical pass handed out for one
--    campus visit. A pass is unique only among open visits, ignoring case, so
--    check-out, Guard Undo of the check-in, and the missed-checkout sweep all
--    free it without any extra write. Closed visits keep the pass they used.
-- 2. `person_identifiers` no longer keeps PASS_NO values unique for good.
--    The other types keep their uniqueness. A Person still holds one PASS_NO
--    value at most once.
-- 3. `people.is_minor` is what the Guard answered at walk-in registration,
--    where a date of birth is not asked. It is NULL for everyone else and
--    never replaces the date of birth that Guardian Consent needs.

ALTER TABLE attendance_records
    ADD COLUMN pass_no TEXT,
    ADD CONSTRAINT attendance_records_pass_no_not_blank
        CHECK (pass_no IS NULL OR length(btrim(pass_no)) > 0);

CREATE UNIQUE INDEX attendance_records_open_pass_no_key
    ON attendance_records (lower(pass_no)) WHERE status = 'open' AND pass_no IS NOT NULL;

DROP INDEX person_identifiers_type_value_key;
CREATE UNIQUE INDEX person_identifiers_type_value_key
    ON person_identifiers (identifier_type, identifier_value)
    WHERE identifier_type <> 'PASS_NO';
CREATE UNIQUE INDEX person_identifiers_person_pass_no_key
    ON person_identifiers (lower(identifier_value), person_id)
    WHERE identifier_type = 'PASS_NO';

ALTER TABLE people ADD COLUMN is_minor BOOLEAN;
