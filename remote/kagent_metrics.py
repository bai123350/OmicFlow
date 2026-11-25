"""Summarize numeric columns of metrics.csv in a bound Linux experiment directory."""

from array import array
from contextlib import contextmanager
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


def capture_experiment(metrics):
    captured = dict(metrics_sha256=hashlib.sha256(metrics).hexdigest(),
                    manifest_sha256=None, manifest=None, issue=None)
    try:
        fd = os.open("experiment.json", os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
        with os.fdopen(fd, "rb") as source:
            before = os.fstat(fd)
            if not stat.S_ISREG(before.st_mode) or before.st_size > MAX_MANIFEST:
                raise ValueError("invalid manifest file")
            raw = source.read(MAX_MANIFEST + 1)
            if len(raw) != before.st_size or os.fstat(fd).st_mtime_ns != before.st_mtime_ns:
                raise ValueError("manifest changed during read")
        captured["manifest_sha256"] = hashlib.sha256(raw).hexdigest()
        manifest = json.loads(raw.decode("utf-8-sig"), object_pairs_hook=unique_object)
        keys = {"schema_version", "metrics_sha256", "dataset", "dataset_version", "split", "metrics"}
        if not isinstance(manifest, dict) or manifest.keys() != keys:
            raise ValueError("invalid manifest fields")
        digest = manifest["metrics_sha256"]
        if (type(manifest["schema_version"]) is not int or manifest["schema_version"] != 1
                or not isinstance(digest, str) or len(digest) != 64
                or any(c not in "0123456789abcdefABCDEF" for c in digest)
                or not all(valid_text(manifest[k]) for k in ("dataset", "dataset_version", "split"))):
            raise ValueError("invalid manifest data")
        fields = manifest["metrics"]
        if not isinstance(fields, dict) or not 1 <= len(fields) <= MAX_COLUMNS:
            raise ValueError("invalid metric definitions")
        for name, spec in fields.items():
            if (not valid_text(name, 100) or not isinstance(spec, dict)
                    or spec.keys() != {"definition", "unit", "aggregation"}
                    or not all(valid_text(v) for v in spec.values())):
                raise ValueError("invalid metric definition")
        captured["manifest"] = manifest
        if digest.lower() != captured["metrics_sha256"]:
            captured["issue"] = "metrics_digest_mismatch"
    except FileNotFoundError:
        captured["issue"] = "manifest_missing"
    except (OSError, ValueError, RecursionError):
        captured["issue"] = "manifest_invalid"
    return captured


def summarize():
    with open_metrics() as (stream, before):
        data = stream.read(MAX_BYTES + 1)
        after = os.fstat(stream.fileno())
        if len(data) != before.st_size or before.st_mtime_ns != after.st_mtime_ns:
            raise ValueError("读取期间文件已变更，请在写入完成后重试")
    capture_fd = os.environ.get("OMICFLOW_METRICS_CAPTURE_FD")
    rows = csv.reader(io.StringIO(data.decode("utf-8-sig"), newline=""), strict=True)
    names = [name.strip() for name in next(rows, [])]
    if (not 1 <= len(names) <= MAX_COLUMNS or len(set(names)) != len(names)
            or any(not name or not name.isprintable() for name in names)):
        raise ValueError("需要 1 至 64 个非空且互不重复的列名")
    # A numeric column may have missing observations. A text or non-finite
    # value excludes that column rather than biasing its aggregate.
    columns = [array("d") for _ in names]
    count = 0
    for row in rows:
        if not row:
            continue
        if len(row) != len(names):
            raise ValueError(f"第 {rows.line_num} 行的列数与表头不符")
        count += 1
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
            else:
                columns[index] = None
    if not any(columns):
        raise ValueError("没有可汇总的数值列")
    lines = [f"metrics.csv · {count} 行数据"]
    for name, values in zip(names, columns):
        if values:
            lines.append(f"{name}: n={len(values)}, mean={mean(values):.12g}, "
                         f"min={min(values):.12g}, max={max(values):.12g}")
        else:
            lines.append(f"{name}: 跳过（文本、非有限值或全为空值）")
    summary = "\n".join(lines)
    print(summary)
    if capture_fd is not None and len(summary.encode("utf-8")) <= MAX_SUMMARY:
        try:
            # Both the raw digest and all reported numbers derive from data,
            # independent of later changes to the CSV, manifest or stdout log.
            with os.fdopen(int(capture_fd), "w", encoding="utf-8") as capture:
                json.dump(dict(capture=capture_experiment(data), summary=summary),
                          capture, ensure_ascii=False)
        except (OSError, ValueError):
            pass  # The user can still read the computed statistics in the log.


if __name__ == "__main__":
    try:
        summarize()
    except (OSError, ValueError, csv.Error) as error:
        sys.exit(f"metrics.csv: {error}")
