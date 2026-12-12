CREATE TABLE chat_rooms(
 id TEXT PRIMARY KEY, enabled INTEGER NOT NULL DEFAULT 1,
 protected INTEGER NOT NULL DEFAULT 0, deleted INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE chat_messages(
 room TEXT NOT NULL REFERENCES chat_rooms(id), msg TEXT NOT NULL, rev INTEGER NOT NULL,
 generation INTEGER NOT NULL, stamp INTEGER NOT NULL, role TEXT NOT NULL,
 hash TEXT NOT NULL, body TEXT NOT NULL, deleted INTEGER NOT NULL, PRIMARY KEY(room,msg)
);
CREATE TABLE chat_links(
 memory TEXT NOT NULL REFERENCES memories(id) ON DELETE CASCADE,
 room TEXT NOT NULL, msg TEXT NOT NULL, rev INTEGER NOT NULL, claim TEXT NOT NULL,
 PRIMARY KEY(room,msg,rev), FOREIGN KEY(room,msg) REFERENCES chat_messages(room,msg)
);
CREATE INDEX chat_sources_by_memory ON chat_links(memory,room,msg);
CREATE TABLE chat_claims(
 memory TEXT PRIMARY KEY REFERENCES memories(id) ON DELETE CASCADE,
 class TEXT NOT NULL, topic TEXT NOT NULL, previous TEXT, previous_rev INTEGER, origin TEXT NOT NULL
);
CREATE INDEX chat_topic ON chat_claims(topic);
CREATE TABLE chat_forgotten_sources(room TEXT NOT NULL,msg TEXT NOT NULL,PRIMARY KEY(room,msg));
CREATE TRIGGER chat_block_deleted_sources BEFORE DELETE ON memories BEGIN
 INSERT OR IGNORE INTO chat_forgotten_sources SELECT room,msg FROM chat_links WHERE memory=old.id;
END;
CREATE VIRTUAL TABLE chat_text USING fts5(body,tokenize='unicode61 remove_diacritics 2');
CREATE TRIGGER chat_text_new AFTER INSERT ON chat_messages WHEN new.deleted=0 BEGIN
 INSERT INTO chat_text(rowid,body) VALUES(new.rowid,new.body);
END;
CREATE TRIGGER chat_text_remove BEFORE DELETE ON chat_messages BEGIN
 DELETE FROM chat_text WHERE rowid=old.rowid;
END;
CREATE TRIGGER chat_text_old BEFORE UPDATE ON chat_messages BEGIN
 DELETE FROM chat_text WHERE rowid=old.rowid;
END;
CREATE TRIGGER chat_text_replace AFTER UPDATE ON chat_messages WHEN new.deleted=0 BEGIN
 INSERT INTO chat_text(rowid,body) VALUES(new.rowid,new.body);
END;
PRAGMA user_version=2;
