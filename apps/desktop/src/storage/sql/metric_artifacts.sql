CREATE TABLE IF NOT EXISTS metric_artifacts (
    operation TEXT PRIMARY KEY,
    request_id TEXT NOT NULL,
    host TEXT NOT NULL,
    helper TEXT NOT NULL,
    workdir TEXT NOT NULL,
    fingerprint TEXT NOT NULL,
    output TEXT NOT NULL,
    capture TEXT NOT NULL CHECK(json_valid(capture))
);
CREATE TRIGGER IF NOT EXISTS metric_artifact_forget AFTER DELETE ON jobs BEGIN
    DELETE FROM metric_artifacts WHERE operation=OLD.operation;
END;
