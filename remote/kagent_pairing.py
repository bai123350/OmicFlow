"""Read two pre-existing prediction versions on this host; emit aggregates only."""
import base64
import csv
import hashlib
import io
import json
import os
import stat
import sys

MAX_BYTES = 8 * 1024 * 1024


class Changed(ValueError):
    pass


class Undeclared(ValueError):
    pass


def read_version(root, digest):
    pieces = root.split("/")
    if pieces[0] or len(pieces) < 2 or any(p in ("", ".", "..") for p in pieces[1:]):
        raise ValueError
    flags = os.O_DIRECTORY | os.O_NOFOLLOW | os.O_RDONLY
    directory = os.open("/", flags)
    try:
        for part in pieces[1:]:
            child = os.open(part, flags, dir_fd=directory)
            os.close(directory)
            directory = child
        fd = os.open("predictions.csv", os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK,
                     dir_fd=directory)
    finally:
        os.close(directory)
    with os.fdopen(fd, "rb") as stream:
        before = os.fstat(fd)
        if not stat.S_ISREG(before.st_mode) or before.st_size > MAX_BYTES:
            raise ValueError
        raw = stream.read(MAX_BYTES + 1)
        after = os.fstat(fd)
        if (len(raw) != before.st_size or before.st_mtime_ns != after.st_mtime_ns
                or before.st_ctime_ns != after.st_ctime_ns or hashlib.sha256(raw).hexdigest() != digest):
            raise Changed
        return raw


def parse(raw, labels):
    rows = csv.reader(io.StringIO(raw.decode("utf-8-sig"), newline=""), strict=True)
    if next(rows, None) != ["sample_id", "y_true", "y_pred"]:
        raise ValueError
    records = {}
    for row in rows:
        if len(records) >= 100_000 or len(row) != 3 or not all(
                0 < len(s) <= 256 and s.strip() == s and s.isprintable() for s in row):
            raise ValueError
        sample, actual, prediction = row
        if sample in records:
            raise ValueError
        if actual not in labels or prediction not in labels:
            raise Undeclared
        records[sample] = (actual, actual == prediction)
    if not records:
        raise ValueError
    return records


def audit(packet):
    try:
        labels = set(packet["labels"])
        if not 2 <= len(labels) <= 256 or len(labels) != len(packet["labels"]):
            raise ValueError
        a, b = (parse(read_version(root, sha), labels)
                for root, sha in zip(packet["roots"], packet["hashes"]))
        common = a.keys() & b.keys()
        conflicts = sum(a[key][0] != b[key][0] for key in common)
        reply = dict(hashes=packet["hashes"], coverage=len(common), conflicts=conflicts)
        if len(common) == len(a) == len(b) and not conflicts:
            counts = [0] * 4
            for key in common:
                counts[2 * (not a[key][1]) + (not b[key][1])] += 1
            reply["counts"] = counts
        return reply
    except Changed:
        return {"issue": "changed"}
    except Undeclared:
        return {"issue": "encoding"}
    except OSError:
        return {"issue": "missing"}
    except (csv.Error, KeyError, TypeError, ValueError, AttributeError):
        return {"issue": "invalid"}


if __name__ == "__main__":
    try:
        if len(sys.argv) != 3 or sys.argv[1] != "paired" or len(sys.argv[2]) > 24000:
            raise ValueError
        print(json.dumps(audit(json.loads(base64.urlsafe_b64decode(sys.argv[2] + "===")))))
    except (ValueError, RecursionError):
        print('{"issue":"invalid"}')
