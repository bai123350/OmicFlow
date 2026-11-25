-- Before 0.3 the public bibliography topic also served as the task goal.
ALTER TABLE mixed_plans ADD COLUMN goal TEXT;
CREATE TABLE research_decisions (
    plan_id TEXT PRIMARY KEY,
    revision INTEGER NOT NULL DEFAULT 1,
    model TEXT NOT NULL CHECK(json_valid(model)),
    checkpoint TEXT NOT NULL CHECK(json_valid(checkpoint)),
    lease TEXT,
    expires INTEGER NOT NULL DEFAULT 0,
    dirty INTEGER NOT NULL DEFAULT 1
);
CREATE VIEW eligible_mixed_steps AS
SELECT s.plan_id,s.ordinal FROM mixed_steps s LEFT JOIN research_decisions d ON d.plan_id=s.plan_id
WHERE d.plan_id IS NULL OR json_extract(d.model,'$.provider')='local'
   OR EXISTS (SELECT 1 FROM json_each(d.checkpoint,'$.approved') a WHERE a.value=s.ordinal);

-- Only mutations that can affect the branch contract or its final evidence
-- wake a waiting review. Poll cursors, live log output and reasons are ignored.
CREATE TRIGGER decision_step_change AFTER UPDATE OF state,evidence,operation,host,workdir,helper,dependencies ON mixed_steps BEGIN
    UPDATE research_decisions SET dirty=1 WHERE plan_id=NEW.plan_id;
END;
CREATE TRIGGER decision_job_change AFTER UPDATE OF state,exit_code,output,workdir,helper,host ON jobs
WHEN NEW.state<>OLD.state OR NEW.exit_code IS NOT OLD.exit_code OR NEW.workdir<>OLD.workdir
  OR NEW.host<>OLD.host OR NEW.helper<>OLD.helper
  OR (NEW.state IN ('succeeded','failed','blocked') AND NEW.output<>OLD.output)
BEGIN
    UPDATE research_decisions SET dirty=1 WHERE plan_id=(SELECT plan_id FROM mixed_steps WHERE operation=NEW.operation);
END;
CREATE TRIGGER decision_event_removed AFTER DELETE ON workflow_events BEGIN
    UPDATE research_decisions SET dirty=1 WHERE plan_id=(SELECT plan_id FROM mixed_steps WHERE operation=OLD.operation);
END;
