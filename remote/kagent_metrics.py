"""Summarize numeric columns of metrics.csv in a bound Linux experiment directory."""

from array import array
from contextlib import contextmanager
from decimal import Decimal, InvalidOperation
import csv
import hashlib
import io
import json
import math
import os
import stat
from statistics import mean
import sys


MAX_BYTES = 8 * 1024 * 1024
MAX_COLUMNS = 64
MAX_MANIFEST = 16 * 1024
MAX_SUMMARY = 64 * 1024
MAX_SPLIT_ROWS = 100_000
MISSING = {"", "na", "n/a", "nan", "null"}


@contextmanager
def open_metrics(directory_fd=None):
    # Preflight and the worker open the same fixed filename, relative to the
    # selected directory, and never follow links or wait on a named pipe.
    fd = os.open("metrics.csv", os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=directory_fd)
    with os.fdopen(fd, "rb") as stream:
        info = os.fstat(stream.fileno())
        if not stat.S_ISREG(info.st_mode):
            raise ValueError("metrics.csv 必须是普通文件")
        if info.st_size > MAX_BYTES:
            raise ValueError("metrics.csv 超过 8 MiB")
        yield stream, info


def unique_object(pairs):
    value = dict(pairs)
    if len(value) != len(pairs):
        raise ValueError("duplicate manifest key")
    return value


def valid_text(value, limit=256):
    return isinstance(value, str) and 0 < len(value) <= limit and value.strip() == value and value.isprintable()


def valid_digest(value):
    return (isinstance(value, str) and len(value) == 64
            and all(c in "0123456789abcdefABCDEF" for c in value))


def read_evidence_file(name, limit):
    # Read only fixed filenames in the worker's already bound cwd.
    fd = os.open(name, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    with os.fdopen(fd, "rb") as source:
        before = os.fstat(fd)
        if not stat.S_ISREG(before.st_mode) or before.st_size > limit:
            raise ValueError("invalid evidence file")
        raw = source.read(limit + 1)
        try:
            after = os.stat(name, follow_symlinks=False)
        except FileNotFoundError:
            raise ValueError("evidence file removed during read") from None
        if (len(raw) != before.st_size or not os.path.samestat(before, after)
                or (before.st_size, before.st_mtime_ns, before.st_ctime_ns)
                != (after.st_size, after.st_mtime_ns, after.st_ctime_ns)):
            raise ValueError("evidence file changed during read")
        return raw


def split_membership(raw, split):
    rows = csv.reader(io.StringIO(raw.decode("utf-8-sig"), newline=""), strict=True)
    if next(rows, None) != ["sample_id", "split"]:
        raise ValueError("invalid split header")
    seen = set()
    selected = []
    for row in rows:
        if len(seen) >= MAX_SPLIT_ROWS or len(row) != 2:
            raise ValueError("invalid split row")
        sample, group = row
        if not valid_text(sample) or not valid_text(group) or sample in seen:
            raise ValueError("invalid sample or split")
        seen.add(sample)
        if group == split:
            selected.append(sample.encode("utf-8"))
    if not selected:
        raise ValueError("empty selected split")
    return membership_digest(selected), len(selected)


def membership_digest(samples):
    # The digest is independent of CSV quoting, BOM, row order and other groups.
    # Prefix lengths avoid collisions between concatenations such as [a, bc] and [ab, c].
    membership = hashlib.sha256()
    for sample in sorted(samples):
        membership.update(len(sample).to_bytes(4, "big"))
        membership.update(sample)
    return membership.hexdigest()


def capture_split(manifest):
    evidence = dict(file_sha256=None, membership_sha256=None, sample_count=None, issue=None)
    try:
        raw = read_evidence_file("split.csv", MAX_BYTES)
        evidence["file_sha256"] = hashlib.sha256(raw).hexdigest()
        if manifest["split_file_sha256"].lower() == evidence["file_sha256"]:
            evidence["membership_sha256"], evidence["sample_count"] = split_membership(raw, manifest["split"])
        else:
            evidence["issue"] = "split_digest_mismatch"
    except FileNotFoundError:
        evidence["issue"] = "split_missing"
    except (OSError, ValueError, csv.Error):
        evidence["issue"] = "split_invalid"
    return evidence


def prediction_results(raw):
    rows = csv.reader(io.StringIO(raw.decode("utf-8-sig"), newline=""), strict=True)
    if next(rows, None) != ["sample_id", "y_true", "y_pred"]:
        raise ValueError("invalid predictions header")
    results = {}
    for row in rows:
        if len(results) >= MAX_SPLIT_ROWS or len(row) != 3 or not all(valid_text(value) for value in row):
            raise ValueError("invalid prediction row")
        sample, truth, predicted = row
        key = sample.encode("utf-8")
        if key in results:
            raise ValueError("duplicate prediction sample")
        results[key] = truth == predicted
    if not results:
        raise ValueError("empty predictions")
    return results


def capture_predictions(declared_hash, accuracy):
    evidence = dict(file_sha256=None, checked_count=None, mismatch_count=None, issue=None)
    try:
        raw = read_evidence_file("predictions.csv", MAX_BYTES)
        evidence["file_sha256"] = hashlib.sha256(raw).hexdigest()
        if declared_hash.lower() != evidence["file_sha256"]:
            evidence["issue"] = "predictions_digest_mismatch"
        elif accuracy is None:
            evidence["issue"] = "accuracy_invalid"
        else:
            results = prediction_results(raw)
            if results.keys() != accuracy.keys():
                evidence["issue"] = "predictions_samples_mismatch"
            else:
                evidence["checked_count"] = len(results)
                evidence["mismatch_count"] = sum(value != accuracy[key] for key, value in results.items())
    except FileNotFoundError:
        evidence["issue"] = "predictions_missing"
    except (OSError, ValueError, csv.Error):
        evidence["issue"] = "predictions_invalid"
    return evidence


def capture_experiment(metrics, read_split=True):
    captured = dict(metrics_sha256=hashlib.sha256(metrics).hexdigest(),
                    manifest_sha256=None, manifest=None, issue=None)
    version = None
    try:
        raw = read_evidence_file("experiment.json", MAX_MANIFEST)
        captured["manifest_sha256"] = hashlib.sha256(raw).hexdigest()
        manifest = json.loads(raw.decode("utf-8-sig"), object_pairs_hook=unique_object)
        version = manifest.get("schema_version") if isinstance(manifest, dict) else None
        if type(version) is not int or version not in (1, 2, 3, 4):
            raise ValueError("invalid manifest version")
        keys = {"schema_version", "metrics_sha256", "dataset", "dataset_version", "split", "metrics"}
        if "seed" in manifest:
            seed = manifest["seed"]
            if type(seed) is not int or not -(1 << 63) <= seed < (1 << 63):
                raise ValueError("invalid random seed")
            keys.add("seed")
        if version >= 2:
            keys.add("split_file_sha256")
            if not valid_digest(manifest.get("split_file_sha256")):
                raise ValueError("invalid split digest")
        if version == 4:
            keys.add("predictions_sha256")
            if not valid_digest(manifest.get("predictions_sha256")):
                raise ValueError("invalid predictions digest")
        if manifest.keys() != keys:
            raise ValueError("invalid manifest fields")
        digest = manifest["metrics_sha256"]
        if (not valid_digest(digest)
                or not all(valid_text(manifest[k]) for k in ("dataset", "dataset_version", "split"))):
            raise ValueError("invalid manifest data")
        fields = manifest["metrics"]
        if not isinstance(fields, dict) or not 1 <= len(fields) <= MAX_COLUMNS:
            raise ValueError("invalid metric definitions")
        if version >= 3 and "sample_id" in fields:
            raise ValueError("sample_id is reserved for observation identity")
        required = {"definition", "unit", "aggregation"}
        for name, spec in fields.items():
            if (not valid_text(name, 100) or not isinstance(spec, dict)
                    or spec.keys() not in (required, required | {"rate"})
                    or not all(valid_text(spec[k]) for k in required)):
                raise ValueError("invalid metric definition")
            if "rate" in spec:
                rate = spec["rate"]
                if ((version == 4 and name == "accuracy") or not isinstance(rate, dict)
                        or rate.keys() != {"numerator", "denominator", "grouping", "missing"}
                        or not all(valid_text(v) for v in rate.values())):
                    raise ValueError("invalid custom rate definition")
        if version == 4 and ("accuracy" not in fields or fields["accuracy"]["unit"] != "fraction"):
            raise ValueError("predictions require a per-sample accuracy fraction")
        captured["manifest"] = manifest
        if digest.lower() != captured["metrics_sha256"]:
            captured["issue"] = "metrics_digest_mismatch"
        elif version >= 2 and read_split:
            captured["split_evidence"] = capture_split(manifest)
    except FileNotFoundError:
        captured["issue"] = "manifest_missing"
    except (OSError, ValueError, RecursionError):
        captured["issue"] = "manifest_invalid"
    return captured, version


class ObservedSamples:
    """Keep IDs local while recording which finite values enter each metric's summary."""

    def __init__(self, names, metrics, check_accuracy):
        self.id_column = names.index("sample_id")
        self.seen = set()
        self.by_column = {i: [] for i, name in enumerate(names) if name in metrics}
        self.accuracy_column = names.index("accuracy") if check_accuracy and "accuracy" in names else None
        self.binary_accuracy = True

    def begin_row(self, row):
        sample = row[self.id_column]
        if not valid_text(sample) or len(self.seen) >= MAX_SPLIT_ROWS:
            return None
        encoded = sample.encode("utf-8")
        if encoded in self.seen:
            return None
        self.seen.add(encoded)
        return encoded

    def evidence(self, names, columns):
        return {
            names[i]: dict(membership_sha256=membership_digest(samples), sample_count=len(samples))
            for i, samples in self.by_column.items() if columns[i]
        }

    def record(self, index, sample, cell, number):
        if index in self.by_column:
            self.by_column[index].append(sample)
        if index == self.accuracy_column and self.binary_accuracy:
            # A decimal very close to 0 or 1 can round to that float. Verify the
            # reported literal before using a binary observation as evidence.
            try:
                self.binary_accuracy = number in (0.0, 1.0) and Decimal(cell) == int(number)
            except InvalidOperation:
                self.binary_accuracy = False

    def reported_accuracy(self, columns):
        i = self.accuracy_column
        if i is None or not self.binary_accuracy or not columns[i]:
            return None
        return dict(zip(self.by_column[i], columns[i]))


def summarize():
    with open_metrics() as (stream, before):
        data = stream.read(MAX_BYTES + 1)
        after = os.fstat(stream.fileno())
        if len(data) != before.st_size or before.st_mtime_ns != after.st_mtime_ns:
            raise ValueError("读取期间文件已变更，请在写入完成后重试")
    capture_fd = os.environ.get("OMICFLOW_METRICS_CAPTURE_FD")
    captured, version = capture_experiment(data, read_split=capture_fd is not None)
    rows = csv.reader(io.StringIO(data.decode("utf-8-sig"), newline=""), strict=True)
    names = [name.strip() for name in next(rows, [])]
    if (not 1 <= len(names) <= MAX_COLUMNS or len(set(names)) != len(names)
            or any(not name or not name.isprintable() for name in names)):
        raise ValueError("需要 1 至 64 个非空且互不重复的列名")
    # A numeric column may have missing observations. A text or non-finite
    # value excludes that column rather than biasing its aggregate.
    columns = [array("d") for _ in names]
    observed = None
    id_column = None
    # An unreadable manifest may describe per-sample observations. Keep IDs
    # off stdout even when JSON parsing failed before we could read its version.
    known_legacy = type(version) is int and version in (1, 2)
    private_ids = version in (3, 4) or (captured["issue"] == "manifest_invalid" and not known_legacy)
    if private_ids and "sample_id" in names:
        id_column = names.index("sample_id")
        columns[id_column] = None
        if version in (3, 4) and capture_fd is not None and captured["issue"] is None:
            observed = ObservedSamples(names, captured["manifest"]["metrics"], check_accuracy=version == 4)
    count = 0
    for row in rows:
        if not row:
            continue
        if len(row) != len(names):
            raise ValueError(f"第 {rows.line_num} 行的列数与表头不符")
        count += 1
        if observed is not None:
            sample = observed.begin_row(row)
            if sample is None:
                observed = None  # A missing or ambiguous ID invalidates all metric proofs.
        for index, cell in enumerate(row):
            values = columns[index]
            cell = cell.strip()
            if values is None or cell.lower() in MISSING:
                continue
            try:
                number = float(cell)
            except ValueError:
                columns[index] = None
                continue
            if math.isfinite(number):
                values.append(number)
                if observed is not None:
                    observed.record(index, sample, cell, number)
            else:
                columns[index] = None
    if not any(columns):
        raise ValueError("没有可汇总的数值列")
    lines = [f"metrics.csv · {count} 行数据"]
    for index, (name, values) in enumerate(zip(names, columns)):
        if index == id_column:
            continue
        if values:
            lines.append(f"{name}: n={len(values)}, mean={mean(values):.12g}, "
                         f"min={min(values):.12g}, max={max(values):.12g}")
        else:
            lines.append(f"{name}: 跳过（文本、非有限值或全为空值）")
    summary = "\n".join(lines)
    print(summary)
    if capture_fd is not None and len(summary.encode("utf-8")) <= MAX_SUMMARY:
        if version in (3, 4) and captured["issue"] is None:
            captured["observed_samples"] = observed.evidence(names, columns) if observed is not None else {}
            if version == 4:
                accuracy = observed.reported_accuracy(columns) if observed is not None else None
                captured["prediction_evidence"] = capture_predictions(captured["manifest"]["predictions_sha256"], accuracy)
        try:
            # Both the raw digest and all reported numbers derive from data,
            # independent of later changes to the CSV, manifest or stdout log.
            with os.fdopen(int(capture_fd), "w", encoding="utf-8") as capture:
                json.dump(dict(capture=captured, summary=summary),
                          capture, ensure_ascii=False)
        except (OSError, ValueError):
            pass  # The user can still read the computed statistics in the log.


if __name__ == "__main__":
    try:
        summarize()
    except (OSError, ValueError, csv.Error) as error:
        sys.exit(f"metrics.csv: {error}")
