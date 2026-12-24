"""Run the exact Linux notebook bootstraps over pipes, with no SSH credentials."""
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest


KERNELS = Path(__file__).resolve().parents[1] / "apps" / "desktop" / "src" / "notebook"


@unittest.skipUnless(sys.platform == "linux", "notebook interpreters run on Linux")
class Notebook(unittest.TestCase):
    def cells(self, language, commands):
        if language == "r":
            program = shutil.which("Rscript")
            if not program:
                self.skipTest("Rscript not installed")
            argv = [program, "--vanilla", "-e", (KERNELS / "kernel.R").read_text()]
        else:
            argv = [sys.executable, "-I", "-B", "-u", "-c", (KERNELS / "kernel.py").read_text()]
        with tempfile.TemporaryDirectory() as root:
            request = "".join(cmd.encode().hex() + "\n" for cmd in commands)
            result = subprocess.run(argv, cwd=root, input=request, capture_output=True,
                                    text=True, timeout=20)
        self.assertEqual(result.returncode, 0, result.stderr)
        replies = result.stdout.splitlines()
        self.assertEqual(len(replies), len(commands), result.stdout[:500])
        rows = []
        for line in replies:
            tag, status, text, variables, png = line.split("\t")
            self.assertEqual(tag, "NB1")
            rows.append((status, bytes.fromhex(text).decode(),
                         bytes.fromhex(variables).decode(), bytes.fromhex(png)))
        return rows

    def test_python_cells_keep_state_and_recover_from_errors(self):
        first, failed, last = self.cells("python", [
            "x = 41\nprint('站点 A')", "1/0", "x+1"])
        self.assertEqual(first[0:2], ("ok", "站点 A\n"))
        self.assertIn("x", first[2])
        self.assertEqual(failed[0], "error")
        self.assertIn("ZeroDivisionError", failed[1])
        self.assertEqual(last[0:2], ("ok", "42\n"))
        self.assertEqual(self.cells("python", ["x"])[0][0], "error")

    def test_long_text_is_limited_without_losing_next_frame(self):
        first, second = self.cells("python", ["print('T'*200000)", "print(7)"])
        self.assertLess(len(first[1]), 10000)
        self.assertIn("truncated", first[1])
        self.assertEqual(second[1], "7\n")

    def test_a_figure_is_not_reattributed_to_later_cells(self):
        # Emulate the small part of pyplot used by the preview when the
        # optional plotting package is absent from a test worker.
        create_plot = """
import sys, types
figure = types.SimpleNamespace(stale=True, savefig=lambda f, **kw: f.write(b'plot'))
sys.modules['matplotlib.pyplot'] = types.SimpleNamespace(
    get_fignums=lambda: [1], gcf=lambda: figure)
"""
        first, next_cell = self.cells("python", [create_plot, "7"])
        self.assertEqual(first[3], b"plot")
        self.assertEqual(next_cell[3], b"")

    def test_r_warnings_belong_to_the_cell_that_emitted_them(self):
        first, second = self.cells("r", ['warning("verify inputs")', "7"])
        self.assertIn("verify inputs", first[1])
        self.assertNotIn("verify inputs", second[1])

    def test_r_variables_plot_and_failed_expression(self):
        first, failed, last = self.cells("r", [
            'x <- c(1,2,3)\ncat("站点 A")', 'stop("expected")',
            "plot(x)\nmean(x)"])
        self.assertIn("站点 A", first[1])
        self.assertIn("x", first[2])
        self.assertEqual(failed[0], "error")
        self.assertIn("expected", failed[1])
        self.assertIn("[1] 2", last[1])
        self.assertTrue(last[3].startswith(b"\x89PNG\r\n\x1a\n"))
        self.assertEqual(self.cells("r", ["x"])[0][0], "error")


if __name__ == "__main__":
    unittest.main()
