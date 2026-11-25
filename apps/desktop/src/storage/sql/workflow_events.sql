-- Store only the workflow binding and state. Poll output and errors have their own ledger.
CREATE TABLE workflow_events (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    task_id TEXT NOT NULL,
    operation TEXT NOT NULL,
    step_index INTEGER NOT NULL,
    host TEXT NOT NULL,
    workdir TEXT NOT NULL,
    version INTEGER NOT NULL,
    state TEXT NOT NULL,
    exit_code INTEGER,
    origin TEXT NOT NULL CHECK(origin IN ('created','transition','legacy_snapshot')),
    timestamp INTEGER,
    UNIQUE(operation,version)
);
CREATE INDEX workflow_events_task_seq ON workflow_events(task_id,seq);

-- The first entry for a pre-existing operation is its last known state, with no
-- invented timestamps or prior transitions. Install triggers in this transaction.
INSERT INTO workflow_events(task_id,operation,step_index,host,workdir,version,state,exit_code,origin)
SELECT task_id,operation,step_index,host,workdir,version,state,exit_code,'legacy_snapshot'
FROM agent_jobs ORDER BY seq;

CREATE TRIGGER workflow_record_intent AFTER INSERT ON jobs
BEGIN
    INSERT INTO workflow_events(task_id,operation,step_index,host,workdir,version,state,exit_code,origin,timestamp)
    SELECT task_id,operation,step_index,host,workdir,version,state,exit_code,'created',
           CAST(unixepoch('subsec')*1000 AS INTEGER)
    FROM agent_jobs WHERE operation=NEW.operation;
END;
CREATE TRIGGER workflow_record_transition AFTER UPDATE OF state ON jobs
WHEN NEW.state <> OLD.state
BEGIN
    INSERT INTO workflow_events(task_id,operation,step_index,host,workdir,version,state,exit_code,origin,timestamp)
    SELECT task_id,operation,step_index,host,workdir,version,state,exit_code,'transition',
           CAST(unixepoch('subsec')*1000 AS INTEGER)
    FROM agent_jobs WHERE operation=NEW.operation;
END;
CREATE TRIGGER workflow_forget_events AFTER DELETE ON jobs
BEGIN
    DELETE FROM workflow_events WHERE operation=OLD.operation;
END;
