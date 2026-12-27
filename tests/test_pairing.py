"""Linux-only, synthetic, no SSH connection."""
import base64
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

SCRIPT = Path(__file__).resolve().parents[1] / "remote" / "kagent_pairing.py"


class Pairing(unittest.TestCase):
    def setUp(self):
        workspace = tempfile.TemporaryDirectory()
        self.addCleanup(workspace.cleanup)
        self.roots = [Path(workspace.name) / s for s in ("a", "b")]
        for root in self.roots:
            root.mkdir()
        self.left = "secret1,0,0\nsecret2,1,1\nsecret3,1,0\nsecret4,1,0\n"
        self.right = "secret4,1,0\nsecret3,1,1\nsecret2,1,0\nsecret1,0,0\n"
        self.prepare(self.right)

    def prepare(self, right):
        hashes = []
        for root, content in zip(self.roots, (self.left, right)):
            data = ("sample_id,y_true,y_pred\n" + content).encode()
            (root / "predictions.csv").write_bytes(data)
            hashes.append(hashlib.sha256(data).hexdigest())
        self.packet = dict(roots=list(map(str, self.roots)), hashes=hashes, labels=["0", "1"])

    def audit(self):
        encoded = base64.urlsafe_b64encode(json.dumps(self.packet).encode()).rstrip(b"=")
        text = subprocess.check_output([sys.executable, "-I", "-S", "-B", "--", SCRIPT,
                                        "paired", encoded]).decode()
        self.assertNotIn("secret", text)
        return json.loads(text)

    def test_reordered(self):
        self.assertEqual(self.audit(), dict(coverage=4, conflicts=0, counts=[1, 1, 1, 1],
                                            hashes=self.packet["hashes"]))

    def test_conflict_despite_identical_correctness(self):
        self.prepare(self.left.replace("secret1,0,0", "secret1,1,1"))
        self.assertEqual(self.audit(), dict(coverage=4, conflicts=1, hashes=self.packet["hashes"]))

    def test_unmatched(self):
        self.prepare(self.right.replace("secret1", "new"))
        self.assertEqual(self.audit(), dict(coverage=3, conflicts=0, hashes=self.packet["hashes"]))

    def test_invalid(self):
        self.prepare(self.right.replace("secret1", "secret2"))
        self.assertEqual(self.audit(), {"issue": "invalid"})
        self.prepare(self.right.replace("secret1,0,0", "secret1,0,2"))
        self.assertEqual(self.audit(), {"issue": "encoding"})

    def test_version_and_symlinks(self):
        path = self.roots[0] / "predictions.csv"
        path.write_bytes(b"edited")
        self.assertEqual(self.audit(), {"issue": "changed"})
        path.unlink()
        self.assertEqual(self.audit(), {"issue": "missing"})
        path.symlink_to(self.roots[1] / "predictions.csv")
        self.assertEqual(self.audit(), {"issue": "missing"})
        link = self.roots[0].parent / "alias"
        link.symlink_to(self.roots[1])
        path.unlink()
        self.prepare(self.right)
        self.packet["roots"][1] = str(link)
        self.assertEqual(self.audit(), {"issue": "missing"})


if __name__ == "__main__":
    unittest.main()
