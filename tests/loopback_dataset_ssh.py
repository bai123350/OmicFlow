"""Opt-in Linux acceptance test: python3 -B tests/loopback_dataset_ssh.py -v

Uses an ephemeral OpenSSH server on loopback, separate ssh clients, temporary
keys, and the installed Python and Rscript. Requires no existing SSH identity.
"""
import base64
from contextlib import contextmanager
import hashlib
import json
import os
from pathlib import Path
import pwd
import shlex
import shutil
import socket
import subprocess
import tempfile
import time
import unittest
import uuid


ROOT = Path(__file__).resolve().parents[1]
EXAMPLE = ROOT / "examples" / "order-totals"
EXPECTED = b"item\ttotal_cents\npen\t375\nnotebook\t700\nruler\t300\n"
STARTED = "test-starts"
RELEASE = "test-release"
# Gate the temporary copies so the submitting connection must have closed
# before either example can produce its output. Production scripts stay short.
PY_GATE = f"""from pathlib import Path
import time
with open('{STARTED}', 'a') as counter:
    counter.write('start\\n')
print('waiting for reconnect', flush=True)
while not Path('{RELEASE}').exists():
    time.sleep(0.05)
"""
R_GATE = f"""cat("start\\n", file = "{STARTED}", append = TRUE)
cat("waiting for reconnect\\n")
while (!file.exists("{RELEASE}")) Sys.sleep(0.05)
"""


@contextmanager
def loopback_ssh(private):
    sshd = shutil.which("sshd") or "/usr/sbin/sshd"
    for key in ["client", "host"]:
        subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", str(private / key)],
                       check=True)
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    user = pwd.getpwuid(os.getuid()).pw_name
    host_key = (private / "host.pub").read_text().split()
    known = private / "known_hosts"
    known.write_text(f"[127.0.0.1]:{port} {host_key[0]} {host_key[1]}\n")
    config = private / "sshd.conf"
    config.write_text("\n".join([
        f"Port {port}", "ListenAddress 127.0.0.1", f"HostKey {private / 'host'}",
        f"PidFile {private / 'pid'}", f"AuthorizedKeysFile {private / 'client.pub'}",
        f"AllowUsers {user}", "AuthenticationMethods publickey", "PasswordAuthentication no",
        "KbdInteractiveAuthentication no", "UsePAM no", "DisableForwarding yes", "PermitTTY no",
        "PermitUserRC no", "PrintMotd no", "PrintLastLog no", "LogLevel ERROR",
        # /tmp is shared, but all configured key files live in this new 0700 directory.
        "StrictModes no", "",
    ]))
    argv = ["ssh", "-n", "-T", "-F", "/dev/null", "-o", "StrictHostKeyChecking=yes", "-o", "BatchMode=yes",
            "-o", "IdentitiesOnly=yes", "-o", "IdentityAgent=none", "-o", "ForwardAgent=no",
            "-o", "ConnectTimeout=3", "-o", f"UserKnownHostsFile={known}",
            "-o", "GlobalKnownHostsFile=/dev/null", "-i", str(private / "client"),
            "-p", str(port), f"{user}@127.0.0.1"]
    with (private / "sshd.log").open("w+") as log:
        server = subprocess.Popen([sshd, "-D", "-e", "-f", str(config)], stderr=log)
        try:
            deadline = time.monotonic() + 5
            while True:
                if server.poll() is not None:
                    log.seek(0)
                    raise RuntimeError("temporary sshd exited: " + log.read())
                try:
                    with socket.create_connection(("127.0.0.1", port), timeout=0.2):
                        break
                except OSError:
                    if time.monotonic() >= deadline:
                        raise RuntimeError("temporary sshd did not listen on loopback")
                    time.sleep(0.05)

            def ssh(*args):
                return subprocess.run([*argv, shlex.join(str(arg) for arg in args)],
                                      stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=10,
                                      check=True).stdout
            ssh("true")
            yield ssh
        finally:
            server.terminate()
            server.wait(timeout=5)


class DatasetSSHTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        temp = tempfile.TemporaryDirectory(prefix="kagent-dataset-ssh-")
        cls.addClassCleanup(temp.cleanup)
        private = Path(temp.name)
        cls.root = private / "work"
        cls.root.mkdir(mode=0o700)
        cls.helper = private / "kagent_experiment.py"
        shutil.copyfile(ROOT / "remote" / "kagent_experiment.py", cls.helper)
        shutil.copyfile(EXAMPLE / "orders.csv", cls.root / "orders.csv")
        conn = loopback_ssh(private)
        cls.ssh = staticmethod(conn.__enter__())
        cls.addClassCleanup(conn.__exit__, None, None, None)

    def invoke(self, command, packet):
        token = base64.urlsafe_b64encode(json.dumps(packet).encode()).decode().rstrip("=")
        return json.loads(self.ssh("python3", "-B", self.helper, command, token))

    def request(self, script, filename="orders.csv"):
        inspected = self.invoke("inspect", {"root":str(self.root), "script":script, "input":filename})
        self.assertEqual(inspected["script_sha256"], hashlib.sha256((self.root / script).read_bytes()).hexdigest())
        self.assertEqual(inspected["input_sha256"], hashlib.sha256((self.root / filename).read_bytes()).hexdigest())
        return {"root":str(self.root), "run_id":str(uuid.uuid4()), "spec":{
            "script":script, "input":filename, "script_sha256":inspected["script_sha256"],
            "expected_input_sha256":inspected["input_sha256"], "params":{},
            "timeout_seconds":30, "dataset_output":"result.tsv"}}

    def wait(self, request, ready):
        deadline = time.monotonic() + 15
        while time.monotonic() < deadline:
            receipt = self.invoke("status", request)
            if ready(receipt):
                return receipt
            if receipt["status"] != "running":
                self.fail(f"job stopped early: {receipt}")
            time.sleep(0.1)
        self.fail("timed out awaiting the remote receipt")

    def verify_result(self, req, receipt):
        self.assertEqual(receipt["status"], "succeeded", receipt)
        self.assertEqual(receipt["run_id"], req["run_id"])
        self.assertEqual(receipt["metrics"], {})
        self.assertEqual(receipt["script_sha256"], req["spec"]["script_sha256"])
        self.assertEqual(receipt["input_sha256"], req["spec"]["expected_input_sha256"])
        run = Path(receipt["run_dir"])
        self.assertEqual(self.ssh("cat", run / "result.tsv"), EXPECTED)
        self.assertIn({"name":"result.tsv", "sha256":hashlib.sha256(EXPECTED).hexdigest()},
                      receipt["artifacts"])
        self.assertEqual(self.ssh("cat", run / "stdout.log").decode(), receipt["stdout_tail"])
        self.assertIn("Wrote 3 order totals", receipt["stdout_tail"])
        self.assertEqual(receipt["stderr_tail"], "")

    def test_unmodified_examples_produce_identical_tsv(self):
        for script in ["totals.py", "totals.R"]:
            with self.subTest(script=script):
                shutil.copyfile(EXAMPLE / script, self.root / script)
                req = self.request(script)
                self.invoke("start", req)
                self.verify_result(req, self.wait(req, lambda r: r["status"] != "running"))

    def test_python_and_r_continue_after_the_submitting_ssh_client_exits(self):
        for script, gate in [("totals.py", PY_GATE), ("totals.R", R_GATE)]:
            with self.subTest(script=script):
                (self.root / script).write_text(gate + (EXAMPLE / script).read_text())
                req = self.request(script)
                started = self.invoke("start", req)
                run = Path(started["run_dir"])
                self.assertEqual(started["status"], "running")
                self.assertEqual(run, self.root / ".omicflow-runs" / req["run_id"])
                # invoke() waited for the submitting SSH process to exit. Status
                # and each following command use a freshly authenticated client.
                live = self.wait(req, lambda r: "waiting for reconnect" in r["stdout_tail"])
                self.assertEqual(live["status"], "running")
                self.assertEqual(self.invoke("start", req)["run_dir"], str(run))
                self.ssh("touch", run / RELEASE)
                final = self.wait(req, lambda r: r["status"] != "running")
                self.verify_result(req, final)
                self.assertEqual(self.invoke("start", req), final)
                self.assertEqual(self.ssh("cat", run / STARTED), b"start\n")

    def test_failed_script_and_legacy_metrics_contract(self):
        script = "failure-test.py"
        shutil.copyfile(EXAMPLE / "totals.py", self.root / script)
        (self.root / "bad.csv").write_text("item,units,unit_price_cents\npen,bad,125\n")
        req = self.request(script, "bad.csv")
        self.invoke("start", req)
        failed = self.wait(req, lambda r: r["status"] != "running")
        self.assertEqual(failed["status"], "failed")
        self.assertEqual(failed["artifacts"], [])
        self.assertIn("units and unit_price_cents", failed["stderr_tail"])
        self.assertIn(failed["stderr_tail"].encode(), self.ssh("cat", Path(failed["run_dir"]) / "stderr.log"))
        self.assertEqual(self.invoke("start", req), failed)

        legacy = self.request(script)
        del legacy["spec"]["dataset_output"]
        self.invoke("start", legacy)
        receipt = self.wait(legacy, lambda r: r["status"] != "running")
        self.assertEqual(receipt["status"], "failed")
        self.assertIn("metrics.csv", receipt["error"])


if __name__ == "__main__":
    unittest.main()
