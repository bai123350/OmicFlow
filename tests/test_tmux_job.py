"""Run on Linux with Python 3 and tmux: python3 tests/test_tmux_job.py -v"""

import base64
import hashlib
import json
import os
from pathlib import Path
import select
import shutil
import subprocess
import sys
import tempfile
import time
import unittest
from unittest.mock import patch
import uuid


HELPER = Path(__file__).resolve().parents[1] / "remote" / "kagent_tmux.py"
TIMEOUT = 10


@unittest.skipUnless(sys.platform.startswith("linux") and shutil.which("tmux"),
                     "requires Linux and tmux")
class TmuxJobTest(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory(prefix="kagent-test-")
        self.addCleanup(temporary.cleanup)
        base = Path(temporary.name)
        self.work = base / "papers and notes"
        self.helper = HELPER
        self.work.mkdir()
        sockets = base / "sockets"
        sockets.mkdir(mode=0o700)
        state = base / "state"
        state.mkdir(mode=0o700)
        self.env = dict(os.environ, TMUX_TMPDIR=str(sockets),
                        KAGENT_STATE_DIR=str(state))
        self.env.pop("TMUX", None)
        self.op = uuid.uuid4().hex
        self.session = "kagent-" + self.op
        self.control = "other-" + self.op
        self.tmux("new-session", "-d", "-s", self.control, "sleep 120", check=True)
        self.addCleanup(self.tmux, "kill-session", "-t", "=" + self.control)
        self.addCleanup(self.tmux, "kill-session", "-t", "=" + self.session)

    def tmux(self, *args, check=False):
        return subprocess.run(["tmux", "-L", "kagent", "-f", "/dev/null", *args],
                              env=self.env, capture_output=True,
                              timeout=TIMEOUT, check=check)

    def command(self, action, *args):
        return [sys.executable, str(HELPER), action, self.op, *map(str, args)]

    def start(self, *args, check=True):
        result = subprocess.run(self.command("start", self.work, *args),
                                env=self.env, capture_output=True, timeout=TIMEOUT)
        if check:
            self.assertEqual(result.returncode, 0, result.stderr)
        return result

    def follow(self, *offsets):
        result = subprocess.run(self.command("follow", *offsets), env=self.env,
                                capture_output=True, timeout=TIMEOUT)
        self.assertTrue(result.stdout, result.stderr)
        return [json.loads(line) for line in result.stdout.splitlines()]

    def terminals(self, env):
        result = subprocess.run([sys.executable, str(HELPER), "terminals"], env=env,
                                capture_output=True, timeout=TIMEOUT, check=True)
        return json.loads(result.stdout)

    def assert_transcript(self, events, stdout, stderr, code, start=(0, 0)):
        streams = {"stdout": bytearray(), "stderr": bytearray()}
        offsets = dict(zip(streams, start))
        for event in events[:-1]:
            self.assertEqual(event["type"], "output")
            stream = event["stream"]
            chunk = base64.b64decode(event["data"], validate=True)
            self.assertEqual(event["offset"], offsets[stream])
            self.assertTrue(chunk)
            offsets[stream] += len(chunk)
            self.assertEqual(event["next_offset"], offsets[stream])
            streams[stream].extend(chunk)
        self.assertEqual(streams["stdout"], stdout)
        self.assertEqual(streams["stderr"], stderr)
        finished = events[-1]
        self.assertEqual(finished["type"], "finished")
        self.assertEqual(finished["exit_code"], code)
        self.assertEqual(finished["stdout_offset"], offsets["stdout"])
        self.assertEqual(finished["stderr_offset"], offsets["stderr"])

    def assert_job_closed(self):
        deadline = time.monotonic() + TIMEOUT
        while self.tmux("has-session", "-t", "=" + self.session).returncode == 0:
            if time.monotonic() >= deadline:
                self.fail("completed job still has a tmux session")
            time.sleep(0.05)
        self.assertEqual(self.tmux("has-session", "-t", "=" + self.control).returncode, 0)

    def catalog(self, *args, check=True):
        return subprocess.run([sys.executable, "-B", str(self.helper), *map(str, args)],
                              env=self.env, capture_output=True, text=True, timeout=TIMEOUT, check=check)

    def test_metrics_job_runs_on_experiment_data_and_closes_its_session(self):
        metrics = self.work / "metrics.csv"
        rejected = lambda: self.catalog("preflight", "metrics_summary", self.work, check=False).returncode
        self.assertNotEqual(rejected(), 0)
        outside = self.work.parent / "other.csv"
        outside.write_text("loss\n10\n", encoding="utf-8")
        metrics.symlink_to(outside)
        self.assertNotEqual(rejected(), 0)
        metrics.unlink()
        os.mkfifo(metrics)
        self.assertNotEqual(rejected(), 0)
        metrics.unlink()
        metrics.write_text('run,accuracy,loss\n"baseline, A",0.5,NA\nB,1,0.25\n',
                           encoding="utf-8-sig")
        checked = json.loads(self.catalog("preflight", "metrics_summary", self.work).stdout)
        self.catalog("dispatch", self.op, "metrics_summary", self.work, checked["binding"])
        self.follow()
        result = json.loads(self.catalog("status", self.op).stdout)
        self.assertEqual((result["phase"], result["exit_code"]), ("succeeded", 0))
        completed = json.loads(self.catalog("cancel", self.op, "metrics_summary", self.work, checked["binding"]).stdout)
        self.assertEqual((completed["phase"], completed["output"]), ("succeeded", result["output"]))
        self.assertEqual(result["experiment"]["capture"]["issue"], "manifest_missing")
        self.assertEqual(completed["experiment"], result["experiment"])
        self.assertIn("accuracy: n=2, mean=0.75, min=0.5, max=1", result["output"])
        self.assertIn("loss: n=1, mean=0.25", result["output"])
        self.assertIn("run", result["output"])
        self.assert_job_closed()

        metrics.write_text("accuracy,loss\n1,2,3\n", encoding="utf-8")
        operation = self.op + "-malformed"
        self.catalog("dispatch", operation, "metrics_summary", self.work, checked["binding"])
        self.catalog("follow", operation)
        result = json.loads(self.catalog("status", operation).stdout)
        self.assertEqual(result["phase"], "failed")
        self.assertNotIn("mean=", result["output"])
        self.assertIn("metrics.csv", result["output"])
        [terminal] = self.terminals(dict(self.env, KAGENT_RECENT_OPERATIONS=operation))
        self.assertEqual(terminal["exit_code"], result["exit_code"])
        self.assertIn("[stderr]", terminal["screen"])
        self.assertIn("kagent_metrics.py", terminal["command"])

    def test_experiment_capture_pins_manifest_and_csv_to_the_original_operation(self):
        csv = self.work / "metrics.csv"
        metadata = self.work / "experiment.json"
        csv.write_bytes(b"accuracy\n0.8\n")
        digest = hashlib.sha256(csv.read_bytes()).hexdigest()
        manifest = dict(schema_version=1, dataset="graph", dataset_version="2025", split="test", seed=42,
                        metrics_sha256=digest, metrics={"accuracy": dict(
                            definition="correct/total", unit="fraction", aggregation="micro")})
        original = json.dumps(manifest, indent=2).encode()
        metadata.write_bytes(original)
        binding = json.loads(self.catalog("preflight", "metrics_summary", self.work).stdout)["binding"]

        def measure(op):
            self.catalog("dispatch", op, "metrics_summary", self.work, binding)
            self.catalog("follow", op)
            receipt = json.loads(self.catalog("status", op).stdout)
            self.assertEqual(receipt["phase"], "succeeded")
            self.assertIn("accuracy: n=1", receipt["output"])
            return receipt["experiment"]

        first = measure(self.op)
        self.assertEqual((first["binding"], first["workdir"]), (binding, str(self.work)))
        self.assertEqual(first["capture"], dict(metrics_sha256=digest, manifest=manifest,
                         manifest_sha256=hashlib.sha256(original).hexdigest(), issue=None))
        csv.write_bytes(b"accuracy\n0.2\n")
        stale = measure(self.op + "-stale")
        self.assertEqual(stale["capture"]["issue"], "metrics_digest_mismatch")
        self.assertEqual(stale["capture"]["metrics_sha256"], hashlib.sha256(csv.read_bytes()).hexdigest())

        # Duplicate keys, symlinks, oversized files and pipes must not break or block statistics.
        metadata.write_bytes(original.replace(b'"schema_version": 1', b'"schema_version": 1, "schema_version": 1'))
        self.assertEqual(measure(self.op + "-duplicate")["capture"]["issue"], "manifest_invalid")
        metadata.write_bytes(b"x" * (16 * 1024 + 1))
        self.assertEqual(measure(self.op + "-oversize")["capture"]["issue"], "manifest_invalid")
        metadata.unlink()
        metadata.symlink_to(csv)
        self.assertEqual(measure(self.op + "-link")["capture"]["issue"], "manifest_invalid")
        metadata.unlink()
        os.mkfifo(metadata)
        self.assertEqual(measure(self.op + "-pipe")["capture"]["issue"], "manifest_invalid")
        log = Path(self.env["KAGENT_STATE_DIR"]) / self.op / "stdout.log"
        log.write_bytes(log.read_bytes().replace(b"0.8", b"0.9"))
        reread = json.loads(self.catalog("status", self.op).stdout)
        self.assertIn("mean=0.9", reread["output"])
        self.assertIn("mean=0.8", first["summary"])
        self.assertEqual(reread["experiment"], first)
        cancelled = json.loads(self.catalog("cancel", self.op, "metrics_summary", self.work, binding).stdout)
        self.assertEqual(cancelled["experiment"], first)

    def test_v2_split_capture_is_bound_to_the_run_and_keeps_ids_on_the_node(self):
        metrics = b"accuracy\n0.8\n"
        (self.work / "metrics.csv").write_bytes(metrics)
        split = self.work / "split.csv"
        manifest = dict(schema_version=2, dataset="graphs", dataset_version="2", split="test",
                        metrics_sha256=hashlib.sha256(metrics).hexdigest(),
                        metrics={"accuracy": dict(definition="correct/total", unit="fraction", aggregation="micro")})
        binding = json.loads(self.catalog("preflight", "metrics_summary", self.work).stdout)["binding"]

        def measure(label):
            op = self.op + label
            (self.work / "experiment.json").write_text(json.dumps(manifest))
            self.catalog("dispatch", op, "metrics_summary", self.work, binding)
            self.catalog("follow", op)
            receipt = json.loads(self.catalog("status", op).stdout)
            self.assertEqual((receipt["phase"], receipt["exit_code"]), ("succeeded", 0))
            self.assertIn("accuracy: n=1, mean=0.8", receipt["experiment"]["summary"])
            job = Path(self.env["KAGENT_STATE_DIR"]) / op
            logs = (job / "stdout.log").read_text() + (job / "stderr.log").read_text()
            private_ids = ("alpha", "样本,一", "private-training-row")
            for private_id in private_ids:
                self.assertNotIn(private_id, json.dumps(receipt, ensure_ascii=False))
                self.assertNotIn(private_id, logs)
            return receipt["experiment"]["capture"]

        original = 'sample_id,split\r\n"样本,一",test\r\nprivate-training-row,train\r\nalpha,test\r\n'.encode("utf-8-sig")
        split.write_bytes(original)
        manifest["split_file_sha256"] = hashlib.sha256(original).hexdigest().upper()
        first = measure("")
        member_hash = "c20175fe3416cb73e8d4b59266b4d9013eb007a42a6e908ca1497bbf35bb8895"
        self.assertEqual(first["split_evidence"], dict(file_sha256=manifest["split_file_sha256"].lower(),
                         membership_sha256=member_hash, sample_count=2, issue=None))
        reordered = 'sample_id,split\nalpha,test\n"样本,一",test\n'.encode()
        split.write_bytes(reordered)
        stale = measure("-stale")["split_evidence"]
        self.assertEqual(stale, dict(file_sha256=hashlib.sha256(reordered).hexdigest(),
                         membership_sha256=None, sample_count=None, issue="split_digest_mismatch"))
        manifest["split_file_sha256"] = stale["file_sha256"]
        same = measure("-same")["split_evidence"]
        self.assertEqual((same["membership_sha256"], same["sample_count"]), (member_hash, 2))
        self.assertNotEqual(first["split_evidence"]["file_sha256"], same["file_sha256"])

        changed = reordered.replace(b"alpha", b"ALPHA")
        split.write_bytes(changed)
        manifest["split_file_sha256"] = hashlib.sha256(changed).hexdigest()
        different = measure("-different")["split_evidence"]
        self.assertEqual((different["issue"], different["sample_count"]), (None, 2))
        self.assertNotEqual(different["membership_sha256"], member_hash)
        for action in [("status", self.op), ("cancel", self.op, "metrics_summary", self.work, binding)]:
            self.assertEqual(json.loads(self.catalog(*action).stdout)["experiment"]["capture"], first)

        duplicate = b"sample_id,split\nprivate-training-row,test\nprivate-training-row,train\n"
        split.write_bytes(duplicate)
        manifest["split_file_sha256"] = hashlib.sha256(duplicate).hexdigest()
        invalid_rows = measure("-duplicate")["split_evidence"]
        self.assertEqual(invalid_rows, dict(file_sha256=manifest["split_file_sha256"],
                         membership_sha256=None, sample_count=None, issue="split_invalid"))

        split.unlink()
        missing = dict(file_sha256=None, membership_sha256=None, sample_count=None, issue="split_missing")
        self.assertEqual(measure("-missing")["split_evidence"], missing)
        invalid = dict(missing, issue="split_invalid")
        split.symlink_to(self.work / "metrics.csv")
        self.assertEqual(measure("-link")["split_evidence"], invalid)
        split.unlink()
        os.mkfifo(split)
        self.assertEqual(measure("-fifo")["split_evidence"], invalid)
        split.unlink()
        with split.open("wb") as out:
            out.truncate(8 * 1024 * 1024 + 1)
        self.assertEqual(measure("-oversize")["split_evidence"], invalid)
        self.assert_job_closed()

    def test_v3_receipt_binds_each_metric_to_its_observed_samples(self):
        split = b"sample_id,split\n8912341,test\n8912342,test\n"
        (self.work / "split.csv").write_bytes(split)
        metric_file = self.work / "metrics.csv"
        header = b" sample_id , score ,coverage,broken,empty,inf\n"
        rows = b"8912342,0.9,NA,1,NA,1\n8912341,0.8,1,text,,inf\n"
        metric_file.write_bytes(header + rows)
        definition = dict(definition="value", unit="ratio", aggregation="mean")
        manifest = dict(schema_version=3, split_file_sha256=hashlib.sha256(split).hexdigest(),
                        dataset="graphs", dataset_version="1", split="test",
                        metrics={name: definition for name in ("score", "coverage", "broken", "empty", "inf", "absent")})
        binding = json.loads(self.catalog("preflight", "metrics_summary", self.work).stdout)["binding"]

        def measure(label, data, raw_manifest=None):
            metric_file.write_bytes(data)
            manifest["metrics_sha256"] = hashlib.sha256(data).hexdigest()
            (self.work / "experiment.json").write_text(json.dumps(manifest) if raw_manifest is None else raw_manifest)
            op = self.op + label
            self.catalog("dispatch", op, "metrics_summary", self.work, binding)
            self.catalog("follow", op)
            receipt = json.loads(self.catalog("status", op).stdout)
            self.assertEqual(receipt["exit_code"], 0)
            job = Path(self.env["KAGENT_STATE_DIR"]) / op
            logs = (job / "stdout.log").read_text() + (job / "stderr.log").read_text()
            for private_id in ("8912341", "8912342"):
                self.assertNotIn(private_id, json.dumps(receipt) + logs)
            return receipt["experiment"]["capture"]

        proof = measure("", header + rows)
        self.assertIsNone(proof["issue"])
        self.assertEqual(proof["observed_samples"], {
            "score": dict(sample_count=2, membership_sha256=proof["split_evidence"]["membership_sha256"]),
            "coverage": dict(sample_count=1, membership_sha256=hashlib.sha256(b"\0\0\0\x078912341").hexdigest()),
        })
        for label, data in (("-duplicate", header + rows.replace(b"8912342", b"8912341")),
                            ("-empty", header + rows.replace(b"8912342", b"")),
                            ("-space", header + rows.replace(b"8912342", b" 8912342")),
                            ("-missing", b"score\n0.5\n")):
            capture = measure(label, data)
            self.assertEqual(capture.get("observed_samples", {}), {})
            self.assertEqual(capture["split_evidence"], proof["split_evidence"])
        self.assertEqual(json.loads(self.catalog("status", self.op).stdout)["experiment"]["capture"], proof)
        header = b"sample_id,score\n"
        rows = b"".join(f"{i},1\n".encode() for i in range(100_000))
        maximum = measure("-max", header + rows)
        self.assertEqual(maximum["observed_samples"]["score"]["sample_count"], 100_000)
        over = measure("-over", header + rows + b"last,1\n")
        self.assertEqual(over["observed_samples"], {})

        manifest["metrics"]["sample_id"] = definition
        invalid = measure("-reserved", b"sample_id,score\n8912341,1\n")
        self.assertEqual(invalid["issue"], "manifest_invalid")
        self.assertNotIn("observed_samples", invalid)
        truncated = measure("-truncated", b"sample_id,score\n8912341,1\n", '{"schema_version":3,')
        self.assertEqual(truncated["issue"], "manifest_invalid")
        self.assertNotIn("observed_samples", truncated)

        # A legacy run that explicitly measured a numeric column named sample_id
        # still produces the original statistics.
        manifest["schema_version"] = 2
        (self.work / "experiment.json").write_text(json.dumps(manifest))
        legacy = subprocess.run([sys.executable, str(HELPER.with_name("kagent_metrics.py"))],
                                cwd=self.work, env=self.env, capture_output=True, text=True, check=True)
        self.assertIn("sample_id: n=1, mean=8912341", legacy.stdout)

    def test_v4_predictions_check_each_reported_accuracy_even_at_equal_means(self):
        ids = ("8912341", "8912342")
        split = ("sample_id,split\n" + "".join(f"{i},test\n" for i in ids)).encode()
        metrics = f" sample_id ,accuracy,score\n{ids[0]},1,3\n{ids[1]},0,4\nother,NA,5\n".encode()
        (self.work / "split.csv").write_bytes(split)
        (self.work / "metrics.csv").write_bytes(metrics)
        manifest = dict(schema_version=4, dataset="graphs", dataset_version="1", split="test",
                        metrics_sha256=hashlib.sha256(metrics).hexdigest(),
                        split_file_sha256=hashlib.sha256(split).hexdigest(),
                        metrics={"accuracy": dict(definition="correct", unit="fraction", aggregation="per sample")})
        binding = json.loads(self.catalog("preflight", "metrics_summary", self.work).stdout)["binding"]

        def measure(suffix, predictions):
            raw = predictions.encode("utf-8-sig")
            manifest["predictions_sha256"] = hashlib.sha256(raw).hexdigest().upper()
            (self.work / "predictions.csv").write_bytes(raw)
            (self.work / "experiment.json").write_text(json.dumps(manifest))
            op = self.op + suffix
            self.catalog("dispatch", op, "metrics_summary", self.work, binding)
            self.catalog("follow", op)
            receipt = json.loads(self.catalog("status", op).stdout)
            self.assertEqual(receipt["exit_code"], 0)
            self.assertIn("accuracy: n=2, mean=0.5", receipt["experiment"]["summary"])
            job = Path(self.env["KAGENT_STATE_DIR"]) / op
            for private in (*ids, "类别,猫", "private-dog"):
                self.assertNotIn(private, json.dumps(receipt, ensure_ascii=False) + (job / "stdout.log").read_text()
                                 + (job / "stderr.log").read_text())
            capture = receipt["experiment"]["capture"]
            self.assertIsNone(capture["issue"])
            self.assertEqual(capture["observed_samples"]["accuracy"]["membership_sha256"],
                             capture["split_evidence"]["membership_sha256"])
            self.assertEqual(capture["prediction_evidence"]["file_sha256"], manifest["predictions_sha256"].lower())
            return capture["prediction_evidence"]

        header = "sample_id,y_true,y_pred\r\n"
        correct = measure("", header + f'{ids[1]},private-dog,"类别,猫"\r\n{ids[0]},"类别,猫","类别,猫"\r\n')
        self.assertEqual((correct["checked_count"], correct["mismatch_count"], correct["issue"]), (2, 0, None))
        swapped = measure("-swapped", header + f'{ids[1]},private-dog,private-dog\n{ids[0]},"类别,猫",private-dog\n')
        self.assertEqual((swapped["checked_count"], swapped["mismatch_count"], swapped["issue"]), (2, 2, None))
        replay = json.loads(self.catalog("status", self.op).stdout)
        self.assertEqual(replay["experiment"]["capture"]["prediction_evidence"], correct)

    def test_v4_prediction_failures_keep_summaries_and_exclude_unverified_counts(self):
        with patch.object(sys, "path", [str(HELPER.parent), *sys.path]):
            import kagent_metrics
        header = b"sample_id,y_true,y_pred\n"
        data = b"sample_id,accuracy,score\nsample-A,1,0.3\n"
        split = b"sample_id,split\nsample-A,test\n"
        raw = header + b"sample-A,label,label\n"
        (self.work / "split.csv").write_bytes(split)
        predictions = self.work / "predictions.csv"
        predictions.write_bytes(raw)
        definition = dict(definition="correct", unit="fraction", aggregation="mean")
        manifest = dict(schema_version=4, dataset="data", dataset_version="1", split="test",
                        split_file_sha256=hashlib.sha256(split).hexdigest(),
                        predictions_sha256=hashlib.sha256(raw).hexdigest(), metrics={"accuracy": definition})

        def measure(metric_data=data, **overrides):
            (self.work / "metrics.csv").write_bytes(metric_data)
            declaration = dict(manifest, metrics_sha256=hashlib.sha256(metric_data).hexdigest())
            declaration.update(overrides)
            (self.work / "experiment.json").write_text(json.dumps(declaration))
            with tempfile.TemporaryFile() as output:
                result = subprocess.run([sys.executable, str(HELPER.with_name("kagent_metrics.py"))],
                                        env=dict(self.env, OMICFLOW_METRICS_CAPTURE_FD=str(output.fileno())),
                                        cwd=self.work, pass_fds=(output.fileno(),), capture_output=True,
                                        text=True, check=True, timeout=TIMEOUT)
                output.seek(0)
                packet = json.load(output)
            self.assertEqual(result.stdout.strip(), packet["summary"])
            self.assertIn("score: n=", packet["summary"])
            return packet["capture"]

        def check_issue(failure, actual_hash, **kwargs):
            capture = measure(**kwargs)
            self.assertIsNone(capture["issue"])
            self.assertIsNone(capture["split_evidence"]["issue"])
            self.assertEqual(capture["prediction_evidence"], dict(issue=failure, file_sha256=actual_hash,
                             checked_count=None, mismatch_count=None))

        original_hash = manifest["predictions_sha256"]
        check_issue("predictions_digest_mismatch", original_hash, predictions_sha256="0"*64)
        for bad_accuracy in (b"0.8", b"1.00000000000000001", b"1e-400", b"text", b"NA"):
            with self.subTest(accuracy=bad_accuracy):
                check_issue("accuracy_invalid", original_hash, metric_data=data.replace(b",1,", b"," + bad_accuracy + b","))
        check_issue("accuracy_invalid", original_hash, metric_data=data + b"sample-A,0,0.2\n")
        check_issue("accuracy_invalid", original_hash, metric_data=data.replace(b"accuracy", b"other"))
        check_issue("predictions_samples_mismatch", original_hash, metric_data=data.replace(b"sample-A", b"sample-B"))
        for invalid in (header, header + b"sample-A,label,\n", header + b"sample-A,x\n",
                        header + b"sample-A, x,y\n", header + b"sample-A,x,\xff\n",
                        raw + b"sample-A,x,x\n", header.replace(b"y_true", b"true") + b"sample-A,x,x\n"):
            with self.subTest(predictions=invalid):
                predictions.write_bytes(invalid)
                digest = hashlib.sha256(invalid).hexdigest()
                check_issue("predictions_invalid", digest, predictions_sha256=digest)
        predictions.unlink()
        check_issue("predictions_missing", None)
        predictions.symlink_to(self.work / "metrics.csv")
        check_issue("predictions_invalid", None)
        predictions.unlink()
        os.mkfifo(predictions)
        check_issue("predictions_invalid", None)
        predictions.unlink()
        with predictions.open("wb") as out:
            out.truncate(kagent_metrics.MAX_BYTES + 1)
        check_issue("predictions_invalid", None)

        rows = b"".join(f"{i},POS,pos\n".encode() for i in range(100_000))
        results = kagent_metrics.prediction_results(header + rows)
        self.assertEqual(len(results), 100_000)
        self.assertFalse(any(results.values()))  # labels are case sensitive
        with self.assertRaises(ValueError):
            kagent_metrics.prediction_results(header + rows + b"one-more,x,x\n")

        for overrides in (dict(metrics={"score": definition}), dict(predictions_sha256=None),
                          dict(metrics={"accuracy": dict(definition, unit="percent")}),
                          dict(schema_version=3), dict(schema_version=2), dict(schema_version=1)):
            with self.subTest(manifest=overrides):
                bad = measure(**overrides)
                self.assertEqual(bad["issue"], "manifest_invalid")
                self.assertNotIn("prediction_evidence", bad)
        manifest.pop("predictions_sha256")
        legacy = measure(schema_version=3)
        self.assertIsNone(legacy["issue"])
        self.assertNotIn("prediction_evidence", legacy)

    def test_split_validation_bounds_rows_and_requires_unique_ids_across_groups(self):
        with patch.object(sys, "path", [str(HELPER.parent), *sys.path]):
            import kagent_metrics
        header = b"sample_id,split\n"
        for body in (b"", b"a", b"a,test,xx", b",test", b"a,",
                     b"a,test\na,train", b"a,test\n\n", b"a,train", b"a,Test",
                     b"a, test", b"a\t,test", b"x"*257+b",test", b"a,\xff"):
            with self.subTest(body=body), self.assertRaises((ValueError, UnicodeError)):
                kagent_metrics.split_membership(header + body, "test")
        for malformed in (b"split,sample_id\ntest,a", b"sample_id,split,extra\na,test,1"):
            with self.assertRaises(ValueError):
                kagent_metrics.split_membership(malformed, "test")
        rows = b"".join(f"{i},test\n".encode() for i in range(100_000))
        self.assertEqual(kagent_metrics.split_membership(header + rows, "test")[1], 100_000)
        with self.assertRaises(ValueError):
            kagent_metrics.split_membership(header + rows + b"last,test\n", "test")

        # Stale metrics and older manifests must never trigger the additional source read.
        definition = dict(definition="accuracy", unit="ratio", aggregation="micro")
        manifest = dict(schema_version=1, metrics_sha256=hashlib.sha256(b"metrics").hexdigest(),
                        dataset="data", dataset_version="1", split="test", metrics={"acc": definition})
        for candidate, issue in (
            (manifest, None),
            (dict(manifest, schema_version=2), "manifest_invalid"),
            (dict(manifest, schema_version=2, split_file_sha256="x"*64), "manifest_invalid"),
            (dict(manifest, schema_version=2, split_file_sha256="a"*64, metrics_sha256="b"*64), "metrics_digest_mismatch"),
        ):
            with patch.object(kagent_metrics, "read_evidence_file", return_value=json.dumps(candidate).encode()) as read:
                result, _ = kagent_metrics.capture_experiment(b"metrics")
            read.assert_called_once_with("experiment.json", kagent_metrics.MAX_MANIFEST)
            self.assertEqual(result["issue"], issue)
            self.assertNotIn("split_evidence", result)

    def test_evidence_replacement_during_read_is_rejected(self):
        with patch.object(sys, "path", [str(HELPER.parent), *sys.path]):
            import kagent_metrics
        original = self.work / "split.csv"
        replacement = self.work / "replacement.csv"
        original.write_bytes(b"sample_id,split\na,test\n")
        replacement.write_bytes(b"sample_id,split\nb,test\n")
        stat_path = os.stat

        def replace_before_stat(path, **kwargs):
            os.replace(replacement, original)
            return stat_path(path, **kwargs)

        with patch.object(os, "stat", side_effect=replace_before_stat), self.assertRaises(ValueError):
            kagent_metrics.read_evidence_file(original, kagent_metrics.MAX_BYTES)

    def test_complete_metric_receipt_survives_a_truncated_terminal_tail(self):
        names = [f"accuracy_on_fold_{i:02d}" for i in range(64)]
        csv = self.work / "metrics.csv"
        csv.write_text(",".join(names) + "\n" + ",".join(["0.9"] * len(names)) + "\n")
        binding = json.loads(self.catalog("preflight", "metrics_summary", self.work).stdout)["binding"]
        self.catalog("dispatch", self.op, "metrics_summary", self.work, binding)
        self.follow()
        receipt = json.loads(self.catalog("status", self.op).stdout)
        self.assertIn("[stdout] …", receipt["output"])
        self.assertNotIn(names[0], receipt["output"])
        self.assertEqual(receipt["experiment"]["capture"]["issue"], "manifest_missing")
        summary = receipt["experiment"]["summary"]
        self.assertEqual(len(summary.splitlines()), 65)
        self.assertIn(names[0], summary)
        self.assertIn(names[-1], summary)
        self.assertGreater(len(summary.encode()), 2048)

    def test_optional_capture_io_failure_keeps_statistics(self):
        with patch.object(sys, "path", [str(HELPER.parent), *sys.path]):
            import kagent_tmux
        with patch.object(kagent_tmux.tempfile, "TemporaryFile", side_effect=OSError) as temporary:
            with kagent_tmux.metric_capture("directory") as capture:
                self.assertIsNone(capture)
            temporary.assert_not_called()
            with kagent_tmux.metric_capture("metrics_summary") as capture:
                self.assertIsNone(capture)
            temporary.assert_called_once()
        (self.work / "metrics.csv").write_text("score\n0.9\n")
        with open(os.devnull, "rb") as unwritable:
            result = subprocess.run([sys.executable, str(HELPER.with_name("kagent_metrics.py"))],
                                    env=dict(self.env, OMICFLOW_METRICS_CAPTURE_FD=str(unwritable.fileno())),
                                    cwd=self.work, capture_output=True, pass_fds=(unwritable.fileno(),),
                                    check=True, timeout=TIMEOUT)
        self.assertIn(b"score: n=1, mean=0.9", result.stdout)

    def test_cancel_fences_a_late_dispatch_without_creating_a_session(self):
        (self.work / "metrics.csv").write_text("accuracy\n1\n", encoding="utf-8")
        binding = json.loads(self.catalog("preflight", "metrics_summary", self.work).stdout)["binding"]
        args = [self.op, "metrics_summary", self.work, binding]
        bad = self.catalog("cancel", *args[:-1], "a"*64, check=False)
        self.assertNotEqual(bad.returncode, 0)
        first = json.loads(self.catalog("cancel", *args).stdout)
        self.assertEqual((first["phase"], first["exit_code"]), ("fenced", None))
        self.assertEqual(first, json.loads(self.catalog("cancel", *args).stdout))
        self.assertNotEqual(self.catalog("dispatch", *args, check=False).returncode, 0)
        self.assertFalse((Path(self.env["KAGENT_STATE_DIR"]) / self.op).exists())
        self.assert_job_closed()

    def test_cancel_stops_only_the_bound_foreground_job_and_retains_logs(self):
        (self.work / "metrics.csv").write_text("accuracy\n1\n", encoding="utf-8")
        binding = json.loads(self.catalog("preflight", "metrics_summary", self.work).stdout)["binding"]
        # Slow catalog fixture keeps the real tmux worker and on-disk protocol.
        helper_dir = self.work.parent / "helper"
        shutil.copytree(HELPER.parent, helper_dir)
        self.helper = helper_dir / HELPER.name
        (helper_dir / "kagent_metrics.py").write_text(
            "import signal, time\nsignal.signal(signal.SIGTERM, signal.SIG_IGN)\n"
            "print('calculating', flush=True)\ntime.sleep(120)\n", encoding="utf-8")
        args = [self.op, "metrics_summary", self.work, binding]
        self.catalog("dispatch", *args)
        job_dir = Path(self.env["KAGENT_STATE_DIR"]) / self.op
        deadline = time.monotonic() + TIMEOUT
        while b"calculating" not in (job_dir / "stdout.log").read_bytes():
            self.assertLess(time.monotonic(), deadline, "worker did not start")
            time.sleep(.05)
        self.assertNotEqual(self.catalog("cancel", *args[:-1], "0"*64, check=False).returncode, 0)
        first = json.loads(self.catalog("cancel", *args).stdout)
        self.assertEqual((first["phase"], first["exit_code"]), ("pending", None))
        deadline = time.monotonic() + TIMEOUT
        while True:
            final = json.loads(self.catalog("cancel", *args).stdout)
            if final["phase"] != "pending":
                break
            self.assertLess(time.monotonic(), deadline, "remote stop never confirmed")
        self.assertEqual((final["phase"], final["exit_code"]), ("cancelled", 137))
        self.assertIn("calculating", final["output"])
        self.assertEqual(json.loads(self.catalog("cancel", *args).stdout), final)
        self.assertEqual(json.loads(self.catalog("status", self.op).stdout)["phase"], "cancelled")
        self.assert_job_closed()
        (job_dir / "receipt.json").unlink()
        self.assertEqual(json.loads(self.catalog("cancel", *args).stdout)["phase"], "pending")
        job_dir.rename(job_dir.with_name(self.op + "-misplaced"))
        self.assertEqual(json.loads(self.catalog("cancel", *args).stdout)["phase"], "pending")

    def test_completed_terminal_uses_named_receipt_after_tmux_exit(self):
        for i in range(80):
            (self.work / f"file-{i:02}.dat").touch()
        binding = json.loads(self.catalog("preflight", "directory", self.work).stdout)["binding"]
        self.catalog("dispatch", self.op, "directory", self.work, binding)
        self.follow()
        self.assert_job_closed()
        # Legacy clients still list only live panes. New clients request specific
        # operations; there need not be a running tmux server to read a receipt.
        self.tmux("kill-session", "-t", "=" + self.control, check=True)
        self.assertEqual(self.terminals(self.env), [])
        env = dict(self.env, KAGENT_RECENT_OPERATIONS=f"absent,{self.op},{self.op}")
        [row] = self.terminals(env)
        self.assertEqual(row["exit_code"], 0)
        self.assertEqual((row["operation_id"], row["session"], row["workdir"]),
                         (self.op, self.session, str(self.work)))
        self.assertIn("ls -la -- .", row["command"])
        self.assertIn("file-79.dat", row["screen"])
        self.assertNotIn("file-00.dat", row["screen"])
        self.assertIn("[stdout] …", row["screen"])
        receipt = Path(self.env["KAGENT_STATE_DIR"]) / self.op / "receipt.json"
        data = json.loads(receipt.read_text())
        data["request_hash"] = "mismatch"
        receipt.write_text(json.dumps(data))
        self.assertEqual(self.terminals(env), [])
        for invalid in ("../outside", "op," * 8 + "op"):
            result = subprocess.run([sys.executable, str(HELPER), "terminals"],
                                    env=dict(env, KAGENT_RECENT_OPERATIONS=invalid),
                                    capture_output=True, timeout=TIMEOUT)
            self.assertNotEqual(result.returncode, 0)
            self.assertFalse(result.stdout)

    def test_preflight_and_catalog_dispatch_are_bound_to_directory_and_kind(self):
        bindings = {}
        for kind in ("directory", "disk"):
            checked = json.loads(self.catalog("preflight", kind, self.work).stdout)
            self.assertTrue(checked["ready"])
            self.assertRegex(checked["binding"], r"^[0-9a-f]{64}$")
            bindings[kind] = checked["binding"]
        for kind, path in [("unknown", self.work), ("directory", "."),
                           ("directory", self.work / "missing")]:
            self.assertNotEqual(self.catalog("preflight", kind, path, check=False).returncode, 0)
        self.assertFalse((Path(self.env["KAGENT_STATE_DIR"]) / self.op).exists())
        (self.work / "only-on-this-host").touch()
        for kind in ("directory", "disk"):
            operation = self.op + "-" + kind
            launch = json.loads(self.catalog("dispatch", operation, kind, self.work, bindings[kind]).stdout)
            self.assertEqual(launch["operation_id"], operation)
            self.catalog("follow", operation)
            finished = json.loads(self.catalog("status", operation).stdout)
            self.assertEqual((finished["operation_id"], finished["phase"], finished["exit_code"]),
                             (operation, "succeeded", 0))
            self.assertIn("only-on-this-host" if kind == "directory" else "%", finished["output"])
            self.assertTrue(json.loads(self.catalog("dispatch", operation, kind, self.work, bindings[kind]).stdout)["reused"])
            self.assertNotEqual(self.catalog("dispatch", operation, kind, self.work.parent,
                                             bindings[kind], check=False).returncode, 0)

    def test_changed_binding_rejects_unclaimed_operation_and_worker_pins_directory(self):
        link = self.work.parent / "project"
        link.symlink_to(self.work)
        bound = json.loads(self.catalog("preflight", "directory", link).stdout)["binding"]
        target = self.work.parent / "different"
        target.mkdir()
        (target / "must-not-be-listed").touch()
        link.unlink()
        link.symlink_to(target)
        reply = json.loads(self.catalog("dispatch", self.op, "directory", link, bound).stdout)
        self.assertEqual((reply["result"], reply["operation_id"]), ("rejected", self.op))
        job = Path(self.env["KAGENT_STATE_DIR"]) / self.op
        self.assertFalse(job.exists())
        # Model an accepted task whose directory changes just before its worker runs.
        job.mkdir()
        request = {"workdir": str(self.work), "requested_workdir": str(link), "binding": bound,
                   "operation_id": self.op, "request_hash": "fixture", "argv": ["ls", "-la", "."]}
        (job / "request.json").write_text(json.dumps(request))
        self.catalog("_worker", job)
        observed = json.loads(self.catalog("status", self.op).stdout)
        self.assertEqual(observed["phase"], "failed")
        self.assertNotIn("must-not-be-listed", observed["output"])

    def test_status_observes_live_errors_bounded_tails_and_requires_a_receipt(self):
        code = """
from pathlib import Path
import os, time
os.write(1, b'old-prefix' + b'x' * 64000 + b'new-suffix')
os.write(2, b'live-error' + bytes([27]) + b'[31m')
limit = time.monotonic() + 10
while not Path('continue').exists() and time.monotonic() < limit: time.sleep(0.02)
raise SystemExit(7)
"""
        def status():
            return json.loads(self.catalog("status", self.op).stdout)
        self.assertEqual(status()["phase"], "unknown")
        self.start(sys.executable, "-c", code)
        deadline = time.monotonic() + TIMEOUT
        while True:
            current = status()
            if current["phase"] == "running" and "live-error" in current["output"]:
                break
            self.assertLess(time.monotonic(), deadline)
            time.sleep(0.02)
        self.assertIsNone(current["exit_code"])
        self.assertNotIn(chr(27), current["output"])
        self.assertNotIn("old-prefix", current["output"])
        self.assertIn("new-suffix", current["output"])
        self.assertLess(len(current["output"]), 10000)
        (self.work / "continue").touch()
        self.follow()
        self.assert_job_closed()
        self.assertEqual((status()["phase"], status()["exit_code"]), ("failed", 7))
        receipt = Path(self.env["KAGENT_STATE_DIR"]) / self.op / "receipt.json"
        receipt.rename(receipt.with_suffix(".unavailable"))
        self.assertEqual((status()["phase"], status()["exit_code"]), ("unknown", None))

    def test_live_errors_disconnect_resume_and_nonzero_exit(self):
        program = """
import os, time
from pathlib import Path
os.write(2, b'ERROR: incomplete')
os.write(1, b'phase 1')
limit = time.monotonic() + 30
while not Path('continue').exists() and time.monotonic() < limit:
    time.sleep(0.05)
os.write(1, b' done\\n')
os.write(2, b' input\\n')
raise SystemExit(7)
"""
        self.start(sys.executable, "-c", program)
        offsets = {"stdout": 0, "stderr": 0}
        received = {"stdout": bytearray(), "stderr": bytearray()}
        expected = {"stdout": b"phase 1", "stderr": b"ERROR: incomplete"}
        with subprocess.Popen(self.command("follow"), env=self.env, bufsize=0,
                              stdout=subprocess.PIPE) as follower:
            try:
                deadline = time.monotonic() + TIMEOUT
                while received != expected:
                    remaining = max(0, deadline - time.monotonic())
                    ready, _, _ = select.select([follower.stdout], [], [], remaining)
                    self.assertTrue(ready, "expected live output before job may exit")
                    raw = follower.stdout.readline()
                    self.assertTrue(raw, "follow exited while the job was still gated")
                    event = json.loads(raw)
                    self.assertEqual(event["type"], "output")
                    stream = event["stream"]
                    self.assertEqual(event["offset"], offsets[stream])
                    received[stream].extend(base64.b64decode(event["data"], validate=True))
                    offsets[stream] = len(received[stream])
                    self.assertEqual(offsets[stream], event["next_offset"])
                self.assertEqual(self.tmux("has-session", "-t", "=" + self.session).returncode, 0)
            finally:
                follower.terminate()
                follower.wait(timeout=TIMEOUT)
        (self.work / "continue").touch()
        resume = offsets["stdout"], offsets["stderr"]
        self.assert_transcript(self.follow(*resume), b" done\n", b" input\n", 7, resume)
        self.assert_job_closed()

    def test_retries_preserve_single_run_and_reject_changed_argv(self):
        program = """
import time
from pathlib import Path
with open('count', 'ab') as file:
    file.write(b'1')
limit = time.monotonic() + 30
while not Path('continue').exists() and time.monotonic() < limit:
    time.sleep(0.05)
"""
        args = (sys.executable, "-c", program)
        self.start(*args)
        self.start(*args)
        self.assertNotEqual(self.start(sys.executable, "-V", check=False).returncode, 0)
        (self.work / "continue").touch()
        self.assert_transcript(self.follow(), b"", b"", 0)
        self.assert_job_closed()
        self.start(*args)
        self.assert_transcript(self.follow(), b"", b"", 0)
        self.assertEqual((self.work / "count").read_bytes(), b"1")
        self.assert_job_closed()

    def test_literal_arguments_working_directory_and_binary_bytes(self):
        text = "space 'double\"; $(touch unexpected)\nline"
        program = """
import os, sys
from pathlib import Path
Path("written here").write_bytes(sys.argv[1].encode())
os.write(1, b'\\x00\\xff' + sys.argv[1].encode())
"""
        self.start(sys.executable, "-c", program, text)
        self.assert_transcript(self.follow(), b"\x00\xff" + text.encode(), b"", 0)
        self.assertEqual((self.work / "written here").read_bytes(), text.encode())
        self.assertFalse((self.work / "unexpected").exists())
        self.assert_job_closed()

    def test_terminals_show_each_hosts_own_live_command_and_streams(self):
        # Reuse the operation ID across two isolated host state/socket directories.
        # Output comes from a file, so printing the command alone cannot pass.
        host_b = self.work.parent / "host-b"
        host_b.mkdir()
        sockets_b = host_b / "sockets"
        sockets_b.mkdir(mode=0o700)
        env_b = dict(self.env, TMUX_TMPDIR=str(sockets_b), KAGENT_STATE_DIR=str(host_b / "state"))
        self.addCleanup(subprocess.run, ["tmux", "-L", "kagent", "kill-session",
                                        "-t", "=" + self.session], env=env_b, capture_output=True)
        hosts = [(self.env, self.work, "cobalt-sample"), (env_b, host_b, "amber-sample")]
        script = """
from pathlib import Path
import os, time
value = Path('sample.txt').read_bytes()
os.write(1, b'out-' + value + b'\\n')
os.write(2, b'err-' + value + b'\\n')
limit = time.monotonic() + 30
while not Path('finish').exists() and time.monotonic() < limit:
    time.sleep(0.05)
"""
        for env, work, value in hosts:
            # Host A also has a live unrelated tmux session.
            self.assertEqual(self.terminals(env), [])
            (work / "visible_job.py").write_text(script, encoding="utf-8")
            (work / "sample.txt").write_text(value, encoding="ascii")
            subprocess.run(self.command("start", work, sys.executable, "visible_job.py"),
                           env=env, capture_output=True, timeout=TIMEOUT, check=True)

        for env, work, value in hosts:
            with self.subTest(host=value):
                output, diagnostic = "out-" + value, "err-" + value
                deadline = time.monotonic() + TIMEOUT
                while True:
                    rows = self.terminals(env)
                    if (len(rows) == 1 and output in rows[0]["screen"]
                            and diagnostic in rows[0]["screen"]):
                        break
                    if time.monotonic() >= deadline:
                        self.fail(f"missing live terminal output for {value}: {rows}")
                    time.sleep(0.05)
                row = rows[0]
                self.assertEqual((row["operation_id"], row["session"]), (self.op, self.session))
                self.assertEqual(row["workdir"], str(work))
                self.assertIn("visible_job.py", row["command"])
                # Also inspect tmux itself while the job is blocked, so a
                # synthesized dashboard screen cannot hide an empty pane.
                pane = subprocess.run(["tmux", "-L", "kagent", "capture-pane", "-p", "-J",
                                       "-S", "-", "-t", "=" + self.session + ":"],
                                      env=env, capture_output=True, text=True,
                                      timeout=TIMEOUT, check=True).stdout
                for screen in (pane, row["screen"]):
                    self.assertIn("visible_job.py", screen)
                    self.assertIn(output, screen)
                    self.assertIn(diagnostic, screen)
                    for _, _, other in hosts:
                        if other != value:
                            self.assertNotIn(other, screen)
                (work / "finish").touch()
                result = subprocess.run(self.command("follow"), env=env,
                                        capture_output=True, timeout=TIMEOUT, check=True)
                self.assert_transcript([json.loads(line) for line in result.stdout.splitlines()],
                                       (output + "\n").encode(), (diagnostic + "\n").encode(), 0)
                deadline = time.monotonic() + TIMEOUT
                while self.terminals(env):
                    if time.monotonic() >= deadline:
                        self.fail(f"finished job still visible on {value}")
                    time.sleep(0.05)
        self.assert_job_closed()

    def test_missing_terminal_receipt_stays_unknown(self):
        program = "from pathlib import Path; Path('only-once').touch(exist_ok=False)"
        self.start(sys.executable, "-c", program)
        self.assert_transcript(self.follow(), b"", b"", 0)
        self.assert_job_closed()
        receipt = Path(self.env["KAGENT_STATE_DIR"]) / self.op / "receipt.json"
        receipt.rename(receipt.with_suffix(".unavailable"))
        self.assertEqual(self.follow()[-1]["type"], "unknown")
        self.start(sys.executable, "-c", program)
        self.assertEqual(self.follow()[-1]["type"], "unknown")
        self.assertFalse(receipt.exists())
        self.assert_job_closed()

    def test_event_pages_resume_independent_byte_offsets_before_and_after_exit(self):
        out = b"\xff" * 8200
        err = b"warning\x00" * 1300
        (self.work / "out").write_bytes(out)
        (self.work / "err").write_bytes(err)
        self.start(sys.executable, "-c", """
import os, time
from pathlib import Path
os.write(1, Path('out').read_bytes())
os.write(2, Path('err').read_bytes())
Path('ready').touch()
deadline = time.monotonic() + 10
while not Path('finish').exists() and time.monotonic() < deadline: time.sleep(.02)
raise SystemExit(7)
""")
        deadline = time.monotonic() + TIMEOUT
        while not (self.work / "ready").exists():
            self.assertLess(time.monotonic(), deadline, "worker did not produce test output")
            time.sleep(.02)

        def page(stdout, stderr):
            return json.loads(self.catalog("events", self.op, stdout, stderr).stdout)

        live = page(0, 5)
        self.assertEqual(live["operation_id"], self.op)
        self.assertFalse(live["complete"])
        for name, raw, offset in [("stdout", out, 0), ("stderr", err, 5)]:
            item = live[name]
            self.assertEqual((item["offset"], item["end"]), (offset, len(raw)))
            self.assertEqual(base64.b64decode(item["data"], validate=True), raw[offset:offset + 8192])
        self.assertFalse(page(len(out), len(err))["complete"])
        (self.work / "finish").touch()
        self.follow()
        self.assertEqual(live, page(0, 5))  # Retry the first page after exit.
        tail = page(8192, 8197)
        self.assertTrue(tail["complete"])
        self.assertEqual(base64.b64decode(tail["stdout"]["data"]), out[8192:])
        self.assertEqual(base64.b64decode(tail["stderr"]["data"]), err[8197:])
        drained = page(len(out), len(err))
        self.assertTrue(drained["complete"])
        self.assertEqual((drained["stdout"]["data"], drained["stderr"]["data"]), ("", ""))
        for out_offset, err_offset in [(len(out) + 1, 0), (0, -1)]:
            self.assertNotEqual(self.catalog("events", self.op, out_offset, err_offset,
                                             check=False).returncode, 0)

    def test_conflicting_receipt_or_truncated_log_cannot_finish(self):
        self.start(sys.executable, "-c", "print('evidence')")
        self.assert_transcript(self.follow(), b"evidence\n", b"", 0)
        self.assert_job_closed()
        job = Path(self.env["KAGENT_STATE_DIR"]) / self.op
        receipt = job / "receipt.json"
        original = receipt.read_text(encoding="utf-8")
        for fault in ("request_hash", "truncated_log"):
            with self.subTest(fault=fault):
                if fault == "request_hash":
                    record = json.loads(original)
                    record["request_hash"] = "0" * 64
                    receipt.write_text(json.dumps(record), encoding="utf-8")
                else:
                    receipt.write_text(original, encoding="utf-8")
                    (job / "stdout.log").write_bytes(b"evi")
                result = subprocess.run(self.command("follow"), env=self.env,
                                        capture_output=True, timeout=TIMEOUT)
                self.assertNotEqual(result.returncode, 0)
                self.assertTrue(result.stderr)
                events = [json.loads(line)["type"] for line in result.stdout.splitlines()]
                self.assertNotIn("finished", events)
                snapshot = self.catalog("status", self.op, check=False)
                self.assertNotEqual(snapshot.returncode, 0)
                self.assertFalse(snapshot.stdout)
                page = self.catalog("events", self.op, 0, 0, check=False)
                self.assertNotEqual(page.returncode, 0)
                self.assertFalse(page.stdout)


if __name__ == "__main__":
    unittest.main()
