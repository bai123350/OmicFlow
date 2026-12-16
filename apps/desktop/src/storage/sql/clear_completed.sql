UPDATE conversation SET revision = revision + 1, body = '{}' WHERE id = 1;
DELETE FROM jobs WHERE operation IN (
    SELECT operation FROM agent_jobs WHERE operation NOT IN (
        SELECT operation FROM mixed_steps WHERE operation IS NOT NULL
    ) AND task_id IN (
        SELECT task_id FROM agent_jobs GROUP BY task_id
        HAVING max(state NOT IN ('succeeded','failed','blocked'))=0
    )
);
DELETE FROM workflow_steps WHERE NOT EXISTS (SELECT 1 FROM jobs WHERE request_id=batch_id);
DELETE FROM workflow_contracts WHERE NOT EXISTS (SELECT 1 FROM workflow_steps WHERE request_id=workflow_contracts.id);
UPDATE job_requests SET turn = NULL WHERE turn IS NOT NULL;
