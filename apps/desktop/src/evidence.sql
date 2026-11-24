CREATE TABLE IF NOT EXISTS job_log_progress (
    operation TEXT PRIMARY KEY NOT NULL,
    stdout_cursor TEXT NOT NULL DEFAULT '{}',
    stderr_cursor TEXT NOT NULL DEFAULT '{}',
    version INTEGER NOT NULL DEFAULT 0,
    status TEXT NOT NULL DEFAULT 'pending',
    detail TEXT NOT NULL DEFAULT '',
    next_poll INTEGER NOT NULL DEFAULT 0,
    failures INTEGER NOT NULL DEFAULT 0,
    dropped INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS job_log_due ON job_log_progress(next_poll) WHERE status <> 'complete';
CREATE TABLE IF NOT EXISTS job_findings (
    id INTEGER PRIMARY KEY,
    operation TEXT NOT NULL,
    stream TEXT NOT NULL,
    start_offset INTEGER NOT NULL,
    end_offset INTEGER NOT NULL,
    kind TEXT NOT NULL,
    excerpt TEXT NOT NULL,
    UNIQUE(operation,stream,start_offset)
);
CREATE INDEX IF NOT EXISTS job_finding_order ON job_findings(operation,id);
CREATE TRIGGER IF NOT EXISTS job_log_enroll AFTER INSERT ON jobs BEGIN
    INSERT INTO job_log_progress(operation) VALUES (NEW.operation);
END;
CREATE TRIGGER IF NOT EXISTS job_log_forget AFTER DELETE ON jobs BEGIN
    DELETE FROM job_log_progress WHERE operation=OLD.operation;
    DELETE FROM job_findings WHERE operation=OLD.operation;
END;
-- Existing active jobs resume immediately. Older finished jobs are enrolled
-- when the user opens their evidence or asks about them.
INSERT OR IGNORE INTO job_log_progress(operation)
    SELECT operation FROM jobs WHERE state NOT IN ('succeeded','failed');
