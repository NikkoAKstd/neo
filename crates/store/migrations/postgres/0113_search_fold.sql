-- The conversation search ignores accents: the same table as `crates/store/src/fold.rs`.
CREATE FUNCTION neo_fold(t text) RETURNS text
    LANGUAGE sql IMMUTABLE PARALLEL SAFE
    AS $$ SELECT translate(lower(t), 'àâäáãåçéèêëíìîïñóòôöõúùûüýÿ', 'aaaaaaceeeeiiiinooooouuuuyy') $$;

DROP INDEX idx_messages_content_trgm;
CREATE INDEX idx_messages_content_trgm ON messages USING gin (neo_fold(content) gin_trgm_ops);
