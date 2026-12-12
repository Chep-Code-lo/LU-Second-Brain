-- Rows live inside the existing owner/scope partition. Only the native Dream purpose opens v4.
CREATE TABLE dream_settings (
 room TEXT PRIMARY KEY REFERENCES chat_rooms(id), mode TEXT NOT NULL DEFAULT 'off'
 CHECK(mode IN ('off','manual','idle','scheduled')), interval_ms INTEGER NOT NULL DEFAULT 900000,
 next_due INTEGER NOT NULL DEFAULT 0, high_water INTEGER NOT NULL DEFAULT 0,
 task TEXT NOT NULL DEFAULT 'summary'
);
CREATE TABLE dream_keys(room TEXT NOT NULL,request_key TEXT NOT NULL,PRIMARY KEY(room,request_key));
CREATE TABLE dream_cursor(room TEXT NOT NULL,task TEXT NOT NULL,last_row INTEGER NOT NULL,PRIMARY KEY(room,task));
CREATE TABLE dream_jobs (
 id TEXT PRIMARY KEY, room TEXT NOT NULL REFERENCES dream_settings(room), task TEXT NOT NULL,
 request_key TEXT NOT NULL, origin TEXT NOT NULL, session TEXT NOT NULL, generation INTEGER NOT NULL,
 state TEXT NOT NULL CHECK(state IN ('queued','running','paused','completed','failed','cancelled','retry-wait','blocked-authorization','needs-review')),
 revision INTEGER NOT NULL DEFAULT 1, created INTEGER NOT NULL, due INTEGER NOT NULL,
 started INTEGER NOT NULL DEFAULT 0, ended INTEGER NOT NULL DEFAULT 0, deadline INTEGER NOT NULL DEFAULT 0,
 max_records INTEGER NOT NULL DEFAULT 128 CHECK(max_records=128), max_candidates INTEGER NOT NULL DEFAULT 50 CHECK(max_candidates=50),
 max_input_tokens INTEGER NOT NULL DEFAULT 4096 CHECK(max_input_tokens=4096), max_wall_ms INTEGER NOT NULL DEFAULT 60000 CHECK(max_wall_ms=60000),
 attempt INTEGER NOT NULL DEFAULT 0, watermark INTEGER NOT NULL DEFAULT 0, cursor INTEGER NOT NULL DEFAULT 0,
 processed INTEGER NOT NULL DEFAULT 0, generated INTEGER NOT NULL DEFAULT 0,
 approved INTEGER NOT NULL DEFAULT 0, rejected INTEGER NOT NULL DEFAULT 0,
 duplicates INTEGER NOT NULL DEFAULT 0, conflicts INTEGER NOT NULL DEFAULT 0, reason TEXT NOT NULL DEFAULT '',
 UNIQUE(room,request_key)
);
CREATE INDEX dream_ready ON dream_jobs(room,state,due,created);
CREATE INDEX dream_event_order ON learning_events(room);
CREATE INDEX dream_eligible ON learning_events(room) WHERE state IN ('confirmed','pending','conflict','disabled');
CREATE TABLE dream_inputs(
 job TEXT NOT NULL REFERENCES dream_jobs(id) ON DELETE CASCADE, event TEXT NOT NULL,
 revision INTEGER NOT NULL, source_revision INTEGER NOT NULL,digest TEXT NOT NULL,
 memory TEXT NOT NULL,memory_revision INTEGER NOT NULL,PRIMARY KEY(job,event)
);
CREATE TABLE dream_proposals(
 id TEXT PRIMARY KEY,room TEXT NOT NULL,job TEXT NOT NULL REFERENCES dream_jobs(id) ON DELETE CASCADE,
 kind TEXT NOT NULL,reason TEXT NOT NULL,state TEXT NOT NULL DEFAULT 'pending' CHECK(state IN ('pending','accepted','rejected')),
 created INTEGER NOT NULL, revision INTEGER NOT NULL DEFAULT 1
);
CREATE TABLE dream_refs(
 proposal TEXT NOT NULL REFERENCES dream_proposals(id) ON DELETE CASCADE,
 event TEXT NOT NULL REFERENCES learning_events(id), PRIMARY KEY(proposal,event)
);
CREATE INDEX dream_by_event ON dream_refs(event);
CREATE INDEX dream_by_memory ON dream_inputs(memory);
CREATE INDEX dream_review ON dream_proposals(room,state,created);
CREATE TABLE dream_rejections(room TEXT NOT NULL, fingerprint TEXT NOT NULL,PRIMARY KEY(room,fingerprint));
CREATE TRIGGER dream_event_deleted BEFORE DELETE ON learning_events BEGIN
 DELETE FROM dream_proposals WHERE id IN (SELECT proposal FROM dream_refs WHERE event=old.id);
END;
CREATE TRIGGER dream_event_changed BEFORE UPDATE ON learning_events BEGIN
 DELETE FROM dream_proposals WHERE id IN (SELECT proposal FROM dream_refs WHERE event=old.id);
END;
CREATE TRIGGER dream_memory_changed BEFORE UPDATE ON memories BEGIN
 DELETE FROM dream_proposals WHERE id IN (SELECT r.proposal FROM dream_refs r JOIN learning_events e ON e.id=r.event WHERE e.memory=old.id OR e.target=old.id OR e.previous=old.id);
END;
CREATE TRIGGER dream_room_privacy AFTER UPDATE OF enabled,deleted ON chat_rooms WHEN new.enabled=0 OR new.deleted=1 BEGIN
 UPDATE dream_settings SET mode='off' WHERE room=new.id;
 UPDATE dream_jobs SET state='cancelled',revision=revision+1,reason='room-disabled' WHERE room=new.id AND state IN ('running','queued','paused','retry-wait','blocked-authorization');
 DELETE FROM dream_proposals WHERE room=new.id;
END;
CREATE TRIGGER dream_withdraw_review AFTER DELETE ON dream_proposals BEGIN
 UPDATE dream_jobs SET state='completed',reason='review-closed',revision=revision+1
 WHERE id=old.job AND state='needs-review' AND NOT EXISTS(SELECT 1 FROM dream_proposals WHERE job=old.job AND state='pending');
END;
PRAGMA user_version=4;
