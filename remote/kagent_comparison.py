"""Independent reader for the registered group comparison (version 1)."""
import csv
import hashlib
import io
import math
import os
import stat


def require(ok):
    if not ok:
        raise ValueError("group comparison failed independent verification")


def load(path):
    with os.fdopen(os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK), "rb") as stream:
        require(stat.S_ISREG(os.fstat(stream.fileno()).st_mode))
        data = stream.read(4194305)
    require(len(data) <= 4194304)
    rows = csv.reader(io.StringIO(data.decode("utf-8-sig"),newline=""),strict=True)
    header = next(rows, [])
    require(header and len(header) == len(set(header)))
    records = []
    for fields in rows:
        require(len(fields) == len(header) and all(
            f and f.isprintable() and f == f.strip() for f in fields))
        records.append(fields)
        require(len(records) <= 4096)
    return header, records, hashlib.sha256(data).hexdigest()


def close(x, y):
    return math.isfinite(x) and math.isfinite(y) and math.isclose(x, y, rel_tol=1e-9, abs_tol=1e-10)


def verify(matrix_path, samples_path, metrics):
    """Recompute all means, differences and standard errors from immutable inputs."""
    fields, samples, samples_hash = load(samples_path)
    columns, matrix, matrix_hash = load(matrix_path)
    output, effects, effects_hash = load("effects.csv")
    require(output == ["feature_id","mean_a","mean_b","effect","se"])
    require(set(fields) >= {"sample_id","subject_id","group","batch","unit"})
    require(columns[0] == "feature_id" and len(columns) == 1+len(samples))
    require(1 <= len(matrix) == len(effects) <= 16)
    require(len({row[0] for row in matrix}) == len(matrix))
    labels = [dict(zip(fields,row)) for row in samples]
    require(len({r["subject_id"] for r in labels}) == len(samples))
    require({r["sample_id"] for r in labels} == set(columns[1:]))
    groups = sorted({r["group"] for r in labels})
    units = {r["unit"] for r in labels}
    require(len(groups)==2 and len(units)==1 and all(len(x)<=128 for x in groups+list(units)))
    buckets = [[r for r in labels if r["group"]==group] for group in groups]
    sizes = list(map(len,buckets))
    require(min(sizes)>=2)
    batches = {}
    for i,bucket in enumerate(buckets):
        for r in bucket:
            batches.setdefault(r["batch"], [0,0])[i] += 1
    require(all(a*sizes[1]==b*sizes[0] for a,b in batches.values()))
    points = []
    for line,(row,out) in enumerate(zip(matrix,effects),2):
        require(row[0] == out[0] and row[0][0].isalnum() and len(row[0])<=128)
        by_id = dict(zip(columns[1:], map(float,row[1:])))
        means, variances = [], []
        for bucket in buckets:
            values = [by_id[r["sample_id"]] for r in bucket]
            mean = math.fsum(values)/len(values)
            means.append(mean)
            variances.append(math.fsum((x-mean)**2 for x in values)/(len(values)-1))
        diff = means[1]-means[0]
        se = math.sqrt(sum(v/n for v,n in zip(variances,sizes)))
        require(all(close(x,float(y)) for x,y in zip([*means,diff,se],out[1:])))
        points.append(dict(row=line, feature=row[0], means=means, variances=variances,
                           effect=diff, se=se))
    expected = dict(comparison_version=1, features=len(points), n_a=sizes[0], n_b=sizes[1],
                    effect=points[0]["effect"], se=points[0]["se"])
    require(set(metrics)==set(expected) and all(close(metrics[k],v) for k,v in expected.items()))
    return dict(version=1, groups=groups, unit=units.pop(), sizes=sizes, batches=len(batches),
                matrix_sha256=matrix_hash, samples_sha256=samples_hash, table_sha256=effects_hash,
                points=points)
