CREATE TABLE IF NOT EXISTS agent_memories (
    host            TEXT NOT NULL,
    workdir         TEXT NOT NULL,
    name            TEXT NOT NULL CHECK(length(CAST(name AS BLOB)) BETWEEN 1 AND 128),
    value           TEXT NOT NULL CHECK(length(CAST(value AS BLOB)) BETWEEN 1 AND 1024),
    version         INTEGER NOT NULL CHECK(version > 0),
    updated_at_unix INTEGER NOT NULL,
    PRIMARY KEY(host, workdir, name)
) STRICT, WITHOUT ROWID;

CREATE INDEX IF NOT EXISTS agent_memories_recent
    ON agent_memories(host, workdir, version DESC, name);
