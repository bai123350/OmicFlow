-- All task payloads live in the corresponding immutable, project-bound version.
CREATE TABLE IF NOT EXISTS desktop_study_tasks (
    request TEXT PRIMARY KEY, project TEXT NOT NULL, session INTEGER NOT NULL, study INTEGER NOT NULL,
    initial INTEGER NOT NULL, created INTEGER NOT NULL DEFAULT (unixepoch()),
    state TEXT NOT NULL CHECK(state IN ('queued','fetching','finished','interrupted')),
    lease TEXT, expires INTEGER NOT NULL DEFAULT 0,
    FOREIGN KEY(project,study) REFERENCES desktop_studies(project,id) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS study_task_due ON desktop_study_tasks(state,expires,created);
CREATE UNIQUE INDEX IF NOT EXISTS study_one_search ON desktop_study_tasks(study)
    WHERE state IN ('queued','fetching');
CREATE TABLE IF NOT EXISTS desktop_study_monitor (
    study INTEGER PRIMARY KEY REFERENCES desktop_studies(id) ON DELETE CASCADE,
    paused INTEGER NOT NULL DEFAULT 0, checked INTEGER NOT NULL DEFAULT 0,
    retry INTEGER NOT NULL DEFAULT 0, error TEXT
);
CREATE TABLE IF NOT EXISTS desktop_study_heartbeat (
    host TEXT PRIMARY KEY, last_seen INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS study_type_history ON desktop_study_versions(study,kind,id DESC);
CREATE INDEX IF NOT EXISTS study_peer_history ON desktop_study_versions(study,origin,id DESC)
    WHERE kind='peer_review';
