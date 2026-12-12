BEGIN IMMEDIATE;
PRAGMA application_id=1280658242;
CREATE TABLE partition(owner TEXT NOT NULL, scope TEXT NOT NULL, head TEXT NOT NULL);
CREATE TABLE memories(
 rowid INTEGER PRIMARY KEY, id TEXT NOT NULL UNIQUE, revision INTEGER NOT NULL CHECK(revision>0),
 kind TEXT NOT NULL, title TEXT NOT NULL, content TEXT NOT NULL, tags TEXT NOT NULL, keywords TEXT NOT NULL,
 confidence REAL NOT NULL CHECK(confidence BETWEEN 0 AND 1), pinned INTEGER NOT NULL CHECK(pinned IN(0,1)),
 sensitive INTEGER NOT NULL CHECK(sensitive IN(0,1)), status TEXT NOT NULL CHECK(status IN('active','verified','pending','conflict','obsolete','superseded')),
 created INTEGER NOT NULL, updated INTEGER NOT NULL, fingerprint TEXT NOT NULL UNIQUE);
CREATE INDEX by_scope_time ON memories(status,sensitive,updated DESC,id);
CREATE TABLE versions(id TEXT NOT NULL REFERENCES memories(id) ON DELETE CASCADE, revision INTEGER NOT NULL,
 snapshot TEXT NOT NULL, actor TEXT NOT NULL, evidence TEXT NOT NULL, at INTEGER NOT NULL, PRIMARY KEY(id,revision));
CREATE TABLE sources(id TEXT NOT NULL REFERENCES memories(id) ON DELETE CASCADE, revision INTEGER NOT NULL,
 evidence TEXT NOT NULL, actor TEXT NOT NULL, at INTEGER NOT NULL, PRIMARY KEY(id,revision,evidence,actor));
CREATE TABLE identities(id TEXT NOT NULL REFERENCES memories(id) ON DELETE CASCADE, kind TEXT NOT NULL,
 digest TEXT NOT NULL, PRIMARY KEY(id,kind,digest));
CREATE TABLE tombstones(kind TEXT NOT NULL,digest TEXT NOT NULL,at INTEGER NOT NULL,PRIMARY KEY(kind,digest));
CREATE TABLE relationships(first TEXT NOT NULL REFERENCES memories(id) ON DELETE CASCADE,
 second TEXT NOT NULL REFERENCES memories(id) ON DELETE CASCADE,relation TEXT NOT NULL,
 CHECK(first<>second), PRIMARY KEY(first,second,relation));
CREATE TABLE events(seq INTEGER PRIMARY KEY,id TEXT NOT NULL REFERENCES memories(id) ON DELETE CASCADE,
 revision INTEGER NOT NULL,channel TEXT NOT NULL,kind TEXT NOT NULL,evidence TEXT NOT NULL,at INTEGER NOT NULL);
CREATE TABLE retrieval_audit(seq INTEGER PRIMARY KEY,count INTEGER NOT NULL,at INTEGER NOT NULL);
CREATE TABLE migration_conflicts(id TEXT NOT NULL REFERENCES memories(id) ON DELETE CASCADE,
 candidate_digest TEXT NOT NULL, evidence TEXT NOT NULL, source_updated INTEGER NOT NULL,
 PRIMARY KEY(id,candidate_digest));
CREATE TABLE migration_checkpoints(digest TEXT PRIMARY KEY, report TEXT NOT NULL);
CREATE TABLE embeddings(id TEXT NOT NULL REFERENCES memories(id) ON DELETE CASCADE,encoder TEXT NOT NULL,
 model_version TEXT NOT NULL,dimension INTEGER NOT NULL,index_version INTEGER NOT NULL,content_hash TEXT NOT NULL,
 created INTEGER NOT NULL, vector BLOB NOT NULL CHECK(length(vector)=dimension*4),PRIMARY KEY(id,encoder,model_version,index_version));
CREATE VIRTUAL TABLE lexical USING fts5(title,content,tags,keywords,tokenize='unicode61 remove_diacritics 2');
CREATE TRIGGER remove_index BEFORE DELETE ON memories BEGIN DELETE FROM lexical WHERE rowid=old.rowid; END;
CREATE TRIGGER before_revise BEFORE UPDATE ON memories BEGIN
 DELETE FROM lexical WHERE rowid=old.rowid;
 DELETE FROM embeddings WHERE id=old.id;
END;
CREATE TRIGGER after_create AFTER INSERT ON memories WHEN new.status IN ('active','verified') AND new.sensitive=0
BEGIN INSERT INTO lexical(rowid,title,content,tags,keywords) VALUES(new.rowid,new.title,new.content,new.tags,new.keywords); END;
CREATE TRIGGER after_revise AFTER UPDATE ON memories WHEN new.status IN ('active','verified') AND new.sensitive=0
BEGIN INSERT INTO lexical(rowid,title,content,tags,keywords) VALUES(new.rowid,new.title,new.content,new.tags,new.keywords); END;
PRAGMA user_version=1;
COMMIT;
