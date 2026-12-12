-- Settings and evidence are local to the existing authenticated owner/scope partition.
ALTER TABLE chat_rooms ADD COLUMN learning_mode TEXT NOT NULL DEFAULT 'off'
 CHECK(learning_mode IN ('off','manual','passive','review'));
CREATE TABLE learning_events(
 id TEXT PRIMARY KEY, room TEXT NOT NULL, msg TEXT NOT NULL, src_rev INTEGER NOT NULL,
 owned INTEGER NOT NULL DEFAULT 0 CHECK(owned IN(0,1)), digest TEXT NOT NULL, fingerprint TEXT NOT NULL, topic TEXT NOT NULL, kind TEXT NOT NULL,
 state TEXT NOT NULL CHECK(state IN ('pending','conflict','confirmed','rejected','recorded','disabled','edited')),
 verification TEXT NOT NULL DEFAULT 'unverified', revision INTEGER NOT NULL DEFAULT 1, stamp INTEGER NOT NULL,
 memory TEXT REFERENCES memories(id) ON DELETE CASCADE,
 parent_event TEXT REFERENCES learning_events(id) ON DELETE SET NULL, previous TEXT, previous_rev INTEGER,
 target TEXT REFERENCES memories(id) ON DELETE CASCADE, target_rev INTEGER,
 query_hash TEXT, vote INTEGER NOT NULL DEFAULT 0 CHECK(vote BETWEEN -1 AND 1),
 UNIQUE(room,msg,src_rev), FOREIGN KEY(room,msg) REFERENCES chat_messages(room,msg) ON DELETE CASCADE
);
CREATE INDEX learning_review ON learning_events(state,stamp DESC,id);
CREATE INDEX learning_claims ON learning_events(fingerprint);
CREATE INDEX learning_votes ON learning_events(target,target_rev,query_hash,stamp DESC);
CREATE INDEX learning_parent ON learning_events(parent_event);
CREATE INDEX learning_predecessor ON learning_events(previous,state);
CREATE TRIGGER learning_withdraw_derived BEFORE DELETE ON learning_events BEGIN
 DELETE FROM learning_events WHERE id IN (
 WITH RECURSIVE dependent(id) AS (
 SELECT id FROM learning_events WHERE parent_event=old.id AND state IN ('pending','conflict','edited')
 UNION SELECT e.id FROM learning_events e JOIN dependent d ON e.parent_event=d.id WHERE e.state IN ('pending','conflict','edited'))
 SELECT id FROM dependent);
END;
CREATE TABLE learning_audit(
 event TEXT NOT NULL REFERENCES learning_events(id) ON DELETE CASCADE,
 revision INTEGER NOT NULL, decision TEXT NOT NULL, actor TEXT NOT NULL, stamp INTEGER NOT NULL,
 PRIMARY KEY(event,revision)
);
CREATE TABLE learning_rejections(fingerprint TEXT PRIMARY KEY);
CREATE TABLE learning_forgotten(event TEXT PRIMARY KEY);
CREATE TRIGGER learning_no_replay BEFORE DELETE ON learning_events BEGIN
 INSERT OR IGNORE INTO learning_forgotten VALUES(old.id);
END;
CREATE TRIGGER learning_source_change BEFORE UPDATE ON chat_messages BEGIN
 DELETE FROM learning_events WHERE room=old.room AND msg=old.msg;
END;
CREATE TRIGGER learning_forget_dependents BEFORE DELETE ON memories BEGIN
 DELETE FROM learning_events WHERE fingerprint=old.fingerprint OR (previous=old.id AND state IN ('pending','conflict'));
END;
CREATE TRIGGER learning_purge_form_source AFTER DELETE ON learning_events WHEN old.owned=1 BEGIN
 UPDATE chat_messages SET hash='',body='',deleted=1,generation=generation+1
 WHERE room=old.room AND msg=old.msg AND rev=old.src_rev AND deleted=0;
END;
PRAGMA user_version=3;
