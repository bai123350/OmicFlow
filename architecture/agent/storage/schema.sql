-- Proposed v3 -> v4 additive SQLite migration, exercised only in the design harness.
-- Caller enables foreign_keys before BEGIN IMMEDIATE, checks user_version under
-- the write lock and advances it only after every statement and check succeeds.

CREATE TABLE research_runs (
    id              TEXT PRIMARY KEY NOT NULL,
    request_key     TEXT NOT NULL UNIQUE,
    parent_run_id   TEXT REFERENCES research_runs(id),
    goal            TEXT NOT NULL CHECK (length(trim(goal)) > 0),
    state           TEXT NOT NULL DEFAULT 'planning' CHECK (state IN (
                        'planning','ready','running','waiting','reconciling','paused',
                        'cancelling','cancelled','succeeded','partial','failed')),
    version         INTEGER NOT NULL DEFAULT 0 CHECK (version >= 0),
    active_plan_rev INTEGER,
    budget_json     TEXT NOT NULL DEFAULT '{}' CHECK (json_type(budget_json) = 'object'),
    created_at      INTEGER NOT NULL DEFAULT (unixepoch()),
    CHECK (parent_run_id IS NULL OR parent_run_id <> id),
    FOREIGN KEY (id, active_plan_rev) REFERENCES research_plans(run_id, plan_rev)
) STRICT;
CREATE INDEX research_active_runs ON research_runs(state, created_at)
    WHERE state NOT IN ('succeeded','partial','failed','cancelled');

CREATE TABLE research_plans (
    run_id          TEXT NOT NULL REFERENCES research_runs(id),
    plan_rev        INTEGER NOT NULL CHECK (plan_rev >= 1),
    goal            TEXT NOT NULL CHECK (length(trim(goal)) > 0),
    acceptance_json TEXT NOT NULL DEFAULT '{}' CHECK (json_type(acceptance_json) = 'object'),
    created_at      INTEGER NOT NULL DEFAULT (unixepoch()),
    PRIMARY KEY (run_id, plan_rev)
) STRICT, WITHOUT ROWID;

CREATE TABLE research_steps (
    run_id        TEXT NOT NULL,
    plan_rev      INTEGER NOT NULL,
    step_no       INTEGER NOT NULL CHECK (step_no >= 1),
    step_key      TEXT NOT NULL,
    kind          TEXT NOT NULL,
    contract_json TEXT NOT NULL DEFAULT '{}' CHECK (json_type(contract_json) = 'object'),
    state         TEXT NOT NULL DEFAULT 'ready' CHECK (state IN (
                      'waiting','ready','running','reconciling','verifying',
                      'accepted','blocked','failed','cancelled')),
    PRIMARY KEY (run_id, plan_rev, step_no),
    UNIQUE (run_id, plan_rev, step_key),
    FOREIGN KEY (run_id, plan_rev) REFERENCES research_plans(run_id, plan_rev)
) STRICT, WITHOUT ROWID;

-- step_no is a topological position within ONE revision, not a serial execution order.
CREATE TABLE research_dependencies (
    run_id      TEXT NOT NULL,
    plan_rev    INTEGER NOT NULL,
    step_no     INTEGER NOT NULL,
    requires_no INTEGER NOT NULL CHECK (requires_no < step_no),
    PRIMARY KEY (run_id, plan_rev, step_no, requires_no),
    FOREIGN KEY (run_id, plan_rev, step_no) REFERENCES research_steps(run_id, plan_rev, step_no),
    FOREIGN KEY (run_id, plan_rev, requires_no) REFERENCES research_steps(run_id, plan_rev, step_no)
) STRICT, WITHOUT ROWID;

CREATE TABLE research_actions (
    id            TEXT PRIMARY KEY NOT NULL,
    run_id        TEXT NOT NULL,
    plan_rev      INTEGER NOT NULL,
    step_no       INTEGER NOT NULL,
    action_key    TEXT NOT NULL,
    kind          TEXT NOT NULL CHECK (kind IN ('local_tool','model','mcp_tool','remote_job','verify')),
    tool          TEXT NOT NULL,
    tool_version  TEXT NOT NULL,
    args_json     TEXT NOT NULL DEFAULT '{}' CHECK (json_type(args_json) = 'object'),
    proposed_by   TEXT REFERENCES research_model_calls(action_id),
    tool_call_id  TEXT,
    state         TEXT,
    job_operation TEXT UNIQUE REFERENCES jobs(operation) ON DELETE RESTRICT,
    created_at    INTEGER NOT NULL DEFAULT (unixepoch()),
    UNIQUE (run_id, id),
    UNIQUE (id, kind),
    UNIQUE (run_id, plan_rev, step_no, action_key),
    FOREIGN KEY (run_id, plan_rev, step_no) REFERENCES research_steps(run_id, plan_rev, step_no),
    FOREIGN KEY (run_id, proposed_by) REFERENCES research_actions(run_id, id),
    CHECK (proposed_by IS NULL OR proposed_by <> id),
    CHECK (tool_call_id IS NULL OR proposed_by IS NOT NULL),
    CHECK ((kind = 'remote_job' AND job_operation IS NOT NULL AND state IS NULL)
        OR (kind <> 'remote_job' AND job_operation IS NULL AND state IS NOT NULL
            AND state IN ('queued','running','succeeded','failed','unknown','cancelled')))
) STRICT;

-- Adapted relational layout of MLflow v2.22.0 SqlParam (see references.md).
-- One Kagent action can identify one host's experiment inside a multi-host run.
CREATE TABLE research_params (
    action_id TEXT NOT NULL REFERENCES research_actions(id),
    key       TEXT NOT NULL CHECK (length(key) BETWEEN 1 AND 250 AND instr(key, char(0)) = 0),
    value     TEXT NOT NULL CHECK (length(value) <= 8000 AND instr(value, char(0)) = 0),
    PRIMARY KEY (action_id, key)
) STRICT, WITHOUT ROWID;

CREATE TABLE research_events (
    run_id       TEXT NOT NULL REFERENCES research_runs(id),
    seq          INTEGER NOT NULL CHECK (seq >= 1),
    event_key    TEXT NOT NULL,
    event_kind   TEXT NOT NULL,
    action_id    TEXT,
    payload_json TEXT NOT NULL DEFAULT '{}' CHECK (json_type(payload_json) = 'object'),
    created_at   INTEGER NOT NULL DEFAULT (unixepoch()),
    PRIMARY KEY (run_id, seq),
    UNIQUE (run_id, event_key),
    FOREIGN KEY (run_id, action_id) REFERENCES research_actions(run_id, id)
) STRICT, WITHOUT ROWID;

-- Only the context manifest (references, versions and budget) belongs here.
CREATE TABLE research_model_calls (
    action_id       TEXT PRIMARY KEY NOT NULL,
    action_kind     TEXT NOT NULL DEFAULT 'model' CHECK (action_kind = 'model'),
    provider        TEXT NOT NULL,
    model           TEXT NOT NULL,
    provider_request_id TEXT,
    context_json    TEXT NOT NULL CHECK (json_type(context_json) = 'object'),
    input_tokens    INTEGER CHECK (input_tokens >= 0),
    output_tokens   INTEGER CHECK (output_tokens >= 0),
    finish_reason   TEXT,
    FOREIGN KEY (action_id, action_kind) REFERENCES research_actions(id, kind)
) STRICT;

CREATE TABLE research_artifacts (
    run_id           TEXT NOT NULL,
    id               TEXT NOT NULL,
    source_action_id TEXT NOT NULL,
    origin_run_id    TEXT,
    origin_artifact_id TEXT,
    output_key       TEXT NOT NULL DEFAULT 'result' CHECK (length(trim(output_key)) > 0),
    kind             TEXT NOT NULL,
    storage          TEXT NOT NULL CHECK (storage IN ('managed','remote','doi','uri')),
    locator          TEXT NOT NULL CHECK (length(locator) > 0),
    sha256           TEXT CHECK (length(sha256) = 64 AND length(CAST(sha256 AS BLOB)) = 64
                                AND sha256 NOT GLOB '*[^0-9a-f]*'),
    byte_size        INTEGER CHECK (byte_size >= 0),
    media_type       TEXT,
    created_at       INTEGER NOT NULL DEFAULT (unixepoch()),
    PRIMARY KEY (run_id, id),
    UNIQUE (run_id, id, kind),
    UNIQUE (run_id, source_action_id, output_key),
    FOREIGN KEY (run_id, source_action_id) REFERENCES research_actions(run_id, id),
    FOREIGN KEY (origin_run_id, origin_artifact_id) REFERENCES research_artifacts(run_id, id),
    CHECK ((origin_run_id IS NULL AND origin_artifact_id IS NULL)
        OR (origin_run_id IS NOT NULL AND origin_artifact_id IS NOT NULL AND origin_run_id <> run_id)),
    CHECK (storage <> 'managed' OR (sha256 IS NOT NULL AND locator = sha256 AND byte_size IS NOT NULL))
) STRICT, WITHOUT ROWID;
CREATE INDEX research_artifact_content ON research_artifacts(sha256) WHERE storage = 'managed';
CREATE INDEX research_import_origin ON research_artifacts(origin_run_id, origin_artifact_id)
    WHERE origin_run_id IS NOT NULL;

-- Adapted from Local Deep Research's papers and paper_appearances models (MIT).
-- See references.md for the pinned source and attribution.
-- A paper without verified external IDs gets its own row, even if titles match.
CREATE TABLE research_papers (
    id            INTEGER PRIMARY KEY,
    doi           TEXT COLLATE NOCASE UNIQUE CHECK (doi <> '' AND doi = trim(doi)),
    arxiv_id      TEXT UNIQUE CHECK (arxiv_id <> '' AND arxiv_id = trim(arxiv_id)),
    pmid          TEXT UNIQUE CHECK (pmid <> '' AND pmid NOT GLOB '*[^0-9]*'),
    year          INTEGER CHECK (year BETWEEN 1 AND 9999),
    metadata_json TEXT NOT NULL DEFAULT '{}' CHECK (json_type(metadata_json) = 'object')
) STRICT;

CREATE TABLE research_paper_appearances (
    run_id        TEXT NOT NULL,
    artifact_id   TEXT NOT NULL,
    artifact_kind TEXT NOT NULL DEFAULT 'paper' CHECK (artifact_kind = 'paper'),
    paper_id      INTEGER NOT NULL REFERENCES research_papers(id),
    source_engine TEXT,
    PRIMARY KEY (run_id, artifact_id),
    FOREIGN KEY (run_id, artifact_id, artifact_kind) REFERENCES research_artifacts(run_id, id, kind)
) STRICT, WITHOUT ROWID;
CREATE INDEX research_appearances_by_paper ON research_paper_appearances(paper_id);

-- The same bytes may support several actions. Each input names its role.
CREATE TABLE research_action_inputs (
    run_id      TEXT NOT NULL,
    action_id   TEXT NOT NULL,
    role        TEXT NOT NULL,
    artifact_id TEXT NOT NULL,
    PRIMARY KEY (run_id, action_id, role, artifact_id),
    FOREIGN KEY (run_id, action_id) REFERENCES research_actions(run_id, id),
    FOREIGN KEY (run_id, artifact_id) REFERENCES research_artifacts(run_id, id)
) STRICT, WITHOUT ROWID;
CREATE INDEX research_input_consumers ON research_action_inputs(run_id, artifact_id);

CREATE TABLE research_evidence (
    run_id       TEXT NOT NULL,
    id           TEXT NOT NULL,
    artifact_id  TEXT NOT NULL,
    action_id    TEXT NOT NULL,
    kind         TEXT NOT NULL CHECK (kind IN ('bibliography','excerpt','metric')),
    locator      TEXT NOT NULL CHECK (length(locator) > 0),
    statement    TEXT NOT NULL,
    value_num    REAL,
    unit         TEXT,
    details_json TEXT NOT NULL DEFAULT '{}' CHECK (json_type(details_json) = 'object'),
    PRIMARY KEY (run_id, id),
    FOREIGN KEY (run_id, artifact_id) REFERENCES research_artifacts(run_id, id),
    FOREIGN KEY (run_id, action_id) REFERENCES research_actions(run_id, id),
    CHECK ((kind = 'metric' AND typeof(value_num) IN ('integer','real'))
        OR (kind <> 'metric' AND value_num IS NULL AND unit IS NULL))
) STRICT, WITHOUT ROWID;
CREATE INDEX research_evidence_source ON research_evidence(run_id, artifact_id);

CREATE TABLE research_claims (
    run_id             TEXT NOT NULL,
    id                 TEXT NOT NULL,
    report_artifact_id TEXT NOT NULL,
    report_kind        TEXT NOT NULL DEFAULT 'report' CHECK (report_kind = 'report'),
    claim_text         TEXT NOT NULL CHECK (length(trim(claim_text)) > 0),
    PRIMARY KEY (run_id, id),
    FOREIGN KEY (run_id, report_artifact_id, report_kind) REFERENCES research_artifacts(run_id, id, kind)
) STRICT, WITHOUT ROWID;
CREATE INDEX research_report_claims ON research_claims(run_id, report_artifact_id);

CREATE TABLE research_claim_evidence (
    run_id      TEXT NOT NULL,
    claim_id    TEXT NOT NULL,
    evidence_id TEXT NOT NULL,
    relation    TEXT NOT NULL DEFAULT 'supports' CHECK (relation IN ('supports','contradicts','limits')),
    PRIMARY KEY (run_id, claim_id, evidence_id, relation),
    FOREIGN KEY (run_id, claim_id) REFERENCES research_claims(run_id, id),
    FOREIGN KEY (run_id, evidence_id) REFERENCES research_evidence(run_id, id)
) STRICT, WITHOUT ROWID;
CREATE INDEX research_evidence_claims ON research_claim_evidence(run_id, evidence_id);
