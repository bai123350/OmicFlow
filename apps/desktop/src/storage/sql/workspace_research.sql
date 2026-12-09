CREATE TABLE IF NOT EXISTS workspace_research_tasks (
    task_id TEXT PRIMARY KEY,
    session_id INTEGER NOT NULL,
    project TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('plan','job'))
);
CREATE INDEX IF NOT EXISTS workspace_research_task_scope
    ON workspace_research_tasks(session_id,project);

CREATE TABLE IF NOT EXISTS workspace_research_reports (
    session_id INTEGER NOT NULL,
    project TEXT NOT NULL,
    task_id TEXT NOT NULL,
    digest TEXT NOT NULL CHECK (length(digest)=64),
    byte_count INTEGER NOT NULL CHECK (byte_count>=0),
    UNIQUE (session_id,project,task_id,digest)
);
CREATE INDEX IF NOT EXISTS workspace_research_report_scope
    ON workspace_research_reports(session_id,project);

CREATE TABLE IF NOT EXISTS experiment_variants (
    child_id TEXT PRIMARY KEY REFERENCES mixed_plans(id),
    parent_id TEXT NOT NULL REFERENCES mixed_plans(id),
    changes TEXT NOT NULL,
    CHECK (child_id <> parent_id)
);
CREATE INDEX IF NOT EXISTS experiment_variants_by_parent ON experiment_variants(parent_id);
