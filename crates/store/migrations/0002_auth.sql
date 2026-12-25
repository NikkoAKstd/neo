-- Access and refresh tokens. Only the SHA-256 (lowercase hex) of a token is
-- stored, never the token itself. A family groups a login's initial pair and
-- all pairs obtained by rotating its refresh token.
CREATE TABLE auth_tokens (
    hash       TEXT PRIMARY KEY NOT NULL
               CHECK (length(hash) = 64 AND hash NOT GLOB '*[^0-9a-f]*'),
    kind       TEXT NOT NULL CHECK (kind IN ('access', 'refresh')),
    family_id  TEXT NOT NULL,
    login      TEXT NOT NULL,
    issued_at  INTEGER NOT NULL,
    expires_at INTEGER NOT NULL,
    rotated    INTEGER NOT NULL DEFAULT 0 CHECK (rotated IN (0, 1)),
    revoked    INTEGER NOT NULL DEFAULT 0 CHECK (revoked IN (0, 1))
);

CREATE INDEX idx_auth_tokens_family ON auth_tokens (family_id);
CREATE INDEX idx_auth_tokens_expires_at ON auth_tokens (expires_at);
