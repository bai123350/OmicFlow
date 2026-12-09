CREATE TABLE IF NOT EXISTS research_report_exports (
    request_id TEXT PRIMARY KEY,
    session_id INTEGER NOT NULL,
    project TEXT NOT NULL,
    task_id TEXT NOT NULL,
    question TEXT NOT NULL,
    pending_markdown TEXT,
    evidence_package TEXT,
    sha256 TEXT,
    byte_count INTEGER NOT NULL CHECK(byte_count >= 0),
    CHECK ((pending_markdown IS NOT NULL AND sha256 IS NULL) OR
           (pending_markdown IS NULL AND sha256 IS NOT NULL AND length(sha256) = 64))
);

CREATE TABLE IF NOT EXISTS literature_summaries (
    session_id INTEGER NOT NULL,
    project TEXT NOT NULL,
    receipt TEXT NOT NULL,
    title TEXT NOT NULL,
    markdown TEXT NOT NULL,
    evidence_package TEXT,
    PRIMARY KEY(session_id,project,receipt)
);
