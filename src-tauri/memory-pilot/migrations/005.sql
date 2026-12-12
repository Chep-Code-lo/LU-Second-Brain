-- Partition owner and scope come from the authenticated repository. Room further narrows access.
CREATE TABLE lib_docs(
 id TEXT PRIMARY KEY,room TEXT NOT NULL REFERENCES chat_rooms(id),slot TEXT NOT NULL,
 name TEXT NOT NULL,mime TEXT NOT NULL,hash TEXT NOT NULL,size INTEGER NOT NULL,revision INTEGER NOT NULL,
 parser TEXT NOT NULL,created INTEGER NOT NULL,updated INTEGER NOT NULL,archived INTEGER NOT NULL DEFAULT 0,
 chunk_size INTEGER NOT NULL,overlap INTEGER NOT NULL, UNIQUE(room,slot), UNIQUE(room,hash));
CREATE INDEX lib_room ON lib_docs(room,archived,id);
CREATE TABLE lib_chunks(id TEXT PRIMARY KEY,doc TEXT NOT NULL REFERENCES lib_docs(id) ON DELETE CASCADE,
 rev INTEGER NOT NULL,seq INTEGER NOT NULL,body TEXT NOT NULL,digest TEXT NOT NULL,start INTEGER NOT NULL,
 end INTEGER NOT NULL,section TEXT NOT NULL,page INTEGER,UNIQUE(doc,seq));
CREATE VIRTUAL TABLE lib_fts USING fts5(body,name,section,metadata,tokenize='unicode61 remove_diacritics 2');
CREATE TRIGGER lib_index AFTER INSERT ON lib_chunks BEGIN
 INSERT INTO lib_fts(rowid,body,name,section,metadata) SELECT new.rowid,new.body,d.name,new.section,d.mime||' '||d.parser FROM lib_docs d WHERE d.id=new.doc;
END;
CREATE TRIGGER lib_unindex BEFORE DELETE ON lib_chunks BEGIN DELETE FROM lib_fts WHERE rowid=old.rowid; END;
CREATE TABLE lib_history(room TEXT,doc TEXT,revision INTEGER,digest TEXT,action TEXT,at INTEGER,PRIMARY KEY(room,doc,revision));
CREATE TABLE lib_forgotten(room TEXT,kind TEXT,digest TEXT,PRIMARY KEY(room,kind,digest));
CREATE TABLE kg_nodes(id TEXT PRIMARY KEY,room TEXT NOT NULL REFERENCES chat_rooms(id),label TEXT NOT NULL,
 norm TEXT NOT NULL,kind TEXT NOT NULL,sense TEXT NOT NULL,revision INTEGER NOT NULL,created INTEGER NOT NULL,updated INTEGER NOT NULL);
CREATE INDEX kg_type ON kg_nodes(room,kind,norm,id);
CREATE INDEX kg_name ON kg_nodes(room,norm,id);
CREATE TABLE kg_refs(id TEXT PRIMARY KEY,node TEXT NOT NULL REFERENCES kg_nodes(id) ON DELETE CASCADE,
 chunk TEXT REFERENCES lib_chunks(id) ON DELETE CASCADE,event TEXT REFERENCES learning_events(id) ON DELETE CASCADE,
 memory TEXT REFERENCES memories(id) ON DELETE CASCADE,mrev INTEGER,src_rev INTEGER NOT NULL,digest TEXT NOT NULL,
 start INTEGER NOT NULL,end INTEGER NOT NULL,alias TEXT NOT NULL,alias_norm TEXT NOT NULL,
 state TEXT NOT NULL DEFAULT 'pending' CHECK(state IN ('pending','reviewed')),CHECK((chunk IS NULL)<>(event IS NULL)));
CREATE INDEX kg_ref_node ON kg_refs(node,state);
CREATE INDEX kg_ref_chunk ON kg_refs(chunk);
CREATE INDEX kg_ref_event ON kg_refs(event);
CREATE INDEX kg_ref_memory ON kg_refs(memory);
CREATE INDEX kg_alias ON kg_refs(alias_norm,node);
CREATE TABLE kg_edges(id TEXT PRIMARY KEY,room TEXT NOT NULL,src TEXT NOT NULL REFERENCES kg_nodes(id) ON DELETE CASCADE,
 dst TEXT NOT NULL REFERENCES kg_nodes(id) ON DELETE CASCADE,kind TEXT NOT NULL,revision INTEGER NOT NULL,
 state TEXT NOT NULL CHECK(state IN ('pending','reviewed')),chunk TEXT REFERENCES lib_chunks(id) ON DELETE CASCADE,
 proposal TEXT REFERENCES dream_proposals(id) ON DELETE CASCADE,created INTEGER NOT NULL,updated INTEGER NOT NULL,
 CHECK(src<>dst),CHECK((chunk IS NULL)<>(proposal IS NULL)));
CREATE INDEX kg_out ON kg_edges(src,room,state,id);
CREATE INDEX kg_in ON kg_edges(dst,room,state,id);
CREATE INDEX kg_edge_doc ON kg_edges(chunk);
CREATE INDEX kg_edge_dream ON kg_edges(proposal);
CREATE TABLE kg_history(room TEXT,id TEXT,revision INTEGER,action TEXT,at INTEGER,PRIMARY KEY(room,id,revision,action));
CREATE TABLE kg_denied(room TEXT,kind TEXT,id TEXT,PRIMARY KEY(room,kind,id));
CREATE VIEW kg_sources AS
 SELECT r.* FROM kg_refs r JOIN kg_nodes n ON n.id=r.node
 WHERE (r.chunk IS NOT NULL AND EXISTS(SELECT 1 FROM lib_chunks c JOIN lib_docs d ON d.id=c.doc
 WHERE c.id=r.chunk AND d.room=n.room AND d.archived=0 AND c.rev=d.revision AND c.rev=r.src_rev AND c.digest=r.digest))
 OR (r.event IS NOT NULL AND EXISTS(SELECT 1 FROM learning_events e JOIN chat_messages cm ON cm.room=e.room AND cm.msg=e.msg
 JOIN memories m ON m.id=e.memory WHERE e.id=r.event AND e.room=n.room AND e.state='confirmed' AND e.revision=r.src_rev
 AND cm.rev=e.src_rev AND cm.hash=r.digest AND cm.deleted=0 AND e.digest=r.digest AND m.id=r.memory AND m.revision=r.mrev AND m.status='verified' AND m.sensitive=0
 AND NOT EXISTS(SELECT 1 FROM memories t WHERE t.id IN(e.target,e.previous) AND t.sensitive=1)));
CREATE VIEW kg_active AS SELECT n.* FROM kg_nodes n WHERE EXISTS(SELECT 1 FROM kg_sources r WHERE r.node=n.id AND r.state='reviewed');
CREATE VIEW kg_visible_edges AS SELECT e.* FROM kg_edges e
 JOIN kg_active a ON a.id=e.src AND a.room=e.room JOIN kg_active b ON b.id=e.dst AND b.room=e.room
 WHERE (e.chunk IS NOT NULL AND EXISTS(SELECT 1 FROM lib_chunks c JOIN lib_docs d ON d.id=c.doc WHERE c.id=e.chunk AND d.room=e.room AND c.rev=d.revision AND d.archived=0))
 OR (e.proposal IS NOT NULL AND EXISTS(SELECT 1 FROM dream_proposals p WHERE p.id=e.proposal AND p.room=e.room AND p.state='accepted' AND p.kind='relationship'));
CREATE TRIGGER kg_prune AFTER DELETE ON kg_refs WHEN NOT EXISTS(SELECT 1 FROM kg_refs WHERE node=old.node) BEGIN DELETE FROM kg_nodes WHERE id=old.node; END;
CREATE TRIGGER kg_memory_revision BEFORE UPDATE ON memories BEGIN DELETE FROM kg_refs WHERE memory=old.id OR event IN (SELECT id FROM learning_events WHERE target=old.id OR previous=old.id); END;
CREATE TRIGGER kg_event_revision BEFORE UPDATE ON learning_events BEGIN DELETE FROM kg_refs WHERE event=old.id; END;
CREATE TRIGGER kg_node_new AFTER INSERT ON kg_nodes BEGIN INSERT INTO kg_history VALUES(new.room,new.id,new.revision,'created',new.created); END;
CREATE TRIGGER kg_node_removed AFTER DELETE ON kg_nodes BEGIN INSERT OR IGNORE INTO kg_history VALUES(old.room,old.id,old.revision+1,'withdrawn',old.updated); END;
CREATE TRIGGER kg_edge_new AFTER INSERT ON kg_edges BEGIN INSERT INTO kg_history VALUES(new.room,new.id,new.revision,'proposed',new.created); END;
CREATE TRIGGER kg_edge_removed AFTER DELETE ON kg_edges BEGIN INSERT OR IGNORE INTO kg_history VALUES(old.room,old.id,old.revision+1,'withdrawn',old.updated); END;
CREATE TRIGGER kg_remaining AFTER DELETE ON kg_refs WHEN EXISTS(SELECT 1 FROM kg_refs WHERE node=old.node) BEGIN
 UPDATE kg_nodes SET revision=revision+1,updated=CAST(strftime('%s','now') AS INTEGER)*1000 WHERE id=old.node;
 INSERT INTO kg_history SELECT room,id,revision,'source-withdrawn',updated FROM kg_nodes WHERE id=old.node;
END;
-- Retain opaque provenance for audit only. Withdrawn source text, labels and aliases are excluded.
CREATE TABLE kg_source_log(seq INTEGER PRIMARY KEY,room TEXT NOT NULL,node TEXT NOT NULL,ref TEXT NOT NULL,
 source_id TEXT NOT NULL,source_revision INTEGER NOT NULL,digest TEXT NOT NULL,start INTEGER,end INTEGER,action TEXT NOT NULL);
CREATE INDEX kg_log_ref ON kg_source_log(ref,seq);
CREATE TRIGGER kg_ref_created AFTER INSERT ON kg_refs BEGIN
 INSERT INTO kg_source_log(room,node,ref,source_id,source_revision,digest,start,end,action)
 SELECT room,new.node,new.id,coalesce(new.chunk,new.event),new.src_rev,new.digest,new.start,new.end,new.state FROM kg_nodes WHERE id=new.node;
END;
CREATE TRIGGER kg_ref_reviewed AFTER UPDATE OF state,node ON kg_refs BEGIN
 INSERT INTO kg_source_log(room,node,ref,source_id,source_revision,digest,start,end,action)
 SELECT room,new.node,new.id,coalesce(new.chunk,new.event),new.src_rev,new.digest,new.start,new.end,
 CASE WHEN old.node<>new.node THEN 'merge' ELSE new.state END FROM kg_nodes WHERE id=new.node;
END;
CREATE TRIGGER kg_ref_gone BEFORE DELETE ON kg_refs BEGIN
 INSERT INTO kg_source_log(room,node,ref,source_id,source_revision,digest,start,end,action)
 SELECT room,old.node,old.id,coalesce(old.chunk,old.event),old.src_rev,old.digest,old.start,old.end,'withdrawn'
 FROM kg_source_log WHERE ref=old.id ORDER BY seq DESC LIMIT 1;
END;
PRAGMA user_version=5;
