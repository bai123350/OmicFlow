-- Proposed replacement for JUST the jobs DELETE inside ChatStore::clear's
-- transaction. Subsequent workflow cleanup and request tombstones still run.
-- Select whole logical tasks: keep every peer and prerequisite if any
-- operation is still active or provides provenance for a research action.
DELETE FROM jobs WHERE operation IN (
    SELECT member.operation FROM agent_jobs AS member
    JOIN (
        SELECT j.task_id
        FROM agent_jobs AS j
        LEFT JOIN research_actions AS a ON a.job_operation = j.operation
        GROUP BY j.task_id
        HAVING max(j.state NOT IN ('succeeded','failed','blocked')) = 0
           AND count(a.job_operation) = 0
    ) AS removable ON removable.task_id = member.task_id
);
