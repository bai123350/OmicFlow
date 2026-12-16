"""Run the real registered pipeline on synthetic station data under Linux."""
import base64
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time
import unittest
import uuid

ROOT = Path(__file__).resolve().parents[1]


@unittest.skipUnless(sys.platform == "linux", "needs the Linux execution helper")
class GroupComparison(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name) / "study"
        shutil.copytree(ROOT / "examples/group-comparison", self.root)

    def invoke(self, action, data):
        token = base64.urlsafe_b64encode(json.dumps(data).encode()).rstrip(b"=")
        cmd = [sys.executable, "-B", str(ROOT / "remote/kagent_experiment.py"), action, token]
        result = subprocess.run(cmd, capture_output=True, text=True, timeout=25)
        self.assertEqual(result.returncode, 0, result.stderr)
        return json.loads(result.stdout)

    def execute(self):
        path = str(self.root)
        lock = self.invoke("lock",dict(root=path,script="compare.py",
                           inputs={"matrix":"matrix.csv"},companions={"samples":"samples.csv"}))
        request = dict(root=path,run_id=str(uuid.uuid4()),spec=dict(
            script="compare.py",script_sha256=lock["script_sha256"],input="matrix.csv",
            expected_input_sha256=lock["inputs"]["matrix"],params={},timeout_seconds=20,
            environment_sha256=lock["environment"]["sha256"],
            companions={"samples":{"path":"samples.csv","sha256":lock["companions"]["samples"]}}))
        self.invoke("start",request)
        for _ in range(140):
            time.sleep(0.1)
            receipt = self.invoke("status",request)
            if receipt["status"]!="running":
                return receipt
        self.fail("worker timeout")

    def test_all_rows_have_verified_effects_and_replay(self):
        first,second = self.execute(),self.execute()
        self.assertEqual(first["status"],"succeeded",first)
        self.assertEqual(first["comparison"],second["comparison"])
        c = first["comparison"]
        self.assertEqual(c["groups"],["A","B"])
        self.assertEqual(c["unit"],"Celsius")
        self.assertEqual([p["effect"] for p in c["points"]],[3,-1,0])
        self.assertAlmostEqual(c["points"][0]["se"],(10/3)**0.5)
        self.assertEqual(c["table_sha256"],next(a["sha256"] for a in first["artifacts"] if a["name"]=="effects.csv"))

    def test_false_numeric_result_rejected_after_normal_exit(self):
        program = self.root / "compare.py"
        program.write_text(program.read_text().replace("means[1]-means[0]","means[0]-means[1]"))
        receipt = self.execute()
        self.assertEqual(receipt["exit_code"],0)
        self.assertEqual(receipt["status"],"failed")
        self.assertFalse(receipt["metrics"])

    def test_non_independent_or_confounded_samples_cannot_enter_comparison(self):
        path = self.root / "samples.csv"
        original = path.read_text()
        for data in (original.replace("site05","site01"),original.replace("A,west","A,east").replace("B,east","B,west")):
            path.write_text(data)
            receipt=self.execute()
            self.assertEqual(receipt["status"],"failed")
            self.assertFalse(receipt["metrics"])
