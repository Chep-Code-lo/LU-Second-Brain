-- Performance-only native upgrade for a verified v5 partition. Keep user_version
-- at 5; the repository must update its independent schema hash/head atomically.
-- No persisted counters, protected-data copies, or relaxed visibility rules.
CREATE INDEX IF NOT EXISTS dashboard_memory_created ON memories(created DESC,id) WHERE sensitive=0;
CREATE INDEX IF NOT EXISTS dashboard_memory_updated ON memories(updated DESC,id) WHERE sensitive=0;
CREATE INDEX IF NOT EXISTS dashboard_corrections_time ON versions(evidence,at DESC,id,revision);
CREATE INDEX IF NOT EXISTS dashboard_learning_time ON learning_audit(stamp DESC,event,revision);
CREATE INDEX IF NOT EXISTS dashboard_dream_started ON dream_jobs(room,started DESC,id);
CREATE INDEX IF NOT EXISTS dashboard_dream_ended ON dream_jobs(room,ended DESC,id);
CREATE INDEX IF NOT EXISTS dashboard_dream_pending ON dream_proposals(room,state,created DESC,id);
CREATE INDEX IF NOT EXISTS dashboard_document_time ON lib_history(room,at DESC,doc,action);
CREATE INDEX IF NOT EXISTS dashboard_graph_time ON kg_history(room,at DESC,id,action);
CREATE INDEX IF NOT EXISTS dashboard_edges_room ON kg_edges(room,state,src,dst);
