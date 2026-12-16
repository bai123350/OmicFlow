"""Registered unpaired descriptive comparison. The first feature is prespecified."""
import csv
import json
import math
import statistics
import sys
from collections import Counter
from pathlib import Path


def table(path):
    if Path(path).stat().st_size > 4 * 1024 * 1024:
        raise ValueError("CSV exceeds 4 MiB")
    with open(path, encoding="utf-8-sig", newline="") as source:
        rows = list(csv.reader(source, strict=True))
    if not rows or any(len(row) != len(rows[0]) or
                       any(not x.strip() or x != x.strip() or not x.isprintable() for x in row)
                       for row in rows):
        raise ValueError("missing, malformed or non-printable fields")
    if len(set(rows[0])) != len(rows[0]):
        raise ValueError("ambiguous column")
    return rows[0], rows[1:]


def main(matrix, params):
    if json.loads(Path(params).read_text(encoding="utf-8")) != {}:
        raise ValueError("this method has no tunable parameters")
    manifest = json.loads(Path(".inputs/files.json").read_text(encoding="utf-8"))
    labels, sample_rows = table(manifest["samples"]["path"])
    if not {"sample_id","subject_id","group","batch","unit"}.issubset(labels):
        raise ValueError("incomplete sample table")
    samples = [dict(zip(labels, row)) for row in sample_rows]
    ids = {s["sample_id"]:s for s in samples}
    if (not 4 <= len(ids) <= 4096 or len(ids) != len(samples)
            or len({s["subject_id"] for s in samples}) != len(samples)
            or len({s["unit"] for s in samples}) != 1):
        raise ValueError("expected one sample per independent subject and a single unit")
    header, rows = table(matrix)
    if (not header or header[0] != "feature_id" or set(header[1:]) != set(ids)
            or not 1 <= len(rows) <= 16 or len({r[0] for r in rows}) != len(rows)):
        raise ValueError("expected 1 to 16 distinct features and exact sample coverage")
    groups = sorted({s["group"] for s in samples})
    if len(groups) != 2:
        raise ValueError("two groups required")
    columns = [[i for i,k in enumerate(header[1:],1) if ids[k]["group"] == g] for g in groups]
    n, m = map(len, columns)
    left, right = [Counter(ids[header[i]]["batch"] for i in subset) for subset in columns]
    if min(n,m) < 2 or any(left[k]*m != right[k]*n for k in left.keys() | right.keys()):
        raise ValueError("insufficient independent units or unequal batch distributions")
    result = []
    for row in rows:
        if not row[0][0].isalnum() or len(row[0]) > 128:
            raise ValueError("invalid feature name")
        a,b = [[float(row[i]) for i in subset] for subset in columns]
        if not all(math.isfinite(x) for x in a+b):
            raise ValueError("missing or non-finite value")
        means = [statistics.mean(v) for v in (a,b)]
        se = math.sqrt(statistics.variance(a)/n + statistics.variance(b)/m)
        result.append([row[0], *means, means[1]-means[0], se])
    with open("effects.csv","x",encoding="utf-8",newline="") as output:
        writer = csv.writer(output)
        writer.writerow(["feature_id","mean_a","mean_b","effect","se"])
        writer.writerows(result)
    with open("metrics.csv","x",encoding="utf-8",newline="") as output:
        writer = csv.writer(output)
        writer.writerow(["comparison_version","features","n_a","n_b","effect","se"])
        writer.writerow([1,len(result),n,m,*result[0][-2:]])
    print(f"Compared {len(result)} features, second group minus first, n={n}/{m}. No significance tests.")


if __name__ == "__main__":
    main(*sys.argv[1:])
