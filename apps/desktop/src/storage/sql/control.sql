CREATE TABLE research_controls (
    plan_id TEXT PRIMARY KEY,
    state TEXT NOT NULL CHECK(state IN ('active','paused','cancelling','cancelled')),
    revision INTEGER NOT NULL
);
CREATE TABLE research_control_events (
    plan_id TEXT NOT NULL,
    revision INTEGER NOT NULL,
    action TEXT NOT NULL CHECK(action IN ('pause','resume','cancel','supplement','cancel_confirmed')),
    text TEXT NOT NULL,
    at_ms INTEGER NOT NULL DEFAULT (CAST(strftime('%s','now') AS INTEGER)*1000+CAST(substr(strftime('%f','now'),4,3) AS INTEGER)),
    request TEXT UNIQUE,
    PRIMARY KEY(plan_id,revision)
);
CREATE VIEW inactive_control_jobs AS
SELECT s.operation,c.state FROM mixed_steps s JOIN research_controls c ON c.plan_id=s.plan_id
WHERE c.state<>'active' AND s.operation IS NOT NULL;
-- A remote mutation must address the original child job, host, helper, directory
-- and tool. A damaged binding remains pending until it can be reconciled.
CREATE VIEW bound_research_jobs AS
SELECT s.plan_id,j.* FROM mixed_steps s JOIN mixed_receipts j ON
   s.operation=j.operation AND s.child_id=j.request_id AND s.host=j.host
   AND s.workdir=j.workdir AND s.helper=j.helper AND j.kind='"metrics_summary"'
WHERE s.kind='metrics';
