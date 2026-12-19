-- FR-31 (T20): offline replay receipts (FR-010).
--
-- One row per offline queue entry that a replay committed. The primary key is
-- the idempotency key the Kiosk generated, so a retried batch finds the
-- receipt and returns the first outcome instead of recording again. An entry
-- that could not commit has an `offline_sync_exceptions` row with the same key
-- instead, never both.
--
-- A receipt holds no payload, name, or identifier (NFR-004). It outlives a
-- Guard Undo, so a late retry never brings back a voided record.

CREATE TABLE offline_replay_receipts (
    kiosk_id             UUID        NOT NULL REFERENCES kiosks (id),
    client_entry_id      UUID        NOT NULL,
    outcome              TEXT        NOT NULL,
    attendance_record_id UUID        NOT NULL REFERENCES attendance_records (id),
    synced_at            TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (kiosk_id, client_entry_id),
    CONSTRAINT offline_replay_receipts_outcome_valid
        CHECK (outcome IN ('checked_in', 'checked_out'))
);

GRANT SELECT, INSERT, UPDATE, DELETE ON offline_replay_receipts TO facerecog_app;
