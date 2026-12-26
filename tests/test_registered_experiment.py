"""Linux integration tests for the registered-script worker and its persistent receipts."""
import base64
import concurrent.futures
import hashlib
import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import unittest
import uuid


HELPER = Path(__file__).resolve().parents[1] / "remote" / "kagent_experiment.py"
PROGRAM = """
import csv, json, sys
from pathlib import Path
value = float(Path(sys.argv[1]).read_text()) * float(json.loads(Path(sys.argv[2]).read_text())["scale"])
with open("metrics.csv", "w") as out:
    out.write(f"score,count\\n{value},1\\n")
Path("plots").mkdir()
Path("plots/chart.svg").write_text("<svg/>")
print("computed score", value)
"""


@unittest.skipUnless(sys.platform == "linux", "the remote worker runs on Linux")
class RegisteredExperiment(unittest.TestCase):
    def assert_stages(self, receipt, expected):
        self.assertIn("timeline", receipt)
        self.assertEqual([event["stage"] for event in receipt["timeline"]], expected)
        times = [event["at_ms"] for event in receipt["timeline"]]
        self.assertTrue(all(type(t) is int and 10**12 < t <= time.time_ns() // 1_000_000 for t in times))
        self.assertEqual(times, sorted(times))

    def setUp(self):
        self.directory = tempfile.TemporaryDirectory()
        self.addCleanup(self.directory.cleanup)
        self.root = Path(self.directory.name)
        self.script = self.root / "script.py"
        self.input = self.root / "measurements.csv"
        self.input.write_text("3")

    def invoke(self, command, payload, check=True):
        token = base64.urlsafe_b64encode(json.dumps(payload).encode()).decode().rstrip("=")
        result = subprocess.run([sys.executable, "-B", str(HELPER), command, token],
                                capture_output=True, text=True, timeout=10)
        if check:
            self.assertEqual(result.returncode, 0, result.stderr)
            return json.loads(result.stdout)
        return result

    def request(self, script=PROGRAM, scale="2", timeout=8):
        self.script.write_text(script)
        inspected = self.invoke("inspect", {"root": str(self.root), "script": self.script.name})
        self.assertEqual(inspected["script_sha256"], hashlib.sha256(script.encode()).hexdigest())
        return {"root": str(self.root), "run_id": str(uuid.uuid4()), "spec": {
            "script":self.script.name, "script_sha256":inspected["script_sha256"],
            "input":self.input.name, "params":{"scale":scale}, "timeout_seconds":timeout}}

    def finish(self, req):
        deadline = time.monotonic() + 15
        while time.monotonic() < deadline:
            result = self.invoke("status", req)
            if result["status"] != "running":
                return result
            time.sleep(0.05)
        self.fail("worker never finished")

    def locked_request(self, code=PROGRAM):
        req = self.request(code)
        self.second = self.root / "samples.csv"
        self.second.write_text("additional input")
        inspection = {"root": str(self.root), "script": self.script.name,
                      "inputs": {"main": self.input.name}, "companions": {"samples": self.second.name}}
        locked = self.invoke("lock", inspection)
        manifest = locked["environment"]["manifest"]
        self.assertEqual(manifest["profile"], "python-stdlib-v1")
        fingerprint = hashlib.sha256(json.dumps(manifest, sort_keys=True, ensure_ascii=False,
                                                 separators=(",", ":")).encode()).hexdigest()
        self.assertEqual(fingerprint, locked["environment"]["sha256"])
        req["spec"].update(environment_sha256=fingerprint, expected_input_sha256=locked["inputs"]["main"],
                           companions={"samples": {"path": self.second.name,
                                                   "sha256": locked["companions"]["samples"]}})
        self.assertFalse((self.root / ".omicflow-runs").exists())
        return req

    def test_preflight_binds_rules_and_counts_all_offenders_before_execution(self):
        req = self.request("from pathlib import Path\nPath('metrics.csv').write_text('score\\n1\\n')\n")
        self.input.write_text("subject,temp [C]\nprivate-a,120\nprivate-a,120\nprivate-b,\nprivate-c,err\n")
        key = {"name":"subject", "kind":"text", "unit":"", "min":"", "max":"",
               "missing_pct":0, "unique":True, "severity":"block", "outliers":False}
        rules = [key, dict(key, name="temp", kind="number", unit="C", unique=False, min="-5", max="60")]
        raw = json.dumps({"version":1, "rules":rules})
        req["spec"]["input_check"] = raw
        self.invoke("start", req)
        failed = self.finish(req)
        self.assertEqual(failed["status"], "failed", failed)
        self.assert_stages(failed, ["claimed", "script_verified", "failed"])
        report = failed["input_check"]
        self.assertEqual(report["rules_sha256"], hashlib.sha256(raw.encode()).hexdigest())
        self.assertEqual(report["input_sha256"], hashlib.sha256(self.input.read_bytes()).hexdigest())
        self.assertEqual({i["code"]:i["count"] for i in report["issues"]},
                         {"range":2, "missing":1, "duplicate":1, "type":1})
        self.assertNotIn("private-a", json.dumps(failed))
        self.assertFalse((Path(failed["run_dir"]) / "metrics.csv").exists())
        req["spec"]["input_check"] = json.dumps({"version":2, "rules":[dict(r, severity="warn") for r in rules]})
        self.assertNotEqual(self.invoke("start", req, False).returncode, 0)
        req["run_id"] = str(uuid.uuid4())
        self.input.write_text(self.input.read_text().replace("120", "110"))
        self.invoke("start", req)
        ok = self.finish(req)
        self.assertEqual(ok["status"], "succeeded", ok)
        self.assertFalse(ok["input_check"]["blocked"])
        for field in ["input_sha256","rules_sha256"]:
            self.assertNotEqual(ok["input_check"][field], report[field])

    def test_tabular_check_detects_unit_missing_columns_and_outliers(self):
        self.input = self.root / "samples.tsv"
        self.input.write_text("mass [mg]\n1\n2\n2\n3\n999\n")
        req = self.request()
        rule = {"name":"mass", "kind":"number", "unit":"mg", "min":"", "max":"",
                "missing_pct":0, "unique":False, "severity":"block", "outliers":True}
        for unit, name, error in [("mg", "mass", "outlier"), ("kg","mass","unit"), ("", "height", "column")]:
            req["run_id"] = str(uuid.uuid4())
            req["spec"]["input_check"] = json.dumps({"version":1, "rules":[dict(rule, unit=unit, name=name)]})
            self.invoke("start", req)
            receipt = self.finish(req)
            self.assertEqual(receipt["input_check"]["issues"][0]["code"], error)
            self.assertNotIn("process_started", [event["stage"] for event in receipt["timeline"]])

    def test_stable_environment_and_second_snapshot_across_fresh_runs(self):
        req = self.locked_request(PROGRAM + """
assert sys.flags.isolated and sys.flags.no_site
samples = json.loads(Path(".inputs/files.json").read_text())["samples"]
assert Path(samples["path"]).read_text() == "additional input"
""")
        for _ in range(2):
            req["run_id"] = str(uuid.uuid4())
            self.invoke("start", req)
            r = self.finish(req)
            self.assertEqual(r["status"], "succeeded", r)
            self.assertEqual(r["metrics"]["score"], 6)
            self.assertEqual(r["environment"]["sha256"], req["spec"]["environment_sha256"])
            self.assertEqual(r["companions"]["samples"]["sha256"], req["spec"]["companions"]["samples"]["sha256"])
            self.assertEqual(r["companions"]["samples"]["path"], ".inputs/files/samples/samples.csv")
        self.second.write_text("replacement")
        self.assertEqual(self.invoke("lookup", req), r)

    def test_companion_change_is_terminal_without_launching_the_script(self):
        req = self.locked_request()
        self.second.write_text("different")
        self.invoke("start", req)
        r = self.finish(req)
        self.assertEqual(r["status"], "failed", r)
        self.assertIn("companion SHA-256 mismatch", r["error"])
        self.assertFalse((Path(r["run_dir"]) / "stdout.log").exists())

    def test_different_environment_stops_before_launch(self):
        req = self.locked_request()
        # Use a distinct installed worker, not a simulated hash supplied by a mock.
        helper = self.root / HELPER.name
        shutil.copyfile(HELPER, helper)
        probe = HELPER.with_name("kagent_environment.py")
        shutil.copyfile(probe, self.root / probe.name)
        with helper.open("a") as out:
            out.write("\n# A different installed worker\n")
        token = base64.urlsafe_b64encode(json.dumps(req).encode()).decode().rstrip("=")
        subprocess.run([sys.executable, "-B", str(helper), "start", token], check=True, capture_output=True)
        r = self.finish(req)
        self.assertEqual(r["status"], "failed", r)
        self.assertIn("environment SHA-256 mismatch", r["error"])
        self.assertNotEqual(r["environment"]["sha256"], req["spec"]["environment_sha256"])
        self.assertFalse((Path(r["run_dir"]) / "stdout.log").exists())

    def test_locked_run_rejects_mutation_of_snapshot_even_if_the_script_succeeds(self):
        req = self.locked_request(PROGRAM + """
p = Path(sys.argv[1])
p.chmod(0o600)
p.write_text("replaced")
""")
        self.invoke("start", req)
        r = self.finish(req)
        self.assertEqual(r["status"], "failed", r)
        self.assertEqual(r["exit_code"], 0)
        self.assertEqual(r["metrics"], {})
        self.assertIn("changed during", r["error"])

    def test_locked_contract_is_all_or_nothing(self):
        req = self.locked_request()
        for key in ["environment_sha256", "companions", "expected_input_sha256"]:
            spec = req["spec"].copy()
            del spec[key]
            self.assertNotEqual(self.invoke("start", dict(req, spec=spec), False).returncode, 0)
        self.assertFalse((self.root / ".omicflow-runs").exists())

    def test_fresh_runs_execute_parameters_and_freeze_actual_inputs_and_artifacts(self):
        for scale, score in [("2", 6), ("4", 12)]:
            req = self.request(scale=scale)
            self.invoke("start", req)
            receipt = self.finish(req)
            self.assertEqual(receipt["status"], "succeeded", receipt)
            self.assert_stages(receipt, ["claimed", "script_verified", "input_verified", "process_started",
                                         "process_exited", "collecting_outputs", "succeeded"])
            self.assertEqual(receipt["exit_code"], 0)
            self.assertEqual(receipt["stdout_bytes"], len(receipt["stdout_tail"].encode()))
            self.assertEqual(receipt["stderr_bytes"], 0)
            self.assertEqual(receipt["metrics"], {"score":score, "count":1})
            self.assertEqual(receipt["input_sha256"], hashlib.sha256(b"3").hexdigest())
            self.assertEqual(receipt["script_sha256"], req["spec"]["script_sha256"])
            run = Path(receipt["run_dir"])
            indexed = {a["name"]:a["sha256"] for a in receipt["artifacts"]}
            for name in ["metrics.csv", "plots/chart.svg"]:
                self.assertEqual(indexed[name], hashlib.sha256((run / name).read_bytes()).hexdigest())
            self.assertIn("computed score", receipt["stdout_tail"])
            self.assertEqual(self.invoke("start", req), receipt)
        self.input.write_text("100")
        self.assertEqual(self.invoke("status", req), receipt)

    def test_backslash_artifact_is_a_terminal_failure_and_never_aliases_a_subdirectory(self):
        req = self.request("with open('starts','a') as f: f.write('x')\n" + PROGRAM + r"""
Path(r"plots\chart.svg").write_text("different data")
""")
        self.invoke("start", req)
        receipt = self.finish(req)
        self.assertEqual(receipt["status"], "failed", receipt)
        self.assertIn("backslash", receipt["error"])
        self.assertEqual((receipt["metrics"], receipt["artifacts"]), ({}, []))
        self.assertIn("computed score", receipt["stdout_tail"])
        run = Path(receipt["run_dir"])
        self.assertEqual((run / "plots/chart.svg").read_text(), "<svg/>")
        self.assertEqual((run / r"plots\chart.svg").read_text(), "different data")
        self.assertEqual(json.loads((run / ".receipt.json").read_text()), receipt)
        for command in ["status", "lookup", "start"]:
            self.assertEqual(self.invoke(command, req), receipt)
        self.assertEqual((run / "starts").read_text(), "x")

    def test_legacy_backslash_receipt_replays_as_failure_without_changing_the_original(self):
        req = self.request("with open('starts','a') as f: f.write('x')\n" + PROGRAM)
        self.invoke("start", req)
        original = self.finish(req)
        self.assertEqual(original["status"], "succeeded")
        run = Path(original["run_dir"])
        # Earlier workers persisted the literal Linux name as a successful artifact.
        original["artifacts"].append({"name": r"plots\curve.csv", "sha256": "e" * 64})
        saved = run / ".receipt.json"
        saved.write_text(json.dumps(original))
        failure = self.invoke("lookup", req)
        self.assertEqual(failure["status"], "failed", failure)
        self.assertIn("backslash", failure["error"])
        self.assertEqual((failure["metrics"], failure["artifacts"]), ({}, []))
        self.assertEqual(failure["run_id"], req["run_id"])
        self.assertEqual(failure["input_sha256"], original["input_sha256"])
        for command in ["status", "start"]:
            self.assertEqual(self.invoke(command, req), failure)
        self.assertEqual(json.loads(saved.read_text()), original)
        self.assertEqual((run / "starts").read_text(), "x")

    def test_concurrent_start_is_once_and_id_conflicts_are_rejected(self):
        req = self.request("from pathlib import Path\nwith open('starts','a') as f: f.write('x')\n" + PROGRAM)
        with concurrent.futures.ThreadPoolExecutor(max_workers=4) as pool:
            starts = list(pool.map(lambda _: self.invoke("start", req), range(4)))
        self.assertEqual({r["run_id"] for r in starts}, {req["run_id"]})
        run = Path(self.finish(req)["run_dir"])
        self.assertEqual((run / "starts").read_text(), "x")
        req["spec"]["params"]["scale"] = "different"
        for op in ["start", "status"]:
            self.assertNotEqual(self.invoke(op, req, check=False).returncode, 0)

    def interrupt_submission(self, req, phase):
        # End the real submitting client at the Popen boundary. The gated
        # child keeps exactly the descriptors and session that Popen gave it.
        wrapper = """
import os, runpy, subprocess, sys
phase, helper, token = sys.argv[1:]
popen = subprocess.Popen
def interrupted(cmd, **kwargs):
    if phase == "after_spawn":
        gate = '''import os, pathlib, sys, time
pathlib.Path("spawned").touch()
deadline = time.monotonic() + 8
while not pathlib.Path("release").exists() and time.monotonic() < deadline:
    time.sleep(0.01)
os.execv(sys.executable, [sys.executable, "-B", *sys.argv[1:]])
'''
        popen([*cmd[:2], "-c", gate, *cmd[2:]], **kwargs)
    os._exit(73)
subprocess.Popen = interrupted
sys.argv = [helper, "start", token]
runpy.run_path(helper, run_name="__main__")
"""
        token = base64.urlsafe_b64encode(json.dumps(req).encode()).decode().rstrip("=")
        proc = subprocess.run([sys.executable, "-B", "-c", wrapper, phase, str(HELPER), token],
                              capture_output=True, timeout=10)
        self.assertEqual(proc.returncode, 73, proc.stderr)

    def test_submission_interrupted_before_spawn_resumes_the_reserved_id(self):
        req = self.request("with open('starts','a') as f: f.write('x')\n" + PROGRAM)
        run = self.root / ".omicflow-runs" / req["run_id"]
        self.interrupt_submission(req, "before_spawn")
        self.assertEqual(self.invoke("lookup", req), {"run_id":req["run_id"], "missing":True})
        self.assertNotEqual(self.invoke("status", req, False).returncode, 0)
        conflict = dict(req, spec=dict(req["spec"], timeout_seconds=1))
        self.assertNotEqual(self.invoke("start", conflict, False).returncode, 0)
        self.assertFalse((run / "starts").exists())
        self.invoke("start", req)
        final = self.finish(req)
        self.assertEqual(final["status"], "succeeded", final)
        self.assertEqual(self.invoke("start", req), final)
        self.assertEqual((run / "starts").read_text(), "x")

    def test_spawned_worker_keeps_the_handoff_locked_after_client_exits(self):
        import fcntl
        req = self.request("with open('starts','a') as f: f.write('x')\n" + PROGRAM)
        run = self.root / ".omicflow-runs" / req["run_id"]
        self.interrupt_submission(req, "after_spawn")
        with concurrent.futures.ThreadPoolExecutor(max_workers=2) as pool:
            try:
                deadline = time.monotonic() + 4
                while not (run / "spawned").exists() and time.monotonic() < deadline:
                    time.sleep(0.01)
                self.assertTrue((run / "spawned").exists())
                with (run / ".start.lock").open("rb") as lock, self.assertRaises(BlockingIOError):
                    fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
                reopened = [pool.submit(self.invoke, action, req) for action in ("lookup", "start")]
            finally:
                (run / "release").touch()
            for reply in reopened:
                self.assertIn(reply.result()["status"], ["running", "succeeded"])
        self.assertEqual(self.finish(req)["status"], "succeeded")
        self.assertEqual((run / "starts").read_text(), "x")

    def legacy_running_receipt(self, req):
        run = self.root / ".omicflow-runs" / req["run_id"]
        run.parent.mkdir(mode=0o700)
        run.mkdir(mode=0o700)
        (run / ".request.json").write_text(json.dumps(req))
        (run / ".receipt.json").write_text(json.dumps({
            "run_id":req["run_id"], "status":"running", "run_dir":str(run), "metrics":{},
            "artifacts":[], "stdout_tail":"", "stderr_tail":""}))
        return run

    def test_existing_running_receipt_without_a_worker_is_never_relaunched(self):
        req = self.request("open('started','w').close()\n" + PROGRAM)
        run = self.legacy_running_receipt(req)
        stopped = self.invoke("lookup", req)
        self.assertEqual(stopped["status"], "failed")
        self.assertNotIn("timeline", stopped)  # No invented history for an older worker.
        self.assertEqual(stopped, self.invoke("start", req))
        self.assertFalse((run / "started").exists())

    def test_legacy_launch_without_a_claim_timestamp_remains_a_legacy_receipt(self):
        req = self.request()
        run = self.legacy_running_receipt(req)
        root = os.open(self.root, os.O_RDONLY | os.O_DIRECTORY)
        self.addCleanup(os.close, root)
        with (run / ".worker.lock").open("wb") as lease:
            subprocess.run([sys.executable, "-B", str(HELPER), "_worker", str(root), str(lease.fileno())],
                           cwd=run, pass_fds=(root, lease.fileno()), check=True, timeout=10)
        receipt = self.invoke("status", req)
        self.assertEqual(receipt["status"], "succeeded", receipt)
        self.assertNotIn("timeline", receipt)
        self.assertNotIn("exit_code", receipt)

    def test_registered_dataset_freezes_its_digest_and_optional_metrics(self):
        # A primary CSV is tabular data; it may have more rows than a metrics file.
        for produce_metrics in (False, True):
            output = "tables/measurements.csv"
            script = """from pathlib import Path
Path("tables").mkdir()
Path("tables/measurements.csv").write_bytes(b"id,value\\n" + b"x,3\\n" * 300000)
"""
            if produce_metrics:
                script += "open('metrics.csv','w').write('count\\n300000\\n')"
            req = self.request(script)
            req["spec"]["dataset_output"] = output
            self.invoke("start", req)
            result = self.finish(req)
            self.assertEqual(result["status"], "succeeded", result)
            self.assertEqual(result["metrics"], {"count": 300000} if produce_metrics else {})
            artifacts = [a for a in result["artifacts"] if a["name"] == output]
            expected = hashlib.sha256(b"id,value\n" + b"x,3\n" * 300000).hexdigest()
            self.assertEqual(artifacts, [{"name": output, "sha256": expected}])
            self.assertEqual(len(result["artifacts"]), 2 if produce_metrics else 1)
            self.assertEqual(self.invoke("start", req), result)
            req["spec"]["dataset_output"] = "tables/other.tsv"
            self.assertNotEqual(self.invoke("start", req, check=False).returncode, 0)

    def test_dataset_registration_checks_portable_relative_names(self):
        req = self.request()
        for ext in ("csv", "TSV", "parquet", "arrow", "feather", "rds"):
            req["spec"]["dataset_output"] = f"表/表.{ext}"
            self.assertTrue(self.invoke("lookup", req)["missing"])
        req["spec"]["dataset_output"] = "tables/Metrics.CSV"
        self.assertTrue(self.invoke("lookup", req)["missing"])
        for name in [None, [], "", "/x.tsv", "a//x.csv", ".x/y.rds", "a/.x.csv",
                     "metrics.csv", "Metrics.CSV", "a:b.tsv", "b\\c.tsv", "a/x.json",
                     "a/\x7fx.csv", "研" * 84 + ".rds", ("abc/" * 1024) + "x.rds"]:
            with self.subTest(name=name):
                req["spec"]["dataset_output"] = name
                self.assertNotEqual(self.invoke("lookup", req, check=False).returncode, 0)

    def test_declared_dataset_must_exist_and_optional_metrics_must_be_valid(self):
        for code in ["pass", "open('table.tsv','w').close()", "os.mkdir('table.tsv')",
                     "os.symlink('stats.tsv', 'table.tsv')",
                     "open('table.tsv','w').write('data'); open('metrics.csv','w').write('bad')"]:
            with self.subTest(code=code):
                req = self.request("import os\nopen('stats.tsv','w').write('a')\n" + code)
                req["spec"]["dataset_output"] = "table.tsv"
                self.invoke("start", req)
                result = self.finish(req)
                self.assertEqual(result["status"], "failed", result)
                self.assertEqual(result["artifacts"], [])

    @unittest.skipUnless(shutil.which("Rscript"), "Rscript is not installed on this node")
    def test_r_dataset_without_metrics_is_registered_by_digest(self):
        self.script = self.root / "dataset.R"
        req = self.request("saveRDS(readLines(commandArgs(TRUE)[1], warn=FALSE), 'data.rds')")
        req["spec"]["dataset_output"] = "data.rds"
        self.invoke("start", req)
        result = self.finish(req)
        self.assertEqual(result["status"], "succeeded", result)
        data = (Path(result["run_dir"]) / "data.rds").read_bytes()
        self.assertTrue(data)
        self.assertEqual(result["artifacts"], [{"name": "data.rds", "sha256": hashlib.sha256(data).hexdigest()}])
        self.assertEqual(result["metrics"], {})

    def test_seed_replicates_pin_input_and_reopen_individual_receipts(self):
        script = """import json, pathlib, sys
seed = int(json.loads(pathlib.Path(sys.argv[2]).read_text())['seed'])
with open('starts', 'a') as mark: mark.write('x')
if seed == 2: raise ValueError('seed 2 failed')
pathlib.Path('metrics.csv').write_text(f'score\\n{seed * 2}\\n')
"""
        self.script.write_text(script)
        pins = self.invoke('inspect', {'root': str(self.root), 'script': self.script.name,
                                      'input': self.input.name})
        base = {'script': self.script.name, 'script_sha256': pins['script_sha256'],
                'input': self.input.name, 'expected_input_sha256': pins['input_sha256'], 'timeout_seconds': 8}
        runs = [{'root': str(self.root), 'run_id': str(uuid.uuid4()),
                 'spec': dict(base, params={'seed': str(seed)})} for seed in (1, 2, 3)]
        self.invoke('start', runs[0])
        self.invoke('start', runs[1])
        self.finish(runs[0])
        # Look up a lost start acknowledgement before deciding which seeds still need a start.
        self.assertNotIn('missing', self.invoke('lookup', runs[1]))
        self.assertEqual(self.invoke('lookup', runs[2]), {'run_id': runs[2]['run_id'], 'missing': True})
        self.invoke('start', runs[2])
        receipts = [self.finish(run) for run in runs]
        self.assertEqual([r['status'] for r in receipts], ['succeeded', 'failed', 'succeeded'])
        self.assertEqual([r['metrics']['score'] for r in receipts if r['status'] == 'succeeded'], [2, 6])
        for r in receipts:
            self.assertEqual(r['input_sha256'], pins['input_sha256'])
            self.assertEqual((Path(r['run_dir']) / 'starts').read_text(), 'x')

    def test_controlled_rerun_requires_baseline_bytes_before_script_start(self):
        program = "from pathlib import Path\nPath('started').touch()\n" + PROGRAM
        baseline = self.request(program)
        self.invoke("start", baseline)
        original = self.finish(baseline)
        self.assertEqual(original["status"], "succeeded")
        for contents, expected_status in [("3", "succeeded"), ("9", "failed")]:
            req = self.request(program, scale="3")
            req["spec"]["expected_input_sha256"] = original["input_sha256"]
            self.input.write_text(contents)
            self.invoke("start", req)
            receipt = self.finish(req)
            self.assertEqual(receipt["status"], expected_status, receipt)
            self.assertEqual(receipt["input_sha256"], hashlib.sha256(contents.encode()).hexdigest())
            ran = (Path(receipt["run_dir"]) / "started").exists()
            if expected_status == "failed":
                self.assertFalse(ran)
                self.assert_stages(receipt, ["claimed", "script_verified", "failed"])
                self.assertNotIn("exit_code", receipt)
                self.assertNotIn("stderr_bytes", receipt)
                self.assertIn("baseline", receipt["error"])
                self.assertEqual(self.invoke("status", req), receipt)
            else:
                self.assertTrue(ran)
                self.assertEqual(receipt["metrics"]["score"], 9)
        req = self.request(program)
        req["spec"]["expected_input_sha256"] = "invalid"
        self.assertNotEqual(self.invoke("start", req, False).returncode, 0)

    def test_failures_keep_logs_and_invalid_results_cannot_succeed(self):
        for code, fragment in [
            ("import sys\nprint('X' * 7000 + 'tail', file=sys.stderr)\nsys.exit(7)", "7"),
            ("pass", "metrics.csv"),
            ("open('metrics.csv','w').write('m\\n1\\n2\\n')", "metrics.csv"),
            ("open('metrics.csv','w').write('m\\nNaN\\n')", "metrics.csv"),
            ("open('metrics.csv','w').write('m\\n\"1\\n2\"\\n')", "metrics.csv"),
        ]:
            with self.subTest(code=code):
                req = self.request(code)
                self.invoke("start", req)
                receipt = self.finish(req)
                self.assertEqual(receipt["status"], "failed", receipt)
                self.assertIn(fragment, receipt["error"])
                self.assertEqual(receipt["metrics"], {})
                self.assertLessEqual(len(receipt["stderr_tail"].encode()), 4096)
                if "sys.exit" in code:
                    self.assert_stages(receipt, ["claimed", "script_verified", "input_verified",
                                                 "process_started", "process_exited", "failed"])
                    self.assertEqual(receipt["exit_code"], 7)
                    self.assertEqual(receipt["stderr_bytes"], 7005)
                    self.assertIn("tail", receipt["stderr_tail"])
                    self.assertGreater((Path(receipt["run_dir"]) / "stderr.log").stat().st_size, 4096)
                else:
                    self.assert_stages(receipt, ["claimed", "script_verified", "input_verified", "process_started",
                                                 "process_exited", "collecting_outputs", "failed"])
                    self.assertEqual(receipt["exit_code"], 0)

    def test_timeout_stops_descendants_and_retains_failure(self):
        code = """import subprocess, sys, time
subprocess.Popen([sys.executable, "-c", "import time;time.sleep(2);open('escaped','w').close()"], start_new_session=True)
time.sleep(10)
"""
        req = self.request(code, timeout=1)
        self.invoke("start", req)
        receipt = self.finish(req)
        self.assertEqual(receipt["status"], "timed_out", receipt)
        self.assert_stages(receipt, ["claimed", "script_verified", "input_verified", "process_started",
                                     "process_exited", "timed_out"])
        self.assertEqual(receipt["exit_code"], -signal.SIGKILL)
        time.sleep(1.5)
        self.assertFalse((Path(receipt["run_dir"]) / "escaped").exists())

    def test_reopened_status_shows_python_progress_before_completion(self):
        req = self.request("""import sys, time
from pathlib import Path
print("processing observations")
print("checking inputs", file=sys.stderr)
Path("started").touch()
while not Path("release").exists():
    time.sleep(0.02)
print("finished")
Path("metrics.csv").write_text("count\\n1\\n")
""")
        # start and status each run in a separate client process.
        run = Path(self.invoke("start", req)["run_dir"])
        try:
            deadline = time.monotonic() + 5
            while not (run / "started").exists() and time.monotonic() < deadline:
                time.sleep(0.02)
            self.assertTrue((run / "started").exists())
            running = self.invoke("status", req)
        finally:
            (run / "release").touch()
            finished = self.finish(req)
        self.assertEqual(running["status"], "running")
        self.assert_stages(running, ["claimed", "script_verified", "input_verified", "process_started"])
        self.assertEqual(finished["timeline"][:4], running["timeline"])
        self.assertNotIn("exit_code", running)
        self.assertEqual(running["stdout_bytes"], 24)
        self.assertEqual(running["stderr_bytes"], 16)
        self.assertEqual(running["stdout_tail"], "processing observations\n")
        self.assertEqual(running["stderr_tail"], "checking inputs\n")
        self.assertEqual(finished["status"], "succeeded", finished)
        self.assertEqual(finished["stdout_tail"], "processing observations\nfinished\n")
        self.assertEqual(finished["stdout_bytes"], 33)
        (run / "stdout.log").write_text("later edit")
        self.assertEqual(self.invoke("lookup", req), finished)

    def test_oversized_unicode_artifact_receipt_is_persisted_as_readable_failure(self):
        code = """from pathlib import Path
Path("metrics.csv").write_text("score\\n42\\n")
folder = Path(*(["研" * 70] * 12))
folder.mkdir(parents=True)
for i in range(56):
    (folder / f"figure-{i}.svg").write_text("<svg/>")
"""
        req = self.request(code)
        self.invoke("start", req)
        receipt = self.finish(req)
        self.assertEqual(receipt["status"], "failed")
        self.assertIn("256 KiB", receipt["error"])
        self.assert_stages(receipt, ["claimed", "script_verified", "input_verified", "process_started",
                                     "process_exited", "collecting_outputs", "failed"])
        self.assertEqual((receipt["metrics"], receipt["artifacts"]), ({}, []))
        self.assertEqual(self.invoke("start", req), receipt)
        self.assertLess(len(json.dumps(receipt, ensure_ascii=True).encode()) + 1, 256 * 1024)

    def test_script_replacement_input_and_output_symlinks_are_rejected(self):
        req = self.request()
        self.script.write_text("raise Exception('replacement executed')")
        self.invoke("start", req)
        receipt = self.finish(req)
        self.assertEqual(receipt["status"], "failed")
        self.assertNotIn("replacement executed", receipt["stderr_tail"])
        self.script.unlink()
        self.script.symlink_to(self.input)
        self.assertNotEqual(self.invoke("inspect", {"root":str(self.root),"script":"script.py"}, False).returncode,0)
        self.script.unlink()
        req = self.request()
        self.input.unlink()
        self.input.symlink_to(self.script)
        self.invoke("start", req)
        self.assertEqual(self.finish(req)["status"], "failed")
        self.input.unlink()
        self.input.write_text("3")
        req = self.request("from pathlib import Path\nPath('metrics.csv').symlink_to('../outside.csv')")
        self.invoke("start", req)
        self.assertEqual(self.finish(req)["status"], "failed")
        req["spec"]["input"] = "../outside"
        self.assertNotEqual(self.invoke("start", req, False).returncode, 0)

    def test_lost_worker_is_terminal_after_reconnect_and_does_not_relaunch(self):
        code = """import os, subprocess, sys, time
from pathlib import Path
subprocess.Popen([sys.executable, "-c", "import time;time.sleep(2);open('orphan','w').close()"],
                 start_new_session=True)
Path('worker').write_text(str(os.getppid()))
time.sleep(2)
Path('completed').touch()
"""
        req = self.request(code)
        receipt = self.invoke("start", req)
        run = Path(receipt["run_dir"])
        deadline = time.monotonic() + 5
        while not (run / "worker").is_file() and time.monotonic() < deadline:
            time.sleep(0.03)
        os.kill(int((run / "worker").read_text()), signal.SIGKILL)
        receipt = self.finish(req)
        self.assertEqual(receipt["status"], "failed", receipt)
        self.assertIn("interrupted", receipt["error"])
        self.assert_stages(receipt, ["claimed", "script_verified", "input_verified", "process_started", "interrupted"])
        self.assertNotIn("exit_code", receipt)
        self.assertEqual(self.invoke("start", req), receipt)
        time.sleep(2)
        self.assertFalse((run / "completed").exists())
        self.assertFalse((run / "orphan").exists())

    def test_symlink_in_parent_component_fences_registration_and_launch(self):
        req = self.request()
        real = self.root / "real"
        real.mkdir()
        self.script.rename(real / "script.py")
        (self.root / "alias").symlink_to(real, target_is_directory=True)
        self.assertNotEqual(self.invoke("inspect", {"root":str(self.root),"script":"alias/script.py"},
                                        False).returncode, 0)
        (self.root / ".omicflow-runs").symlink_to(real, target_is_directory=True)
        self.assertNotEqual(self.invoke("start", req, False).returncode, 0)
        self.assertFalse((real / req["run_id"]).exists())

    @unittest.skipUnless(shutil.which("Rscript"), "Rscript is not installed on this node")
    def test_registered_r_script_executes_on_input_snapshot(self):
        self.script = self.root / "experiment.R"
        code = """args <- commandArgs(trailingOnly=TRUE)
v <- as.numeric(readLines(args[1], warn=FALSE))
stopifnot(file.exists(args[2]))
write.csv(data.frame(score=v*2), 'metrics.csv', row.names=FALSE)
"""
        req = self.request(code)
        self.invoke("start", req)
        receipt = self.finish(req)
        self.assertEqual(receipt["status"], "succeeded", receipt)
        self.assertEqual(receipt["metrics"], {"score":6})


if __name__ == "__main__":
    unittest.main()
