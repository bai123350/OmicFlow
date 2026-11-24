-- A request binds one immutable set of hosts. Each step has a private batch key
-- to preserve the v1 jobs table and its unique (request_id,host) constraint.
CREATE TABLE IF NOT EXISTS workflow_contracts (
    id TEXT PRIMARY KEY,
    hosts TEXT NOT NULL,
    step_count INTEGER NOT NULL CHECK(step_count >= 1)
);
CREATE TABLE IF NOT EXISTS workflow_steps (
    request_id TEXT NOT NULL,
    ordinal INTEGER NOT NULL CHECK(ordinal >= 1),
    batch_id TEXT NOT NULL UNIQUE,
    PRIMARY KEY (request_id,ordinal)
);
CREATE VIEW IF NOT EXISTS agent_jobs AS
SELECT j.*, j.rowid AS seq, coalesce(s.request_id,j.request_id) AS task_id,
       coalesce(s.ordinal,1) AS step_index, coalesce(c.step_count,1) AS step_count
FROM jobs j
LEFT JOIN workflow_steps s ON s.batch_id=j.request_id
LEFT JOIN workflow_contracts c ON c.id=s.request_id;
