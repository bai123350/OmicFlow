CREATE TABLE mixed_plans (
    id TEXT PRIMARY KEY,
    topic TEXT NOT NULL,
    project TEXT NOT NULL
);
CREATE TABLE mixed_steps (
    plan_id TEXT NOT NULL,
    ordinal INTEGER NOT NULL CHECK (ordinal >= 1),
    kind TEXT NOT NULL CHECK (kind IN ('literature','metrics','join')),
    state TEXT NOT NULL DEFAULT 'waiting',
    host TEXT NOT NULL DEFAULT '',
    workdir TEXT NOT NULL DEFAULT '',
    helper TEXT NOT NULL DEFAULT '',
    dependencies TEXT NOT NULL DEFAULT '[]',
    child_id TEXT UNIQUE,
    operation TEXT UNIQUE,
    reason TEXT NOT NULL DEFAULT '',
    evidence TEXT NOT NULL DEFAULT '',
    lease TEXT,
    next_poll INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY(plan_id,ordinal)
);
CREATE INDEX mixed_steps_due ON mixed_steps(next_poll,kind)
WHERE kind<>'join' AND operation IS NULL AND state IN ('waiting','running');
CREATE UNIQUE INDEX mixed_metric_target ON mixed_steps(plan_id,host,workdir) WHERE kind='metrics';

CREATE VIEW parented_jobs AS
SELECT j.*,s.plan_id AS parent_plan_id,s.ordinal AS parent_ordinal
FROM agent_jobs j LEFT JOIN mixed_steps s ON s.operation=j.operation AND s.child_id=j.task_id;

-- Only expose output confirmed by the same final observation as the jobs ledger.
-- Polls that carry no state change may increase a job's version without an event.
CREATE VIEW mixed_receipts AS
SELECT j.* FROM jobs j JOIN workflow_events e ON e.seq=(
    SELECT last.seq FROM workflow_events last WHERE last.operation=j.operation
    ORDER BY last.version DESC LIMIT 1
) AND e.task_id=j.request_id AND e.step_index=1 AND e.host=j.host AND e.workdir=j.workdir
  AND e.version<=j.version AND e.state=j.state AND e.exit_code IS j.exit_code;

-- Attach a remote receipt only if its full immutable branch binding matches.
CREATE VIEW mixed_branch_view AS
SELECT s.plan_id,s.ordinal,s.kind,s.host,s.workdir,s.helper,s.dependencies,s.operation,s.child_id,
       CASE WHEN s.operation IS NULL THEN s.state
            WHEN j.operation IS NULL THEN 'unknown'
            WHEN j.state='succeeded' AND j.exit_code IS NOT 0 THEN 'unknown'
            ELSE j.state END AS state,
       CASE WHEN s.operation IS NOT NULL AND j.operation IS NULL THEN '原作业绑定或回执缺失，需核实。'
            ELSE coalesce(nullif(j.detail,''),s.reason) END AS reason,
       CASE WHEN s.kind='metrics' THEN coalesce(j.output,'') ELSE s.evidence END AS evidence,
       j.exit_code
FROM mixed_steps s LEFT JOIN mixed_receipts j ON j.operation=s.operation AND j.request_id=s.child_id
     AND j.host=s.host AND j.helper=s.helper AND j.workdir=s.workdir AND j.kind='"metrics_summary"'
WHERE s.kind<>'join';

CREATE VIEW mixed_step_view AS
SELECT * FROM mixed_branch_view
UNION ALL
SELECT s.plan_id,s.ordinal,s.kind,s.host,s.workdir,s.helper,s.dependencies,s.operation,s.child_id,
       CASE WHEN count(b.ordinal)<>count(dep.value) OR count(dep.value)=0
                OR count(*) FILTER (WHERE b.state NOT IN ('succeeded','failed','blocked'))>0 THEN 'waiting'
            WHEN count(*) FILTER (WHERE b.state<>'succeeded')>0 THEN 'blocked'
            ELSE 'succeeded' END AS state,
       s.reason,s.evidence,NULL AS exit_code
FROM mixed_steps s LEFT JOIN json_each(s.dependencies) dep
LEFT JOIN mixed_branch_view b ON b.plan_id=s.plan_id AND b.ordinal=dep.value
WHERE s.kind='join' GROUP BY s.plan_id,s.ordinal;

-- All current templates only read the bound experiment directory. Any later
-- template starts out exclusive unless it is explicitly classified read-only.
ALTER TABLE jobs ADD COLUMN writes_workdir INTEGER GENERATED ALWAYS AS (
    kind NOT IN ('"directory"','"disk"','"metrics_summary"')
) VIRTUAL;
CREATE INDEX jobs_active_directory ON jobs(fingerprint,host,workdir)
WHERE state IN ('starting','running','unknown');
CREATE INDEX jobs_waiting_writer ON jobs(fingerprint,host,workdir)
WHERE state='queued' AND writes_workdir;
CREATE VIEW claimable_jobs AS
SELECT j.operation FROM jobs j WHERE j.state='queued' AND NOT EXISTS (
    SELECT 1 FROM jobs active
    WHERE active.state IN ('starting','running','unknown')
      AND (active.writes_workdir OR j.writes_workdir)
      AND (active.fingerprint=j.fingerprint OR
           (active.host=j.host AND active.workdir=j.workdir))
) AND NOT EXISTS (
    -- Later readers cannot prolong a writer's wait indefinitely.
    SELECT 1 FROM jobs writer
    WHERE writer.state='queued' AND writer.writes_workdir AND writer.rowid<j.rowid
      AND (writer.fingerprint=j.fingerprint OR
           (writer.host=j.host AND writer.workdir=j.workdir))
);
