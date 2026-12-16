-- A project may contain several studies. Chat IDs are provenance, not owners.
CREATE TABLE IF NOT EXISTS desktop_studies(
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    project TEXT NOT NULL, title TEXT NOT NULL,
    UNIQUE(project,id)
);
CREATE TABLE IF NOT EXISTS desktop_study_selection(
    project TEXT NOT NULL, session INTEGER NOT NULL, study INTEGER NOT NULL,
    PRIMARY KEY(project,session),
    FOREIGN KEY(project,study) REFERENCES desktop_studies(project,id) ON DELETE CASCADE
);
CREATE TABLE IF NOT EXISTS desktop_study_versions(
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    project TEXT NOT NULL, study INTEGER NOT NULL, session INTEGER NOT NULL,
    kind TEXT NOT NULL, origin TEXT NOT NULL,
    digest TEXT NOT NULL, body TEXT NOT NULL,
    created TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
    FOREIGN KEY(project,study) REFERENCES desktop_studies(project,id) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS desktop_study_history ON desktop_study_versions(study,id DESC);
CREATE INDEX IF NOT EXISTS desktop_study_origin ON desktop_study_versions(project,session,kind,origin,id DESC);
-- A delayed receipt must never resurrect a deleted study in another archive.
CREATE TABLE IF NOT EXISTS desktop_study_retired(
    session INTEGER NOT NULL, kind TEXT NOT NULL, origin TEXT NOT NULL,
    PRIMARY KEY(session,kind,origin)
);
CREATE TRIGGER IF NOT EXISTS desktop_study_forget BEFORE DELETE ON desktop_studies
BEGIN
    INSERT OR IGNORE INTO desktop_study_retired(session,kind,origin)
        SELECT session,kind,origin FROM desktop_study_versions WHERE study=OLD.id;
END;
