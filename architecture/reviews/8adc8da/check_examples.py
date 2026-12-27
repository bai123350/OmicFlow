"""Offline examples for the 8adc8da design review, all inputs synthetic.

Run from the repository with python -B architecture/reviews/8adc8da/check_examples.py
Only the current split and prediction readers are exercised. The comparison
and statistics below serve as independent test oracles for the proposed changes.
"""

import hashlib
import importlib.util
import math
from pathlib import Path
import unittest
from unittest.mock import patch


root = Path(__file__).resolve().parents[3]
spec = importlib.util.spec_from_file_location("metrics", root / "remote/kagent_metrics.py")
metrics = importlib.util.module_from_spec(spec)
spec.loader.exec_module(metrics)


def receipt(pairs):
    payload = "sample_id,y_true,y_pred\n" + "".join(
        f"{sample},{truth},{guess}\n" for sample, truth, guess in pairs
    )
    raw = payload.encode()
    accuracy = {sample.encode(): truth == guess for sample, truth, guess in pairs}
    with patch.object(metrics, "read_evidence_file", return_value=raw):
        return metrics.capture_predictions(hashlib.sha256(raw).hexdigest(), accuracy)


def compare(left, right):
    """Four paired cells, ordered both correct, left only, right only, neither."""
    def index(rows):
        by_id = {sample: (truth, guess) for sample, truth, guess in rows}
        if len(by_id) != len(rows) or not by_id:
            raise ValueError("duplicate or empty")
        return by_id

    a, b = index(left), index(right)
    if a.keys() != b.keys():
        raise ValueError("scope")
    counts = [0, 0, 0, 0]
    for sample, (truth, guess) in a.items():
        other_truth, other_guess = b[sample]
        if truth != other_truth:
            raise ValueError("truth")
        counts[2 * (guess != truth) + (other_guess != truth)] += 1
    return counts


def exact_percentiles(both, left, right, neither):
    """Enumerate the multinomial distribution with integer weights, no RNG."""
    n = both + left + right + neither
    weights = [0] * (2 * n + 1)
    for losses in range(n + 1):
        for wins in range(n + 1 - losses):
            ties = n - losses - wins
            ways = math.comb(n, losses) * math.comb(n - losses, wins)
            weights[n + wins - losses] += (
                ways * left ** losses * right ** wins * (both + neither) ** ties
            )
    total = n ** n
    if sum(weights) != total:
        raise ArithmeticError("unexpected total weight")

    def percentile(numerator):
        cumulative = 0
        for i, weight in enumerate(weights):
            cumulative += weight
            if cumulative * 40 >= total * numerator:
                return 100 * (i - n) / n
        raise ArithmeticError("unreachable percentile")

    return percentile(1), percentile(39)


class Examples(unittest.TestCase):
    def test_current_receipts_cannot_establish_equal_truth(self):
        a = [("s1", 0, 0), ("s2", 1, 0)]
        b = [("s2", 1, 0), ("s1", 1, 1)]
        for r in (receipt(a), receipt(b)):
            self.assertIsNone(r["issue"])
            self.assertEqual((r["checked_count"], r["mismatch_count"]), (2, 0))
        with self.assertRaisesRegex(ValueError, "truth"):
            compare(a, b)
        self.assertEqual(compare(a, list(reversed(a))), [1, 0, 0, 1])
        for invalid in (a[:1], a + a[:1]):
            with self.assertRaises(ValueError):
                compare(a, invalid)

    def test_equal_marginal_accuracy_different_paired_evidence(self):
        for both, interval in [(80, (1, 10)), (65, (-7, 17))]:
            a = [(i, True, i < 80) for i in range(100)]
            b = [(i, True, i < both or 80 <= i < 165 - both) for i in range(100)]
            cells = compare(a, b)
            self.assertEqual(cells, [both, 80 - both, 85 - both, both - 65])
            self.assertEqual(exact_percentiles(*cells), interval)

    def test_disjoint_rows_can_still_share_a_site(self):
        raw = b"sample_id,split\ns1,train\ns2,test\n"
        train, test = [metrics.split_membership(raw, v) for v in ("train", "test")]
        self.assertNotEqual(train[0], test[0])
        self.assertEqual((train[1], test[1]), (1, 1))
        sites = {"s1": "G1", "s2": "G1"}
        self.assertEqual({sites["s1"]} & {sites["s2"]}, {"G1"})
        self.assertEqual([start - 3 - 1 >= 2 for start in (5, 6)], [False, True])

    def test_bh_adjustment_for_a_prespecified_family(self):
        # Sorted raw p-values. Clip to 1 and enforce monotonicity from the right.
        raw = [0.01, 0.04, 0.90]
        adjusted = [1.0] * len(raw)
        ceiling = 1.0
        for i in reversed(range(len(raw))):
            ceiling = adjusted[i] = min(ceiling, raw[i] * len(raw) / (i + 1))
        for result, expected in zip(adjusted, [0.03, 0.06, 0.90]):
            self.assertAlmostEqual(result, expected)


if __name__ == "__main__":
    unittest.main(verbosity=2)
