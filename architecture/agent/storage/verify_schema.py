"""Verify the proposed v6 design using disposable in-memory and file-backed databases."""

import hashlib
import re
import sqlite3
import unittest
from contextlib import closing
from pathlib import Path
from tempfile import TemporaryDirectory


DESIGN = Path(__file__).resolve().parent
STORAGE = DESIGN.parents[2] / "apps/desktop/src/storage"
CHAT_RS = (STORAGE / "chat.rs").read_text(encoding="utf-8")
DDL = (DESIGN / "schema.sql").read_text(encoding="utf-8")
BATCH = re.compile(r'tx\.execute_batch\(\s*(?:"([^"]+)"|include_str!\("([^"]+)"\))\s*,?\s*\)')


def apply_desktop_batches(db, rust):
    # Read the actual SQL used by ChatStore, including its logfile triggers and views.
    batches = BATCH.findall(rust)
    if not batches:
        raise AssertionError("ChatStore SQL changed; review the desktop fixture")
    for literal, include in batches:
        db.executescript(literal or (STORAGE / include).read_text(encoding="utf-8"))


def apply_in_transaction(db, script):
    # executescript() implicitly commits an existing transaction in Python 3.10.
    # complete_statement() also handles semicolons inside trigger bodies or strings.
    start = 0
    for end in re.finditer(";", script):
        candidate = script[start:end.end()]
        if sqlite3.complete_statement(candidate):
            db.execute(candidate)
            start = end.end()
    db.execute(script[start:])


def migrate(db, ddl=DDL):
    if db.execute("PRAGMA foreign_keys").fetchone() != (1,):
        raise ValueError("Enable foreign_keys on this connection before migrating")
    db.execute("BEGIN IMMEDIATE")
    try:
        version = db.execute("PRAGMA user_version").fetchone()[0]
        if version == 5:
            apply_in_transaction(db, ddl)
            if db.execute("PRAGMA foreign_key_check").fetchone() is not None:
                raise ValueError("foreign key check failed")
            if db.execute("PRAGMA integrity_check").fetchall() != [("ok",)]:
                raise ValueError("integrity check failed")
            db.execute("PRAGMA user_version = 6")
        elif version != 6:
            raise ValueError(f"expected a v5 or v6 design fixture, got v{version}")
        db.commit()
    except Exception:
        db.rollback()
        raise
    return version == 5


class ResearchSchemaTest(unittest.TestCase):
    def setUp(self):
        self.db = sqlite3.connect(":memory:", isolation_level=None)
        self.addCleanup(self.db.close)
        self.db.execute("PRAGMA foreign_keys = ON")
        schema, version_marker, _ = CHAT_RS.partition('tx.pragma_update(None, "user_version", 5)')
        self.assertTrue(version_marker, "Review v5 setup against ChatStore migrations")
        apply_desktop_batches(self.db, schema)
        # ChatStore also installs these additive v5 structures on each older desktop database.
        for filename in ("workflow_events.sql", "mixed.sql", "decision.sql", "control.sql", "metric_artifacts.sql", "report_exports.sql"):
            self.db.executescript((STORAGE / "sql" / filename).read_text(encoding="utf-8"))
        self.db.execute("PRAGMA user_version = 5")

    def old_job(self, operation, request):
        self.db.execute("INSERT INTO job_requests(id,turn) VALUES (?, '{}')", (request,))
        self.db.execute(
            """INSERT INTO jobs(operation,request_id,host,helper,workdir,kind,fingerprint,
                                reason,state,exit_code)
               VALUES (?,?,'node-a','remote/kagent_tmux.py','/srv/experiment',
                       '"metrics_summary"','fixture-binding','fixture','succeeded',0)""",
            (operation, request),
        )

    def add_run(self, run):
        self.db.execute("INSERT INTO research_runs(id,request_key,goal) VALUES (?,?,?)",
                        (run, run + "-request", "Compare experiment metrics"))
        self.db.execute("INSERT INTO research_plans(run_id,plan_rev,goal) VALUES (?,1,?)",
                        (run, "Compare experiment metrics"))
        self.db.execute("UPDATE research_runs SET active_plan_rev=1 WHERE id=?", (run,))
        self.db.executemany(
            """INSERT INTO research_steps(run_id,plan_rev,step_no,step_key,kind)
               VALUES (?,1,?,?,?)""",
            [(run, 1, "measure", "metrics"), (run, 2, "report", "report")],
        )
        self.db.execute(
            "INSERT INTO research_dependencies(run_id,plan_rev,step_no,requires_no) VALUES (?,1,2,1)",
            (run,),
        )

    def test_atomic_upgrade_and_unlinked_legacy_clear(self):
        self.old_job("old-op", "old-request")
        with self.assertRaises(sqlite3.OperationalError):
            migrate(self.db, DDL + "\nSELECT * FROM deliberately_missing_table;")
        self.assertEqual(self.db.execute("PRAGMA user_version").fetchone(), (5,))
        self.assertFalse(self.db.execute(
            "SELECT 1 FROM sqlite_master WHERE name='research_runs'").fetchone())
        self.assertTrue(migrate(self.db))
        self.assertFalse(migrate(self.db))
        self.assertEqual(self.db.execute("PRAGMA user_version").fetchone(), (6,))
        self.assertEqual(self.db.execute(
            "SELECT task_id,state,exit_code FROM agent_jobs WHERE operation='old-op'"
        ).fetchone(), ("old-request", "succeeded", 0))
        clear = CHAT_RS.split("pub async fn clear(", 1)[1].split("#[cfg(test)]", 1)[0]
        apply_desktop_batches(self.db, clear)
        self.assertEqual(self.db.execute("SELECT count(*) FROM jobs").fetchone(), (0,))
        self.assertEqual(self.db.execute("SELECT count(*) FROM job_log_progress").fetchone(), (0,))
        self.assertEqual(self.db.execute("SELECT turn FROM job_requests").fetchone(), (None,))

    def test_experiment_params_on_two_hosts(self):
        self.old_job("op-a", "shared-batch")
        self.db.execute("""INSERT INTO jobs(operation,request_id,host,helper,workdir,kind,
                                            fingerprint,reason,state,exit_code)
                           SELECT 'op-b',request_id,'node-b',helper,workdir,kind,
                                  fingerprint,reason,state,exit_code FROM jobs WHERE operation='op-a'""")
        migrate(self.db)
        self.add_run("comparison")
        self.db.executemany(
            """INSERT INTO research_actions(id,run_id,plan_rev,step_no,action_key,kind,tool,
                                            tool_version,job_operation)
               VALUES (?,'comparison',1,1,?,'remote_job','metrics','1',?)""",
            [("a", "node-a", "op-a"), ("b", "node-b", "op-b")],
        )
        insert = "INSERT INTO research_params(action_id,key,value) VALUES (?,?,?)"
        self.db.executemany(insert, [("a", "seed", "42"), ("b", "seed", "7")])
        for invalid in [("a", "seed", "7"), ("missing", "seed", "42"), ("a", "", "42"),
                        ("a", "x" * 251, "42"), ("a", "notes", "x" * 8001), ("a", "seed2", None)]:
            with self.subTest(invalid=invalid), self.assertRaises(sqlite3.IntegrityError):
                self.db.execute(insert, invalid)
        rows = self.db.execute("""SELECT j.host,p.value FROM research_params p
                                  JOIN research_actions a ON a.id=p.action_id
                                  JOIN jobs j ON j.operation=a.job_operation
                                  WHERE a.run_id=? AND p.key=? ORDER BY j.host""",
                               ("comparison", "seed")).fetchall()
        self.assertEqual(rows, [("node-a", "42"), ("node-b", "7")])

    def test_paper_catalog_preserves_each_runs_sources(self):
        migrate(self.db)
        doi = "10.1234/example"
        title = '{"title":"A reproducible experiment"}'
        paper = "INSERT INTO research_papers(doi,metadata_json) VALUES (?,?)"
        paper_id = self.db.execute(paper, (doi, title)).lastrowid
        with self.assertRaises(sqlite3.IntegrityError):
            self.db.execute(paper, (doi, title))
        first = self.db.execute(paper, (None, title)).lastrowid
        second = self.db.execute(paper, (None, title)).lastrowid
        self.assertNotEqual(first, second)

        appearance = """INSERT INTO research_paper_appearances(run_id,artifact_id,paper_id,source_engine)
                        VALUES (?,?,?,?)"""
        artifact = """INSERT INTO research_artifacts(run_id,id,source_action_id,output_key,kind,storage,locator)
                      VALUES (?,?,?,?,?,?,?)"""
        sources = [("review-a", "hit-a", "crossref", "doi", doi),
                   ("review-b", "hit-b", "publisher", "uri", "https://example.org/papers/example")]
        for run, hit, engine, storage, locator in sources:
            self.add_run(run)
            self.db.execute("""INSERT INTO research_actions(id,run_id,plan_rev,step_no,action_key,kind,
                               tool,tool_version,state) VALUES (?,?,1,1,'search','local_tool',?,'1','succeeded')""",
                            (run + "-search", run, engine))
            self.db.execute(artifact, (run, hit, run + "-search", hit, "paper", storage, locator))
            self.db.execute(appearance, (run, hit, paper_id, engine))

        rows = self.db.execute("""SELECT s.run_id,s.artifact_id,s.source_engine,a.storage,a.locator
                                  FROM research_paper_appearances s
                                  JOIN research_artifacts a ON (a.run_id,a.id)=(s.run_id,s.artifact_id)
                                  WHERE s.paper_id=? ORDER BY s.run_id""", (paper_id,)).fetchall()
        self.assertEqual(rows, sources)
        self.db.execute(artifact, ("review-a", "report", "review-a-search", "report", "report",
                                   "uri", "https://example.org/report"))
        for invalid_hit in ("hit-b", "missing", "report"):
            with self.subTest(hit=invalid_hit), self.assertRaises(sqlite3.IntegrityError):
                self.db.execute(appearance, ("review-a", invalid_hit, paper_id, "crossref"))
        with self.assertRaises(sqlite3.IntegrityError):
            self.db.execute("DELETE FROM research_papers WHERE id=?", (paper_id,))

    def test_report_provenance_and_scope(self):
        self.old_job("op", "legacy-request")
        migrate(self.db)
        self.add_run("run-a")
        self.add_run("run-b")
        action = """INSERT INTO research_actions(
            id,run_id,plan_rev,step_no,action_key,kind,tool,tool_version,state,job_operation)
            VALUES (?,?,1,?,?,?,?,?,?,?)"""
        self.db.execute(action, ("measure-a", "run-a", 1, "attempt-1", "remote_job",
                                 "metrics", "1", None, "op"))
        for run, writer in [("run-a", "write-a"), ("run-b", "write-b")]:
            self.db.execute(action, (writer, run, 2, "draft", "local_tool",
                                     "write-report", "1", "succeeded", None))
        artifact = """INSERT INTO research_artifacts(run_id,id,source_action_id,kind,storage,locator)
                      VALUES (?,?,?,?,?,?)"""
        self.db.execute(artifact, ("run-a", "metrics", "measure-a", "metrics", "remote",
                                   "metrics.csv"))
        report = b"Observed accuracy was 84%."
        digest = hashlib.sha256(report).hexdigest()
        managed = """INSERT INTO research_artifacts
                     (run_id,id,source_action_id,kind,storage,locator,sha256,byte_size)
                     VALUES ('run-a','report','write-a','report','managed',?,?,?)"""
        with self.assertRaises(sqlite3.IntegrityError):
            self.db.execute(managed, ("report.md", digest, len(report)))
        self.db.execute(managed, (digest, digest, len(report)))
        self.db.execute("""INSERT INTO research_artifacts
                           (run_id,id,source_action_id,output_key,kind,storage,locator,sha256,byte_size)
                           VALUES ('run-a','report-copy','write-a','export','report','managed',?,?,?)""",
                        (digest, digest, len(report)))
        self.db.execute("""INSERT INTO research_action_inputs(run_id,action_id,role,artifact_id)
                           VALUES ('run-a','write-a','metrics','metrics')""")
        self.db.execute("""INSERT INTO research_evidence(run_id,id,artifact_id,action_id,kind,locator,
                           statement,value_num,unit) VALUES ('run-a','ev','metrics','measure-a','metric',
                           'row 2, column accuracy','Test accuracy',84,'percent')""")
        self.db.execute("""INSERT INTO research_claims(run_id,id,report_artifact_id,claim_text)
                           VALUES ('run-a','claim','report','Observed accuracy was 84%')""")
        with self.assertRaises(sqlite3.IntegrityError):
            self.db.execute("UPDATE research_claims SET report_artifact_id='metrics' WHERE id='claim'")
        self.db.execute("""INSERT INTO research_claim_evidence(run_id,claim_id,evidence_id)
                           VALUES ('run-a','claim','ev')""")
        readme = (DESIGN / "README.md").read_text(encoding="utf-8")
        report_query, = re.findall(r"^```sql\n(.*?)\n```$", readme, re.MULTILINE | re.DOTALL)
        source = self.db.execute(report_query, {"run_id": "run-a", "claim_id": "claim"}).fetchone()
        self.assertEqual(source, ("Observed accuracy was 84%", "supports", "metric",
                                  "row 2, column accuracy", 84, "percent", "remote",
                                  "metrics.csv", None, "node-a", "/srv/experiment", "op"))
        with self.assertRaises(sqlite3.IntegrityError):
            self.db.execute(artifact, ("run-b", "other", "measure-a", "metrics", "remote", "m.csv"))
        imported = """INSERT INTO research_artifacts
                      (run_id,id,source_action_id,kind,storage,locator,sha256,byte_size,
                       origin_run_id,origin_artifact_id)
                      VALUES ('run-b','baseline','write-b','report','managed',?,?,?,'run-a',?)"""
        with self.assertRaises(sqlite3.IntegrityError):
            self.db.execute(imported, (digest, digest, len(report), "missing"))
        self.db.execute(imported, (digest, digest, len(report), "report-copy"))
        with self.assertRaises(sqlite3.IntegrityError):
            self.db.execute("DELETE FROM research_artifacts WHERE run_id='run-a' AND id='report-copy'")
        with self.assertRaises(sqlite3.IntegrityError):
            self.db.execute("""INSERT INTO research_dependencies(run_id,plan_rev,step_no,requires_no)
                               VALUES ('run-a',1,1,2)""")
        with self.assertRaises(sqlite3.IntegrityError):
            self.db.execute("DELETE FROM jobs WHERE operation='op'")
        self.assertEqual(self.db.execute("PRAGMA foreign_key_check").fetchall(), [])
        self.assertEqual(self.db.execute("PRAGMA integrity_check").fetchone(), ("ok",))

    def test_revision_events_and_model_calls(self):
        migrate(self.db)
        self.add_run("run-a")
        self.db.executemany(
            """INSERT INTO research_actions(id,run_id,plan_rev,step_no,action_key,kind,
                                            tool,tool_version,state)
               VALUES (?,'run-a',1,1,?,?,?,'1','succeeded')""",
            [("infer-a", "infer-1", "model", "review"), ("check-a", "check-1", "verify", "validate")],
        )
        call = """INSERT INTO research_model_calls(action_id,provider,model,context_json)
                  VALUES (?,'fixture','fixture-model','{"plan_rev":1}')"""
        with self.assertRaises(sqlite3.IntegrityError):
            self.db.execute(call, ("check-a",))
        self.db.execute(call, ("infer-a",))
        # A provider's tool-call ID can describe one logical proposal expanded to several hosts.
        self.db.execute("""UPDATE research_actions SET proposed_by='infer-a',tool_call_id='provider-tool'
                           WHERE id='check-a'""")
        self.add_run("run-b")
        with self.assertRaises(sqlite3.IntegrityError):
            self.db.execute("""INSERT INTO research_actions(id,run_id,plan_rev,step_no,action_key,kind,
                               tool,tool_version,state,proposed_by)
                               VALUES ('other','run-b',1,1,'check','verify','verify','1','queued','infer-a')""")
        with self.assertRaises(sqlite3.IntegrityError):
            self.db.execute("UPDATE research_model_calls SET action_id='check-a' WHERE action_id='infer-a'")
        with self.assertRaises(sqlite3.IntegrityError):
            self.db.execute("UPDATE research_actions SET kind='verify' WHERE id='infer-a'")
        transition = """UPDATE research_runs SET version=version+1,state='running'
                        WHERE id='run-a' AND version=?"""
        event = """INSERT INTO research_events(run_id,seq,event_key,event_kind,action_id)
                   VALUES ('run-a',?,'observation-1','model.finished','infer-a')"""
        self.db.execute("BEGIN IMMEDIATE")
        self.assertEqual(self.db.execute(transition, (0,)).rowcount, 1)
        self.db.execute(event, (1,))
        self.db.commit()
        self.assertEqual(self.db.execute(transition, (0,)).rowcount, 0)
        with self.assertRaises(sqlite3.IntegrityError):
            self.db.execute(event, (2,))
        self.assertEqual(self.db.execute("SELECT count(*) FROM research_events").fetchone(), (1,))

    def test_file_upgrade_backup_and_reopen(self):
        self.old_job("durable-op", "request")
        memory = ("node-a", "/lab", "dataset", "reference-v1", 3, 123)
        self.db.execute("INSERT INTO agent_memories(host,workdir,name,value,version,updated_at_unix)"
                        " VALUES (?,?,?,?,?,?)", memory)
        with TemporaryDirectory() as directory:
            path = Path(directory) / "conversation.sqlite3"
            backup_path = Path(directory) / "before-v6.sqlite3"
            with closing(sqlite3.connect(path, isolation_level=None)) as db:
                self.db.backup(db)
                with closing(sqlite3.connect(backup_path)) as backup:
                    db.backup(backup)
                db.execute("PRAGMA foreign_keys=OFF")
                with self.assertRaisesRegex(ValueError, "foreign_keys"):
                    migrate(db)
                db.execute("PRAGMA foreign_keys=ON")
                self.assertTrue(migrate(db))
                db.execute("INSERT INTO research_runs(id,request_key,goal) VALUES ('r','q','reopen')")
            for file, version in ((path, 6), (backup_path, 5)):
                with closing(sqlite3.connect(file.as_uri() + "?mode=ro", uri=True)) as reader:
                    self.assertEqual(reader.execute("PRAGMA user_version").fetchone(), (version,))
                    self.assertEqual(reader.execute("SELECT operation FROM jobs").fetchone(), ("durable-op",))
                    self.assertEqual(reader.execute(
                        "SELECT host,workdir,name,value,version,updated_at_unix FROM agent_memories"
                    ).fetchall(), [memory])
                    if version == 6:
                        self.assertEqual(reader.execute("SELECT goal FROM research_runs").fetchone(), ("reopen",))
                    else:
                        self.assertIsNone(reader.execute(
                            "SELECT 1 FROM sqlite_schema WHERE name='research_runs'").fetchone())
                    self.assertEqual(reader.execute("PRAGMA integrity_check").fetchall(), [("ok",)])

    def test_rejects_experimental_v4_before_adding_research_tables(self):
        self.db.execute("PRAGMA user_version = 4")
        with self.assertRaisesRegex(ValueError, "got v4"):
            migrate(self.db)
        self.assertEqual(self.db.execute("PRAGMA user_version").fetchone(), (4,))
        self.assertIsNone(self.db.execute(
            "SELECT 1 FROM sqlite_schema WHERE name='research_runs'"
        ).fetchone())

    def test_v6_clear_preserves_whole_referenced_workflow(self):
        migrate(self.db)
        self.add_run("research")
        for task in ("linked", "expired"):
            self.db.execute("INSERT INTO job_requests(id,turn) VALUES (?, '{}')", (task,))
            self.db.execute("INSERT INTO workflow_contracts VALUES (?, ?, 2)", (task, '["a","b"]'))
            for ordinal in (1, 2):
                batch = f"{task}-{ordinal}"
                self.db.execute("INSERT INTO workflow_steps VALUES (?,?,?)", (task, ordinal, batch))
                for host in ("a", "b"):
                    operation = f"{batch}-{host}"
                    self.db.execute("""INSERT INTO jobs(operation,request_id,host,helper,workdir,
                        kind,fingerprint,reason,state,exit_code)
                        VALUES (?,?,?,'helper','/lab','"metrics_summary"','binding','test','succeeded',0)""",
                                    (operation, batch, host))
                    self.db.execute("""INSERT INTO job_findings(operation,stream,start_offset,end_offset,kind,excerpt)
                        VALUES (?,'stderr',0,3,'warning','e01')""", (operation,))
        self.old_job("active-op", "running-request")
        self.db.execute("UPDATE jobs SET state='running',exit_code=NULL,version=version+1 WHERE operation='active-op'")
        self.db.execute("""INSERT INTO research_actions(id,run_id,plan_rev,step_no,action_key,
            kind,tool,tool_version,job_operation) VALUES ('m','research',1,1,'1',
            'remote_job','metrics','1','linked-2-b')""")
        self.db.execute("""INSERT INTO research_artifacts(run_id,id,source_action_id,kind,storage,locator)
                           VALUES ('research','file','m','metrics','remote','metrics.csv')""")
        self.db.execute("UPDATE conversation SET body=? WHERE id=1", ('{"turns":[]}',))
        self.db.execute("INSERT INTO project_preferences VALUES ('a','/lab','Preserve DOI',1,123)")
        self.db.execute("""INSERT INTO agent_memories(host,workdir,name,value,version,updated_at_unix)
                           VALUES ('a','/lab','baseline','run-42',1,123)""")
        self.db.execute("INSERT INTO chat_model_preference VALUES (1,?)", ('{"provider":"local"}',))

        # Exercise the proposed DELETE in precisely the existing clear transaction.
        clear_source = CHAT_RS.split("pub async fn clear(", 1)[1]
        clear_sql = BATCH.search(clear_source).group(1)
        replacement = (DESIGN / "clear_completed_jobs.sql").read_text(encoding="utf-8")
        clear_sql, changes = re.subn(r"DELETE FROM jobs WHERE.*?;", lambda _: replacement,
                                     clear_sql, count=1, flags=re.DOTALL)
        self.assertEqual(changes, 1)
        linked = [f"linked-{n}-{h}" for n in (1, 2) for h in ("a", "b")]

        def column(query):
            return [row[0] for row in self.db.execute(query)]

        for revision in (1, 2):
            self.db.execute("BEGIN IMMEDIATE")
            apply_in_transaction(self.db, clear_sql)
            self.db.commit()
            self.assertEqual(column("SELECT operation FROM agent_jobs ORDER BY operation"), ["active-op", *linked])
            self.assertEqual(column("SELECT operation FROM job_findings ORDER BY operation"), linked)
            self.assertEqual(column("SELECT operation FROM job_log_progress ORDER BY operation"), ["active-op", *linked])
            self.assertEqual(column("SELECT id FROM workflow_contracts"), ["linked"])
            self.assertEqual(column("SELECT batch_id FROM workflow_steps ORDER BY ordinal"), ["linked-1", "linked-2"])
            self.assertEqual(column("SELECT id FROM job_requests WHERE turn IS NULL ORDER BY id"),
                             ["expired", "linked", "running-request"])
            self.assertEqual(self.db.execute("SELECT revision,body FROM conversation").fetchone(), (revision, "{}"))
            self.assertEqual(column("SELECT value FROM project_preferences"), ["Preserve DOI"])
            self.assertEqual(self.db.execute(
                "SELECT host,workdir,name,value,version,updated_at_unix FROM agent_memories"
            ).fetchall(), [("a", "/lab", "baseline", "run-42", 1, 123)])
            self.assertEqual(column("SELECT selection FROM chat_model_preference"), ['{"provider":"local"}'])
            self.assertEqual(self.db.execute("""SELECT j.host,j.operation FROM research_artifacts f
                JOIN research_actions a ON (a.run_id,a.id)=(f.run_id,f.source_action_id)
                JOIN jobs j ON j.operation=a.job_operation WHERE f.id='file'""").fetchone(),
                             ("b", "linked-2-b"))
            self.assertEqual(self.db.execute("PRAGMA foreign_key_check").fetchall(), [])


if __name__ == "__main__":
    unittest.main()
