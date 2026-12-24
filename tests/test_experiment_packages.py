"""No network, pip, or external registries are used, even in the integration tests."""
import base64
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest


HELPER = Path(__file__).resolve().parents[1] / "remote" / "kagent_packages.py"


@unittest.skipUnless(sys.platform.startswith("linux"), "Linux experiment node")
class PackageEnvironments(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.source = self.root / ".omicflow-packages" / "python"
        self.source.mkdir(parents=True)
        self.script = self.root / "program.py"
        self.script.write_text('raise RuntimeError("must not launch")')

    def call(self, action, expect_error=False, **extra):
        request = dict(root=str(self.root), script=self.script.name, **extra)
        token = base64.urlsafe_b64encode(json.dumps(request).encode()).decode().rstrip("=")
        run = subprocess.run([sys.executable, "-I", "-S", "-B", str(HELPER), action, token],
                             capture_output=True, text=True, timeout=60)
        if expect_error:
            self.assertNotEqual(run.returncode, 0)
            self.assertFalse(run.stdout)
            return run.stderr
        self.assertEqual(run.returncode, 0, run.stderr)
        return json.loads(run.stdout)

    def staged(self, language):
        sys.path.insert(0, str(HELPER.parent))
        try:
            import kagent_packages as packages
            return packages.profile(language, self.source)
        finally:
            sys.path.pop(0)

    def test_capture_is_read_only_and_uses_version_metadata(self):
        result = self.call("capture")
        self.assertEqual(result["manifest"]["language"], "python")
        self.assertEqual(result["manifest"]["version"], ".".join(map(str, sys.version_info[:3])))
        data = json.dumps(result["manifest"], separators=(",", ":"), sort_keys=True).encode()
        self.assertEqual(result["sha256"], hashlib.sha256(data).hexdigest())
        self.assertFalse((self.root / ".omicflow-runs").exists())
        self.assertIn("unexpected", self.call("capture", True, command="pip"))

    def test_offline_python_rebuild_reports_drift_and_isolates_real_package(self):
        package = self.source / "my_pkg-1.0.dist-info"
        package.mkdir()
        (package / "METADATA").write_text("Metadata-Version: 2.1\nName: My_Pkg\nVersion: 1.0\n\n")
        module = self.source / "my_pkg.py"
        module.write_text("VALUE = 9")
        expected = self.staged("python")
        self.assertEqual(expected["manifest"]["packages"], {"my-pkg": "1.0"})
        drift = self.call("rebuild", sha256="0" * 64)
        self.assertIsNone(drift["directory"])
        self.assertFalse((self.root / ".omicflow-runs").exists())
        result = self.call("rebuild", sha256=expected["sha256"])
        self.assertEqual(result["sha256"], expected["sha256"])
        path = Path(result["directory"])
        self.assertEqual(path.parent, self.root / ".omicflow-runs" / ".environments")
        module.write_text("VALUE = 12")
        value = subprocess.check_output([str(path / "bin/python"), "-I", "-B", "-c",
                                         "import my_pkg;print(my_pkg.VALUE)"], text=True)
        self.assertEqual(value.strip(), "9")
        self.assertNotEqual(self.call("rebuild", sha256=expected["sha256"])["directory"], str(path))

    def test_rejects_links_and_automatic_python_startup_hooks(self):
        expected = self.staged("python")
        link = self.source / "redirect.py"
        link.symlink_to(self.script)
        self.assertIn("regular", self.call("rebuild", True, sha256=expected["sha256"]))
        link.unlink()
        (self.source / "unsafe.pth").write_text("import this")
        self.assertIn("startup", self.call("rebuild", True, sha256=expected["sha256"]))
        self.source.rename(self.source.with_name("other"))
        self.source.symlink_to(self.root, target_is_directory=True)
        self.call("rebuild", True, sha256=expected["sha256"])

    def test_missing_library_or_untrusted_metadata_does_not_publish_a_directory(self):
        (self.source / "foo-0.1.dist-info").symlink_to(self.root, target_is_directory=True)
        self.assertIn("regular", self.call("rebuild", True, sha256="a" * 64))
        self.source.rename(self.source.with_name("other"))
        self.assertIn("offline library", self.call("rebuild", True, sha256="a" * 64))
        self.assertFalse((self.root / ".omicflow-runs").exists())

    @unittest.skipUnless(shutil.which("Rscript"), "requires Rscript")
    def test_r_collects_versions_and_rebuilds_local_library(self):
        self.script = self.root / "model.R"
        self.script.write_text('stop("must not launch")')
        self.source = self.source.with_name("R")
        self.source.mkdir()
        captured = self.call("capture")
        self.assertEqual(captured["manifest"]["language"], "R")
        self.assertIn("base", captured["manifest"]["packages"])
        expected = self.staged("R")
        result = self.call("rebuild", sha256=expected["sha256"])
        self.assertEqual(result["manifest"], expected["manifest"])
        path = Path(result["directory"])
        probe = subprocess.check_output([str(path / "bin/Rscript"), "-e", "cat(.libPaths()[[1]])"],
                                        text=True)
        self.assertEqual(Path(probe), path / "library")


if __name__ == "__main__":
    unittest.main()
