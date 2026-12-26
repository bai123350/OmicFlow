"""Run a registered Python or R experiment in its own directory on Linux."""
import base64
import csv
import ctypes
import fcntl
import hashlib
import io
import json
import math
import os
from pathlib import Path
import re
import shutil
import signal
import stat
import subprocess
import sys
import time
import uuid
from contextlib import ExitStack


HELPER = os.path.abspath(__file__)
RUNS = ".omicflow-runs"
DIRECTORY = os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW
READ = os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK
NEW = os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW
ARTIFACTS = {".csv", ".png", ".svg", ".pdf", ".jpg", ".jpeg", ".webp", ".tif", ".tiff"}
DATASETS = {".csv", ".tsv", ".parquet", ".arrow", ".feather", ".rds"}
CHUNK = 1024 * 1024
MAX_REPLY_BYTES = 256 * 1024


def object_pairs(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError("duplicate JSON key")
        result[key] = value
    return result


def clean_string(value, limit):
    return (isinstance(value, str) and len(value.encode()) <= limit
            and not any(ord(c) < 32 or 127 <= ord(c) <= 159 for c in value))


def path_parts(value, absolute=False):
    if not clean_string(value, 4096) or "\\" in value or value.startswith("/") != absolute:
        raise ValueError("invalid project path")
    parts = value[1:].split("/") if absolute else value.split("/")
    if any(p in ("", ".", "..") for p in parts) or (not absolute and parts[0] == RUNS):
        raise ValueError("invalid project path component")
    return parts


def check_script(path):
    path_parts(path)
    if Path(path).suffix.lower() not in (".py", ".r"):
        raise ValueError("script must be a .py or .R file")


def check_dataset(path):
    parts = path_parts(path)
    if (":" in path or path.lower() == "metrics.csv" or Path(path).suffix.lower() not in DATASETS
            or any(part.startswith(".") or len(part.encode()) > 255 for part in parts)):
        raise ValueError("invalid registered dataset path")


def digest_string(value):
    return isinstance(value, str) and re.fullmatch(r"[0-9a-f]{64}", value)


def file_map(values, locked=False):
    if not isinstance(values, dict) or len(values) > 64:
        raise ValueError("invalid file map")
    for alias, item in values.items():
        if (not alias or not clean_string(alias, 80) or not alias[0].isalnum()
                or not all(c.isalnum() or c in "_-." for c in alias)):
            raise ValueError("invalid file alias")
        if locked:
            if (not isinstance(item, dict) or set(item) != {"path", "sha256"}
                    or not digest_string(item["sha256"])):
                raise ValueError("invalid companion lock")
            item = item["path"]
        path_parts(item)


def isolated_env():
    return {"PATH": "/usr/bin:/bin", "LC_ALL": "C.UTF-8", "TZ": "UTC", "OMP_NUM_THREADS": "1",
            "OPENBLAS_NUM_THREADS": "1", "MKL_NUM_THREADS": "1"}


def isolated_python():
    return [sys.executable, "-I", "-S", "-B", "-u", "-X",
            "pycache_prefix=" + str(Path.cwd() / (".no-cache-" + uuid.uuid4().hex))]


def measure_environment(deadline):
    deadline_check(deadline)
    probe = Path(HELPER).with_name("kagent_environment.py")
    try:
        reply = subprocess.run([*isolated_python(), str(probe)], stdin=subprocess.DEVNULL,
                               capture_output=True, env=isolated_env(), timeout=max(0.01, deadline - time.monotonic()))
    except subprocess.TimeoutExpired as error:
        raise TimeoutError("environment verification timed out") from error
    if reply.returncode:
        raise ValueError("cannot measure environment; install kagent_environment.py alongside the worker")
    manifest = json.loads(reply.stdout, object_pairs_hook=object_pairs)
    body = json.dumps(manifest, sort_keys=True, ensure_ascii=False, separators=(",", ":")).encode()
    return {"manifest": manifest, "sha256": hashlib.sha256(body).hexdigest()}


def request(command, token):
    if len(token) > 120000 or not re.fullmatch(r"[a-zA-Z0-9_-]+", token):
        raise ValueError("invalid request encoding")
    raw = base64.urlsafe_b64decode(token + "=" * (-len(token) % 4))
    obj = json.loads(raw.decode("utf-8"), object_pairs_hook=object_pairs)
    fields = {"root", "script"} if command == "inspect" else {"root", "run_id", "spec"}
    if command == "lock":
        fields = {"root", "script", "inputs", "companions"}
    if command == "inspect" and isinstance(obj, dict) and "input" in obj:
        fields.add("input")
    if not isinstance(obj, dict) or set(obj) != fields:
        raise ValueError("unexpected request fields")
    path_parts(obj["root"], absolute=True)
    if command == "lock":
        check_script(obj["script"])
        file_map(obj["inputs"])
        file_map(obj["companions"])
        if not obj["script"].lower().endswith(".py") or not obj["inputs"]:
            raise ValueError("locked runs need a Python script and registered inputs")
        return obj
    if command == "inspect":
        check_script(obj["script"])
        if "input" in obj:
            path_parts(obj["input"])
        return obj
    run_id = obj["run_id"]
    if not isinstance(run_id, str) or str(uuid.UUID(run_id)) != run_id:
        raise ValueError("invalid run ID")
    spec = obj["spec"]
    required = {"script", "script_sha256", "input", "params", "timeout_seconds"}
    if (not isinstance(spec, dict) or not required.issubset(spec)
            or set(spec) - required - {"expected_input_sha256", "dataset_output", "environment_sha256", "companions", "input_check"}):
        raise ValueError("unexpected experiment fields")
    check_script(spec["script"])
    path_parts(spec["input"])
    if "input_check" in spec:
        if not spec["input"].lower().endswith((".csv", ".tsv")):
            raise ValueError("input checks require CSV or TSV")
        read_rules(spec["input_check"])
    if "environment_sha256" in spec or "companions" in spec:
        if (not digest_string(spec.get("environment_sha256")) or not spec["script"].lower().endswith(".py")
                or not digest_string(spec.get("expected_input_sha256"))):
            raise ValueError("missing environment or input lock")
        file_map(spec.get("companions"), True)
        files = [spec["input"], spec["script"], *(item["path"] for item in spec["companions"].values())]
        if len(set(files)) != len(files):
            raise ValueError("duplicate input files")
    if "dataset_output" in spec:
        check_dataset(spec["dataset_output"])
    if not isinstance(spec["script_sha256"], str) or not re.fullmatch(r"[0-9a-f]{64}", spec["script_sha256"]):
        raise ValueError("invalid script SHA-256")
    if "expected_input_sha256" in spec:
        expected = spec["expected_input_sha256"]
        if not isinstance(expected, str) or not re.fullmatch(r"[0-9a-f]{64}", expected):
            raise ValueError("invalid expected input SHA-256")
    params = spec["params"]
    if not isinstance(params, dict) or len(params) > 64 or any(
        not k or not clean_string(k, 80) or not clean_string(v, 4096) for k, v in params.items()
    ):
        raise ValueError("invalid experiment parameters")
    if type(spec["timeout_seconds"]) is not int or not 1 <= spec["timeout_seconds"] <= 86400:
        raise ValueError("timeout must be an integer between 1 and 86400 seconds")
    return obj


def directories(stack, parent, parts):
    for part in parts:
        parent = os.open(part, DIRECTORY, dir_fd=parent)
        stack.callback(os.close, parent)
    return parent


def private_directory(stack, parent, name, create):
    if create:
        try:
            os.mkdir(name, 0o700, dir_fd=parent)
            os.fsync(parent)
        except FileExistsError:
            pass
    fd = directories(stack, parent, [name])
    info = os.fstat(fd)
    if info.st_uid != os.geteuid() or info.st_mode & 0o077:
        raise ValueError("run directories must be private and owned by the current user")
    return fd


def deadline_check(deadline):
    if deadline is not None and time.monotonic() >= deadline:
        raise TimeoutError("experiment exceeded its time limit")


def snapshot(directory, relative, output=None, deadline=None, require_nonempty=False):
    """Hash the exact bytes copied, opening every ancestor relative to its pinned fd."""
    with ExitStack() as opened:
        parts = relative.split("/")
        parent = directories(opened, directory, parts[:-1])
        fd = os.open(parts[-1], READ, dir_fd=parent)
        data = opened.enter_context(os.fdopen(fd, "rb"))
        before = os.fstat(fd)
        if not stat.S_ISREG(before.st_mode):
            raise ValueError("expected a regular file")
        if require_nonempty and before.st_size == 0:
            raise ValueError(f"registered dataset is empty: {relative}")
        dest = opened.enter_context(open(output, "xb")) if output else None
        digest = hashlib.sha256()
        while True:
            deadline_check(deadline)
            block = data.read(CHUNK)
            if not block:
                break
            digest.update(block)
            if dest:
                dest.write(block)
        after = os.fstat(fd)
        if (before.st_size, before.st_mtime_ns, before.st_ctime_ns) != (
                after.st_size, after.st_mtime_ns, after.st_ctime_ns):
            raise ValueError("file changed during capture")
        if dest:
            dest.flush()
            os.fsync(dest.fileno())
        return digest.hexdigest()


def write_json(name, value):
    temporary = "." + uuid.uuid4().hex + ".tmp"
    try:
        with os.fdopen(os.open(temporary, NEW, 0o600), "w", encoding="utf-8") as stream:
            json.dump(value, stream, ensure_ascii=False, allow_nan=False)
            stream.flush()
            os.fsync(stream.fileno())
        os.replace(temporary, name)
        fd = os.open(".", DIRECTORY)
        try:
            os.fsync(fd)
        finally:
            os.close(fd)
    finally:
        try:
            os.unlink(temporary)
        except FileNotFoundError:
            pass


def read_json(name):
    with os.fdopen(os.open(name, READ), encoding="utf-8") as stream:
        if not stat.S_ISREG(os.fstat(stream.fileno()).st_mode):
            raise ValueError("invalid state file")
        return json.load(stream)


def record_stage(receipt, stage):
    # A legacy running receipt has no known start time. Never backfill its history.
    timeline = receipt.get("timeline")
    if timeline is not None:
        now = time.time_ns() // 1_000_000
        if timeline:  # The host's wall clock may have been adjusted backwards.
            now = max(now, timeline[-1]["at_ms"])
        timeline.append({"stage": stage, "at_ms": now})


def checkpoint(receipt, stage):
    record_stage(receipt, stage)
    write_json(".receipt.json", receipt)


def log_tail(name):
    try:
        with os.fdopen(os.open(name, READ), "rb") as stream:
            info = os.fstat(stream.fileno())
            if not stat.S_ISREG(info.st_mode):
                return "", None
            stream.seek(max(0, info.st_size - 4096))
            raw = stream.read(min(info.st_size, 4096))
            if len(raw) != min(info.st_size, 4096):
                return "", None  # Truncated while reading. No consistent size and tail.
            tail = raw.decode("utf-8", errors="replace").encode()[-4096:].decode("utf-8", errors="ignore")
            return tail, info.st_size
    except OSError:
        return "", None


def with_logs(receipt):
    result = dict(receipt)
    for channel in ("stdout", "stderr"):
        tail, size = log_tail(channel + ".log")
        result[channel + "_tail"] = tail
        if size is not None:
            result[channel + "_bytes"] = size
    return result


def interrupted(receipt):
    final = with_logs(dict(receipt, status="failed", error="experiment worker was interrupted"))
    checkpoint(final, "interrupted")
    return final


def wire_json(value):
    return json.dumps(value, ensure_ascii=True, allow_nan=False, separators=(",", ":"))


def read_metrics():
    # Parse only the checked, bounded copy. Its digest and parsed values refer to
    # the same bytes even if somebody later edits the run's files.
    with os.fdopen(os.open("metrics.csv", READ), "rb") as stream:
        info = os.fstat(stream.fileno())
        if not stat.S_ISREG(info.st_mode) or info.st_size > CHUNK:
            raise ValueError("metrics.csv must be a regular file no larger than 1 MiB")
        raw = stream.read(CHUNK + 1)
    if len(raw) > CHUNK:
        raise ValueError("metrics.csv exceeds 1 MiB")
    try:
        rows = list(csv.reader(io.StringIO(raw.decode("utf-8-sig"), newline=""), strict=True))
        if len(rows) != 2 or not 1 <= len(rows[0]) <= 128 or len(rows[1]) != len(rows[0]):
            raise ValueError()
        names = rows[0]
        if len(set(names)) != len(names) or any(not n.strip() or not clean_string(n, 128) for n in names):
            raise ValueError()
        metrics = {name:float(value) for name, value in zip(names, rows[1])}
        if not all(math.isfinite(x) for x in metrics.values()):
            raise ValueError()
    except (ValueError, csv.Error) as e:
        raise ValueError("metrics.csv must have a unique header and one row of finite numeric values") from e
    return metrics, [{"name":"metrics.csv", "sha256":hashlib.sha256(raw).hexdigest()}]


def check_artifact_path(path):
    # A literal backslash on Linux names a different file than a slash.
    try:
        path_parts(path)
    except ValueError:
        raise ValueError("invalid artifact path: expected a relative path of at most 4096 bytes "
                         "without backslashes or control characters") from None


def collect_outputs(deadline, dataset_output=None):
    try:
        metrics, artifacts = read_metrics()
    except FileNotFoundError:
        if dataset_output is None:
            raise
        metrics, artifacts = {}, []
    if dataset_output is not None:
        run = os.open(".", DIRECTORY)
        try:
            digest = snapshot(run, dataset_output, deadline=deadline, require_nonempty=True)
        finally:
            os.close(run)
        artifacts.append({"name":dataset_output, "sha256":digest})
    for base, dirs, files, fd in os.fwalk(".", follow_symlinks=False):
        deadline_check(deadline)
        dirs[:] = sorted(d for d in dirs if not d.startswith("."))
        for name in sorted(files):
            path = (Path(base) / name).as_posix()
            if path in ("metrics.csv", dataset_output) or name.startswith(".") or Path(name).suffix.lower() not in ARTIFACTS:
                continue
            check_artifact_path(path)
            if len(artifacts) >= 64:
                raise ValueError("too many artifacts")
            artifacts.append({"name":path, "sha256":snapshot(fd, name, deadline=deadline)})
    return metrics, artifacts


def children(pid):
    try:
        text = Path(f"/proc/{pid}/task/{pid}/children").read_text()
    except FileNotFoundError:
        return []
    return [int(s) for s in text.split()]


def stop_children(process=None):
    # Linux adopts orphaned grandchildren into this worker. This also handles a
    # normal tool that starts its own session or returns before a subprocess exits.
    while True:
        offspring = children(os.getpid())
        if not offspring:
            break
        for pid in offspring:
            try:
                os.kill(pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
        try:
            # On timeout let Popen reap its own child. waitpid(-1) would
            # consume the real signal status and leave Popen reporting zero.
            if process is not None and process.pid in offspring:
                process.wait()
            else:
                os.waitpid(-1, 0)
        except ChildProcessError:
            break


def become_subreaper():
    # PR_SET_CHILD_SUBREAPER: descendants whose parent exits are reparented here.
    prctl = ctypes.CDLL(None, use_errno=True).prctl
    if prctl(36, 1, 0, 0, 0) != 0:
        raise OSError("could not supervise experiment descendants")
    return prctl


def read_rules(raw):
    # The compact JSON string is part of the immutable run specification.
    if not isinstance(raw, str) or len(raw.encode()) > 8192:
        raise ValueError("invalid preflight specification")
    obj = json.loads(raw, object_pairs_hook=object_pairs)
    if (not isinstance(obj, dict) or set(obj) != {"version", "rules"}
            or type(obj["version"]) is not int or not 1 <= obj["version"] <= 2147483647
            or not isinstance(obj["rules"], list) or not 1 <= len(obj["rules"]) <= 16):
        raise ValueError("invalid preflight version or rule count")
    names = set()
    for rule in obj["rules"]:
        if (not isinstance(rule, dict)
                or set(rule) != {"name", "kind", "unit", "min", "max", "missing_pct", "unique", "outliers", "severity"}
                or not clean_string(rule["name"], 128) or not rule["name"].strip()
                or rule["name"] != rule["name"].strip() or rule["name"] in names
                or not clean_string(rule["unit"], 48) or rule["unit"] != rule["unit"].strip()
                or rule["kind"] not in ("text", "integer", "number")
                or rule["severity"] not in ("block", "warn")
                or type(rule["missing_pct"]) is not int or not 0 <= rule["missing_pct"] <= 100
                or type(rule["unique"]) is not bool or type(rule["outliers"]) is not bool):
            raise ValueError("invalid input column rule")
        names.add(rule["name"])
        numeric = rule["kind"] != "text"
        for limit in (rule["min"], rule["max"]):
            if not clean_string(limit, 48) or (limit and (not numeric or not math.isfinite(float(limit)))):
                raise ValueError("invalid input range")
        if ((rule["outliers"] and not numeric) or (rule["min"] and rule["max"]
                and float(rule["min"]) > float(rule["max"]))):
            raise ValueError("invalid numeric rule")
    return obj


def check_inputs(path, raw, digest, deadline):
    config = read_rules(raw)
    rules = config["rules"]
    # Bound per-column state before reading a data file. Keep at most one
    # location for each category, but count every violating observation.
    if path.stat().st_size > 32 * 1024 * 1024:
        raise ValueError("input preflight exceeds 32 MiB")
    issues = {}

    def add(slot, code, row):
        issue = issues.setdefault((slot, code), {"rule": slot, "code": code, "first_row": row, "count": 0})
        issue["first_row"] = min(row, issue["first_row"])
        issue["count"] += 1

    delimiter = "\t" if path.suffix.lower() == ".tsv" else ","
    seen = [set() for _ in rules]
    values = [[] for _ in rules]
    total = 0
    with path.open("r", encoding="utf-8-sig", newline="") as data:
        reader = csv.reader(data, delimiter=delimiter, strict=True)
        headers = next(reader, [])
        if not headers or any(not label.strip() for label in headers) or len(headers) != len(set(headers)):
            raise ValueError("missing or duplicate input header")
        indexes = {}
        for slot, rule in enumerate(rules):
            label = rule["name"] + (f' [{rule["unit"]}]' if rule["unit"] else "")
            if label in headers:
                indexes[slot] = headers.index(label)
            else:
                unit_mismatch = rule["unit"] and any(h.split(" [")[0] == rule["name"] for h in headers)
                add(slot, "unit" if unit_mismatch else "column", 1)
        for total, row in enumerate(reader, 1):
            deadline_check(deadline)
            if total * len(rules) > 1000000:
                raise ValueError("preflight exceeds one million cells")
            if len(row) != len(headers) or any("\0" in cell for cell in row):
                raise ValueError("invalid input row structure")
            for slot, index in indexes.items():
                rule = rules[slot]
                cell = row[index].strip()
                if not cell:
                    add(slot, "missing", total + 1)
                    continue
                if rule["unique"]:
                    if cell in seen[slot]:
                        add(slot, "duplicate", total + 1)
                    seen[slot].add(cell)
                if rule["kind"] == "text":
                    continue
                try:
                    if (rule["kind"] == "integer" and not re.fullmatch(r"[+-]?[0-9]+", cell)) or "_" in cell:
                        raise ValueError
                    number = float(cell)
                    if not math.isfinite(number):
                        raise ValueError
                except (ValueError, OverflowError):
                    add(slot, "type", total + 1)
                    continue
                if ((rule["min"] and number < float(rule["min"])) or
                        (rule["max"] and number > float(rule["max"]))):
                    add(slot, "range", total + 1)
                if rule["outliers"]:
                    values[slot].append((number, total + 1))
    if not total:
        raise ValueError("no input rows")
    for slot, series in enumerate(values):
        deadline_check(deadline)
        missing = issues.get((slot, "missing"))
        if missing and missing["count"] * 100 <= rules[slot]["missing_pct"] * total:
            missing["code"] = "allowed_missing"
        if len(series) >= 4:
            series.sort()
            # Linear interpolation at (N - 1) * p for the two quartiles.
            def quantile(p):
                pos = (len(series) - 1) * p
                idx = int(pos)
                part = pos - idx
                return series[idx][0] * (1 - part) + series[idx + 1][0] * part
            q1, q3 = quantile(.25), quantile(.75)
            margin = 1.5 * (q3 - q1)
            for value, row in series:
                if value < q1 - margin or value > q3 + margin:
                    add(slot, "outlier", row)
    return {"version": config["version"], "rules_sha256": hashlib.sha256(raw.encode()).hexdigest(),
            "input_sha256": digest, "rows": total, "issues": list(issues.values()),
            "blocked": any(rules[item["rule"]]["severity"] == "block" and item["code"] != "allowed_missing"
                           for item in issues.values())}


def execute(root, spec, receipt, deadline):
    os.mkdir(".inputs", 0o700)
    py = Path(spec["script"]).suffix.lower() == ".py"
    entry = Path(".inputs") / ("program.py" if py else "program.R")
    input_dir = Path(".inputs/input")
    input_dir.mkdir(mode=0o700)
    inputs = input_dir / Path(spec["input"]).name
    receipt["script_sha256"] = snapshot(root, spec["script"], entry, deadline)
    if receipt["script_sha256"] != spec["script_sha256"]:
        raise ValueError("registered script SHA-256 no longer matches")
    checkpoint(receipt, "script_verified")
    receipt["input_sha256"] = snapshot(root, spec["input"], inputs, deadline)
    if "expected_input_sha256" in spec and receipt["input_sha256"] != spec["expected_input_sha256"]:
        raise ValueError("input SHA-256 differs from the baseline; script was not started")
    entry.chmod(0o400)
    inputs.chmod(0o400)
    write_json("params.json", spec["params"])
    os.chmod("params.json", 0o400)
    locked = "environment_sha256" in spec
    copies = {}
    if locked:
        receipt["companions"] = copies
        for key, item in sorted(spec["companions"].items()):
            source = item["path"]
            destination = Path(".inputs/files") / key / Path(source).name
            destination.parent.mkdir(parents=True, mode=0o700)
            measured = snapshot(root, source, destination, deadline)
            copies[key] = {"path": str(destination), "sha256": measured}
            if measured != item["sha256"]:
                raise ValueError(f"companion SHA-256 mismatch: {key}; script was not started")
            destination.chmod(0o400)
        write_json(".inputs/files.json", copies)
        os.chmod(".inputs/files.json", 0o400)
        receipt["environment"] = measure_environment(deadline)
        write_json(".inputs/environment.json", receipt["environment"])
        os.chmod(".inputs/environment.json", 0o400)
        if receipt["environment"]["sha256"] != spec["environment_sha256"]:
            raise ValueError("environment SHA-256 mismatch; script was not started")
    if "input_check" in spec:
        try:
            report = check_inputs(inputs, spec["input_check"], receipt["input_sha256"], deadline)
        except (UnicodeError, csv.Error):
            raise ValueError("preflight requires well-formed UTF-8 CSV or TSV") from None
        receipt["input_check"] = report
        if report["blocked"]:
            raise ValueError("input check blocked execution; script was not started")
        deadline_check(deadline)
    checkpoint(receipt, "input_verified")
    binary = sys.executable if py else shutil.which("Rscript")
    if not binary:
        raise ValueError("Rscript was not found on the node")
    command = isolated_python() if locked else ([binary, "-u"] if py else [binary])
    command.extend(str(path.absolute()) for path in (entry, inputs, Path("params.json")))
    prctl = become_subreaper()
    owner = os.getpid()

    def bind_to_worker():
        # PR_SET_PDEATHSIG: close the launch window if the supervisor crashes.
        if prctl(1, signal.SIGKILL, 0, 0, 0) != 0 or os.getppid() != owner:
            os._exit(125)

    with open("stdout.log", "xb") as out, open("stderr.log", "xb") as err:
        deadline_check(deadline)
        process = subprocess.Popen(command, stdin=subprocess.DEVNULL,
                                   env=isolated_env() if locked else None,
                                   stdout=out, stderr=err, start_new_session=True, preexec_fn=bind_to_worker)
        try:
            checkpoint(receipt, "process_started")
            try:
                process.wait(timeout=max(0, deadline - time.monotonic()))
            except subprocess.TimeoutExpired as e:
                raise TimeoutError("experiment exceeded its time limit") from e
        finally:
            stop_children(process)
            code = process.wait()
            if "timeline" in receipt:
                receipt["exit_code"] = code
            checkpoint(receipt, "process_exited")
    if code:
        raise ValueError(f"registered script exited with code {code}")
    checkpoint(receipt, "collecting_outputs")
    metrics, artifacts = collect_outputs(deadline, spec.get("dataset_output"))
    if locked:
        if measure_environment(deadline) != receipt["environment"]:
            raise ValueError("environment changed during the run")
        # Reject even a successful program if it modified the recorded inputs.
        directory = os.open(".", DIRECTORY)
        try:
            frozen = [(str(entry), spec["script_sha256"]), (str(inputs), spec["expected_input_sha256"])]
            frozen.extend((item["path"], item["sha256"]) for item in copies.values())
            if any(snapshot(directory, path, deadline=deadline) != digest for path, digest in frozen):
                raise ValueError("script or inputs changed during the run")
            if (read_json(".inputs/files.json") != copies or read_json("params.json") != spec["params"]
                    or read_json(".inputs/environment.json") != receipt["environment"]):
                raise ValueError("manifest or parameters changed during the run")
        finally:
            os.close(directory)
    if "comparison_version" in metrics:
        if not locked or "samples" not in copies:
            raise ValueError("comparison requires locked samples")
        from kagent_comparison import verify
        comparison = verify(inputs, Path(copies["samples"]["path"]), metrics)
        hashes = {item["name"]: item["sha256"] for item in artifacts}
        if (comparison["matrix_sha256"] != receipt["input_sha256"]
                or comparison["samples_sha256"] != copies["samples"]["sha256"]
                or comparison["table_sha256"] != hashes.get("effects.csv")):
            raise ValueError("independent reader used different files")
        deadline_check(deadline)
        receipt["comparison"] = comparison
    receipt["metrics"], receipt["artifacts"] = metrics, artifacts


def worker(root, lease):
    # Holding the inherited flock until exit fences duplicate starts and lets
    # future clients distinguish a dead worker from a temporary SSH disconnect.
    receipt = read_json(".receipt.json")
    spec = read_json(".request.json")["spec"]
    try:
        execute(root, spec, receipt, time.monotonic() + spec["timeout_seconds"])
        receipt["status"] = "succeeded"
    except Exception as e:
        receipt["status"] = "timed_out" if isinstance(e, TimeoutError) else "failed"
        receipt["error"] = str(e)[:512] or type(e).__name__
    final = with_logs(receipt)
    record_stage(final, final["status"])
    # Match the SSH client's byte limit, including the trailing stdout newline.
    # JSON escapes can make Unicode file names much longer than their paths on disk.
    if len(wire_json(final)) + 1 > MAX_REPLY_BYTES:
        final.pop("comparison", None)
        final.update(status="failed", metrics={}, artifacts=[],
                     error="experiment results exceed the 256 KiB SSH receipt limit; see the run directory")
        if final.get("timeline"):
            final["timeline"][-1]["stage"] = "failed"
    write_json(".receipt.json", final)
    os.close(lease)


def guard_worker(root, lease, lock=None, ready=None):
    # If the worker itself is killed, its script's descendants can outlive both
    # their original parent and their process group. An independent subreaper
    # holds the same run lease and collects them before sealing a failed receipt.
    become_subreaper()
    pid = os.fork()
    if pid == 0:
        if lock is not None:
            # A durable first receipt means a worker claimed this ID. Before
            # this point a fresh start may finish the reserved request.
            obj = read_json(".request.json")
            checkpoint({"run_id":obj["run_id"], "status":"running", "run_dir":os.getcwd(), "timeline":[],
                        "metrics":{}, "artifacts":[], "stdout_tail":"", "stderr_tail":""}, "claimed")
            os.close(lock)
            try:
                os.write(ready, b"1")
            except BrokenPipeError:
                pass  # The submitting SSH client may already have exited.
            finally:
                os.close(ready)
        worker(root, lease)
        return
    if lock is not None:
        os.close(lock)
        os.close(ready)
    os.waitpid(pid, 0)
    stop_children()
    try:
        receipt = read_json(".receipt.json")
    except FileNotFoundError:
        return  # The worker exited before claiming the request.
    if receipt["status"] == "running":
        interrupted(receipt)


def start_or_status(command, obj, root, stack):
    create = command == "start"
    missing = {"run_id": obj["run_id"], "missing": True}
    try:
        runs = private_directory(stack, root, RUNS, create)
        job = private_directory(stack, runs, obj["run_id"], create)
    except FileNotFoundError:
        if command == "lookup":
            return missing
        raise
    os.fchdir(job)
    lock = os.open(".start.lock", os.O_RDWR | os.O_CREAT | os.O_NOFOLLOW, 0o600)
    stack.callback(os.close, lock)
    fcntl.flock(lock, fcntl.LOCK_EX)
    lease = os.open(".worker.lock", os.O_RDWR | os.O_CREAT | os.O_NOFOLLOW, 0o600)
    stack.callback(os.close, lease)
    try:
        prior = read_json(".request.json")
    except FileNotFoundError:
        prior = None
    if prior is not None:
        if prior != obj:
            raise ValueError("run ID already belongs to a different specification")
        try:
            receipt = read_json(".receipt.json")
        except FileNotFoundError:
            receipt = None
        if receipt is not None:
            if receipt["status"] == "running":
                try:
                    fcntl.flock(lease, fcntl.LOCK_EX | fcntl.LOCK_NB)
                except BlockingIOError:
                    return with_logs(receipt)
                # The worker might have written its final receipt between our
                # first read and taking its lock. Always reread under the lease.
                receipt = read_json(".receipt.json")
                if receipt["status"] == "running":
                    return interrupted(receipt)
            if receipt["status"] == "succeeded":
                # Older workers persisted names the desktop cannot accept.
                # Preserve the original receipt and files, and never launch again.
                try:
                    for artifact in receipt["artifacts"]:
                        check_artifact_path(artifact["name"])
                except ValueError as error:
                    if receipt.get("timeline"):
                        receipt["timeline"][-1]["stage"] = "failed"
                    return dict(receipt, status="failed", metrics={}, artifacts=[], error=str(error))
            return receipt
    if command == "lookup":
        return missing
    if not create:
        raise ValueError("no run receipt exists")
    if prior is None:
        write_json(".request.json", obj)
    fcntl.flock(lease, fcntl.LOCK_EX)
    # The child retains the launch lock even if this client disconnects inside
    # Popen. A retry can see an absent receipt only after that handoff ends.
    read_end, write_end = os.pipe()
    with os.fdopen(read_end, "rb") as ready:
        try:
            subprocess.Popen([sys.executable, "-B", HELPER, "_worker", str(root), str(lease),
                              str(lock), str(write_end)], pass_fds=(root, lease, lock, write_end),
                             stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                             stderr=subprocess.DEVNULL, start_new_session=True)
        finally:
            os.close(write_end)
        if not ready.read(1):
            raise ValueError("worker did not acknowledge the run; retry the same run ID")
    receipt = read_json(".receipt.json")
    return with_logs(receipt) if receipt["status"] == "running" else receipt


def main(args):
    if len(args) in (3, 5) and args[0] == "_worker":
        # The older local launch form already persisted the first receipt.
        guard_worker(*map(int, args[1:]))
        return
    if len(args) != 2 or args[0] not in ("inspect", "lock", "start", "status", "lookup"):
        raise ValueError("expected inspect, lock, start, status or lookup and one encoded request")
    command, token = args
    obj = request(command, token)
    os.umask(0o077)
    with ExitStack() as stack:
        base = os.open("/", DIRECTORY)
        stack.callback(os.close, base)
        root = directories(stack, base, path_parts(obj["root"], absolute=True))
        if command == "lock":
            deadline = time.monotonic() + 290
            result = {"script_sha256": snapshot(root, obj["script"], deadline=deadline),
                      "environment": measure_environment(deadline),
                      "inputs": {k: snapshot(root, v, deadline=deadline, require_nonempty=True)
                                 for k, v in obj["inputs"].items()},
                      "companions": {k: snapshot(root, v, deadline=deadline, require_nonempty=True)
                                     for k, v in obj["companions"].items()}}
        elif command == "inspect":
            result = {"script_sha256": snapshot(root, obj["script"])}
            if "input" in obj:
                result["input_sha256"] = snapshot(root, obj["input"])
        else:
            result = start_or_status(command, obj, root, stack)
    print(wire_json(result))


if __name__ == "__main__":
    try:
        main(sys.argv[1:])
    except (OSError, ValueError, TypeError, RecursionError) as exc:
        print(str(exc)[:512], file=sys.stderr)
        sys.exit(1)
