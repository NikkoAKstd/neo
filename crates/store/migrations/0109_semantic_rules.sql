-- What an administrator keeps out of the search by meaning because of a mention in its text (`semantic.exclude_marked`).
-- The mentions a document was read against (a hash, '' for none): with other ones it is read again before it serves.
ALTER TABLE semantic_docs ADD COLUMN rules TEXT NOT NULL DEFAULT '';
-- 1: it bears one of them. Its row has no vector: it only says not to read the document again at each pass.
ALTER TABLE semantic_docs ADD COLUMN marked INTEGER NOT NULL DEFAULT 0;
