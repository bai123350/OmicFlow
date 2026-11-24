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
    FROM agent_jobs
)
SELECT task_id, count(DISTINCT host) AS host_count, max(step_count) AS step_count,
       count(*) AS operation_count,
       CASE WHEN min(workdir) = max(workdir) THEN min(workdir) END AS workdir,
       count(*) FILTER (WHERE receipt_state = 'succeeded') AS succeeded,
       count(*) FILTER (WHERE receipt_state = 'failed') AS failed,
       count(*) FILTER (WHERE receipt_state = 'uncertain') AS uncertain
FROM receipts
GROUP BY task_id
ORDER BY min(seq) DESC, task_id
LIMIT ?1 OFFSET ?2;
