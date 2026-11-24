"""Summarize numeric columns of metrics.csv in a bound Linux experiment directory."""

from array import array
from contextlib import contextmanager
import csv
import io
import math
import os
import stat
from statistics import mean
import sys


MAX_BYTES = 8 * 1024 * 1024
MAX_COLUMNS = 64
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


def summarize():
    with open_metrics() as (stream, before):
        data = stream.read(MAX_BYTES + 1)
        after = os.fstat(stream.fileno())
        if len(data) != before.st_size or before.st_mtime_ns != after.st_mtime_ns:
            raise ValueError("读取期间文件已变更，请在写入完成后重试")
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
    print(f"metrics.csv · {count} 行数据")
    for name, values in zip(names, columns):
        if values:
            print(f"{name}: n={len(values)}, mean={mean(values):.12g}, "
                  f"min={min(values):.12g}, max={max(values):.12g}")
        else:
            print(f"{name}: 跳过（文本、非有限值或全为空值）")


if __name__ == "__main__":
    try:
        summarize()
    except (OSError, ValueError, csv.Error) as error:
        sys.exit(f"metrics.csv: {error}")
