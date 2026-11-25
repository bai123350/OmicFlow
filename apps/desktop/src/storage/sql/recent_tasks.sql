-- Count the receipts currently retained for each logical task. Checking the
-- full host/step contract remains the responsibility of the detailed report.
WITH receipts AS (
    SELECT task_id, seq, host, step_count, workdir,
           CASE
               WHEN state = 'succeeded' AND exit_code = 0 THEN 'succeeded'
               WHEN state = 'failed' AND (exit_code IS NULL OR exit_code BETWEEN 1 AND 255) THEN 'failed'
               WHEN state = 'blocked' AND exit_code IS NULL THEN 'failed'
               WHEN state IN ('queued','pending','waiting','starting','running') AND exit_code IS NULL THEN 'in_progress'
               ELSE 'uncertain'
           END AS receipt_state
    FROM agent_jobs j
    WHERE NOT EXISTS (SELECT 1 FROM mixed_steps s WHERE s.child_id=j.task_id)
), tasks AS (
SELECT task_id, NULL AS topic, min(seq) AS first_job, count(DISTINCT host) AS host_count, max(step_count) AS step_count,
       count(*) AS operation_count,
       CASE WHEN min(workdir) = max(workdir) THEN min(workdir) END AS workdir,
       count(*) FILTER (WHERE receipt_state = 'succeeded') AS succeeded,
       count(*) FILTER (WHERE receipt_state = 'failed') AS failed,
       count(*) FILTER (WHERE receipt_state = 'uncertain') AS uncertain
FROM receipts
GROUP BY task_id
UNION ALL
SELECT p.id, p.topic, NULL, count(*) FILTER (WHERE s.kind='metrics'), count(*), count(*),
       NULL, count(*) FILTER (WHERE s.state='succeeded'),
       count(*) FILTER (WHERE s.state IN ('failed','blocked')),
       count(*) FILTER (WHERE s.state='unknown')
FROM mixed_plans p JOIN mixed_step_view s ON s.plan_id=p.id
GROUP BY p.id
)
SELECT tasks.* FROM tasks LEFT JOIN job_requests r ON r.id=tasks.task_id
ORDER BY r.rowid DESC, first_job DESC, task_id
LIMIT ?1 OFFSET ?2;
