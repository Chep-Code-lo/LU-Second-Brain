CREATE TABLE IF NOT EXISTS eval_vectors(
 room TEXT NOT NULL REFERENCES chat_rooms(id), kind TEXT NOT NULL CHECK(kind IN ('memory','chunk')),
 source TEXT NOT NULL, rev INTEGER NOT NULL, digest TEXT NOT NULL, signature TEXT NOT NULL,
 packed TEXT NOT NULL CHECK(length(packed)=3072), PRIMARY KEY(room,kind,source,signature));
CREATE TRIGGER IF NOT EXISTS eval_memory_deleted BEFORE DELETE ON memories BEGIN
 DELETE FROM eval_vectors WHERE kind='memory' AND source=old.id; END;
CREATE TRIGGER IF NOT EXISTS eval_memory_updated BEFORE UPDATE ON memories BEGIN
 DELETE FROM eval_vectors WHERE kind='memory' AND source=old.id; END;
CREATE TRIGGER IF NOT EXISTS eval_chunk_deleted BEFORE DELETE ON lib_chunks BEGIN
 DELETE FROM eval_vectors WHERE kind='chunk' AND source=old.id; END;
CREATE TRIGGER IF NOT EXISTS eval_chunk_updated BEFORE UPDATE ON lib_chunks BEGIN
 DELETE FROM eval_vectors WHERE kind='chunk' AND source=old.id; END;
CREATE TRIGGER IF NOT EXISTS eval_document_updated BEFORE UPDATE ON lib_docs BEGIN
 DELETE FROM eval_vectors WHERE kind='chunk' AND source IN(SELECT id FROM lib_chunks WHERE doc=old.id); END;
CREATE UNIQUE INDEX IF NOT EXISTS eval_memory_once ON eval_vectors(source,signature) WHERE kind='memory';
