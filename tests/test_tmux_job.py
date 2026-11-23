"""Run on Linux with Python 3 and tmux: python3 tests/test_tmux_job.py -v"""

import base64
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


if __name__ == "__main__":
    unittest.main()
