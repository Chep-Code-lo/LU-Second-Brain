CREATE TABLE protected_turns(
 id TEXT PRIMARY KEY, conversation TEXT NOT NULL, seq INTEGER NOT NULL CHECK(seq>0),
 question TEXT NOT NULL, answer TEXT NOT NULL, citations TEXT NOT NULL, stamp INTEGER NOT NULL,
 UNIQUE(conversation,seq)
);
CREATE TABLE protected_inputs(
 turn TEXT NOT NULL REFERENCES protected_turns(id) ON DELETE CASCADE,
 kind TEXT NOT NULL CHECK(kind IN ('memory','document','relation')), source TEXT NOT NULL,
 revision INTEGER NOT NULL, doc TEXT NOT NULL, doc_rev INTEGER NOT NULL, chunk TEXT NOT NULL, digest TEXT NOT NULL
);
CREATE INDEX protected_input_turn ON protected_inputs(turn);
CREATE TABLE protected_suggestions(turn TEXT PRIMARY KEY REFERENCES protected_turns(id) ON DELETE CASCADE, memory TEXT NOT NULL UNIQUE);
CREATE VIEW protected_invalid AS
 SELECT i.turn FROM protected_inputs i WHERE
 (i.kind='memory' AND NOT EXISTS(SELECT 1 FROM memories m JOIN sources s ON s.id=m.id AND s.revision=m.revision
   WHERE m.id=i.source AND m.revision=i.revision AND m.status='verified' AND m.sensitive=0 AND s.actor='user'))
 OR (i.kind IN ('document','relation') AND NOT EXISTS(SELECT 1 FROM lib_docs d JOIN lib_chunks c ON c.doc=d.id
   WHERE d.id=i.doc AND d.archived=0 AND d.revision=i.doc_rev AND c.rev=d.revision AND c.id=i.chunk AND c.digest=i.digest))
 OR (i.kind='relation' AND NOT EXISTS(SELECT 1 FROM kg_visible_edges e WHERE e.id=i.source AND e.state='reviewed'
   AND e.revision=i.revision AND e.chunk=i.chunk))
 UNION SELECT p.turn FROM protected_suggestions p WHERE NOT EXISTS(SELECT 1 FROM memories m WHERE m.id=p.memory);
PRAGMA user_version=6;
