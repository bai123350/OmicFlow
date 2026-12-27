"""Exercise manifest capture without requiring a running Linux job."""
import hashlib
import json
from pathlib import Path
import sys
import unittest
from unittest.mock import patch

with patch.object(sys, "path", [str(Path(__file__).resolve().parents[1] / "remote"), *sys.path]):
    import kagent_metrics


class RateManifestTest(unittest.TestCase):
    def capture(self, spec, version=1):
        raw = b"ratio\n0.2\n"
        manifest = dict(schema_version=version, dataset="audit", dataset_version="1",
                        split="test", metrics_sha256=hashlib.sha256(raw).hexdigest(),
                        metrics={"ratio": spec})
        if version == 4:
            manifest.update(split_file_sha256="a"*64, predictions_sha256="b"*64,
                            metrics={"accuracy": dict(spec, unit="fraction")})
        with patch.object(kagent_metrics, "read_evidence_file", return_value=json.dumps(manifest).encode()):
            return kagent_metrics.capture_experiment(raw, read_split=False)[0]

    def test_rate_structure_is_strict_and_old_definitions_remain_readable(self):
        spec = dict(definition="completion", unit="ratio", aggregation="pooled")
        rate = dict(numerator="completed", denominator="enrolled", grouping="station", missing="exclude")
        self.assertIsNone(self.capture(spec)["issue"])
        result = self.capture(dict(spec, rate=rate))
        self.assertIsNone(result["issue"])
        self.assertEqual(result["manifest"]["metrics"]["ratio"]["rate"], rate)
        for bad in (None, {}, dict(rate, numerator=" "), dict(rate, extra="ignored"),
                    dict(rate, grouping=4), dict(rate, missing="NA\n")):
            with self.subTest(rate=bad):
                self.assertEqual(self.capture(dict(spec, rate=bad))["issue"], "manifest_invalid")
        self.assertEqual(self.capture(dict(spec, rate=rate), 4)["issue"], "manifest_invalid")
        self.assertIsNone(self.capture(spec, 4)["issue"])


if __name__ == "__main__":
    unittest.main()
