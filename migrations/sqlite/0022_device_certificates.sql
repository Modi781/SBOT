-- Issued executor client certificates.
--
-- The device row keeps only the current fingerprint. Retaining the serial and
-- PEM makes re-enrollment (key rotation) auditable and lets Core publish a CRL
-- for revoked devices without re-reading the executor.

CREATE TABLE IF NOT EXISTS device_certificates (
    id           TEXT PRIMARY KEY,
    device_id    TEXT NOT NULL REFERENCES devices (id) ON DELETE CASCADE,
    workspace_id TEXT NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    serial       TEXT NOT NULL,
    fingerprint  TEXT NOT NULL,
    certificate_pem TEXT NOT NULL,
    issued_at    INTEGER NOT NULL,
    expires_at   INTEGER NOT NULL,
    revoked_at   INTEGER
);

CREATE INDEX IF NOT EXISTS idx_device_certificates_device
    ON device_certificates (device_id, issued_at DESC);
CREATE UNIQUE INDEX IF NOT EXISTS idx_device_certificates_fingerprint
    ON device_certificates (fingerprint);
CREATE INDEX IF NOT EXISTS idx_device_certificates_revoked
    ON device_certificates (revoked_at) WHERE revoked_at IS NOT NULL;
