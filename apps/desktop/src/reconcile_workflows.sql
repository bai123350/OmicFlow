-- A definitive failure anywhere upstream blocks all descendants on every host.
UPDATE jobs SET state='blocked', detail='前置步骤失败，后续步骤未启动。', version=version+1
WHERE state='waiting' AND request_id IN (
    SELECT child.batch_id FROM workflow_steps child
    JOIN workflow_steps prior ON prior.request_id=child.request_id AND prior.ordinal<child.ordinal
    JOIN jobs p ON p.request_id=prior.batch_id
    WHERE p.state IN ('blocked','failed')
);
-- A whole-step barrier. Missing or ambiguous receipts keep successors waiting.
UPDATE jobs SET state='queued', version=version+1
WHERE state='waiting' AND request_id IN (
    SELECT child.batch_id FROM workflow_steps child
    JOIN workflow_contracts c ON c.id=child.request_id
    JOIN workflow_steps prior ON prior.request_id=child.request_id AND prior.ordinal=child.ordinal-1
    WHERE NOT EXISTS (
        SELECT 1 FROM json_each(c.hosts) expected
        WHERE NOT EXISTS (
            SELECT 1 FROM jobs p WHERE p.request_id=prior.batch_id AND p.host=expected.value
            AND p.state='succeeded' AND p.exit_code=0
        )
    )
);
