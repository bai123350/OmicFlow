CREATE TABLE IF NOT EXISTS project_preferences (
    host TEXT NOT NULL,
    workdir TEXT NOT NULL,
    value TEXT NOT NULL CHECK(length(CAST(value AS BLOB)) BETWEEN 1 AND 1024),
    version INTEGER NOT NULL,
    updated_at_unix INTEGER NOT NULL,
    PRIMARY KEY(host, workdir)
) WITHOUT ROWID;
