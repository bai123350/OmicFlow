"""Two isolated WSL test nodes. B pauses in a fixture workload so a live cancel is reproducible."""
import base64
import hashlib
import json
import os
from pathlib import Path
import re
import shlex
import shutil
import subprocess
import sys

mode, fixture_path = sys.argv[1:3]
fixture = Path(fixture_path).resolve(strict=True)
assert re.fullmatch(r"omicflow-smoke-[0-9a-f]{32}", fixture.name)
root = Path("/tmp") / fixture.name
aliases = ("smoke-a", "smoke-b")
samples = ("stage6-private-42", "stage6-private-α", "stage6-private-猫")


def write_membership(work, host, manifest, changed=False):
    identifiers = list(samples)
    if changed:
        identifiers[1] = "stage6-private-β"
    rows = [f"{sample},held-out test\n" for sample in identifiers] + ["stage6-private-train,train\n"]
    if host == "smoke-b":
        rows.reverse()
    raw = ("sample_id,split\n" + "".join(rows)).encode("utf-8")
    (work / "split.csv").write_bytes(raw)
    manifest.update(schema_version=2, split_file_sha256=hashlib.sha256(raw).hexdigest())


def write_observations(work, host, manifest, changed=False, binary_accuracy=False):
    identifiers = list(samples)
    if changed:
        identifiers[1] = "stage6-private-β"
    if binary_accuracy:
        values = ("1,0.6", "0,0.7", "1,0.8")
    else:
        values = ("0.7,0.6", "0.8,0.7", "0.9,0.8") if host == "smoke-a" else ("0.8,0.7", "0.9,0.8", "1.0,0.9")
    rows = [f"{sample},{metrics}\n" for sample, metrics in zip(identifiers, values)]
    if host == "smoke-b":
        rows.reverse()
    raw = ("sample_id,accuracy,F1\n" + "".join(rows)).encode("utf-8")
    (work / "metrics.csv").write_bytes(raw)
    manifest.update(schema_version=3, metrics_sha256=hashlib.sha256(raw).hexdigest())
    manifest["metrics"]["accuracy"]["aggregation"] = "per sample"


def write_predictions(work, manifest, changed=False):
    cat, dog = "stage8-private-label-猫", "stage8-private-label-犬"
    truth = (cat, dog, dog)
    predicted = (dog, dog, dog) if changed else (cat, cat, dog)
    rows = [f"{sample},{label},{prediction}\n" for sample, label, prediction in zip(samples, truth, predicted)]
    # Independently order the prediction file so the verifier must match by ID.
    raw = ("sample_id,y_true,y_pred\n" + rows[2] + rows[0] + rows[1]).encode("utf-8")
    (work / "predictions.csv").write_bytes(raw)
    manifest.update(schema_version=4, predictions_sha256=hashlib.sha256(raw).hexdigest())


def configure(helpers, mode):
    root.mkdir(mode=0o700)
    for host in aliases:
        data = root / host
        work = data / "experiment"
        work.mkdir(parents=True)
        csv = work / "metrics.csv"
        csv.write_text("accuracy,F1\n0.7,0.6\n0.9,0.8\n")
        helper_dir = data / "remote"
        shutil.copytree(helpers, helper_dir)
        if mode != "setup":
            if host == "smoke-b":
                csv.write_text("accuracy,F1\n0.8,0.7\n1.0,0.9\n")
            manifest = {
                "schema_version": 1,
                "metrics_sha256": hashlib.sha256(csv.read_bytes()).hexdigest(),
                "dataset": "graph-bench",
                "dataset_version": "v2",
                "split": "held-out test",
                "metrics": {"accuracy": {"definition": "correct predictions / total", "unit": "fraction", "aggregation": "per run"}},
            }
            if mode in ("setup-split", "setup-observations", "setup-predictions"):
                write_membership(work, host, manifest)
            if mode in ("setup-observations", "setup-predictions"):
                write_observations(work, host, manifest, binary_accuracy=mode == "setup-predictions")
            if mode == "setup-predictions":
                write_predictions(work, manifest)
            if mode == "setup-variants":
                manifest["seed"] = 42
                for name, seed, contents in [
                    ("variant", 7, "accuracy,F1\n0.7,0.6\n0.8,0.7\n"),
                    ("failed", 8, "accuracy\nmissing\n" if host == "smoke-b" else "accuracy\n0.6\n"),
                ]:
                    directory = data / name
                    directory.mkdir()
                    results = contents.encode()
                    (directory / "metrics.csv").write_bytes(results)
                    (directory / "experiment.json").write_text(json.dumps(
                        dict(manifest, seed=seed, metrics_sha256=hashlib.sha256(results).hexdigest())))
            (work / "experiment.json").write_text(json.dumps(manifest))
        elif host == "smoke-b":
            (helper_dir / "kagent_metrics.py").rename(helper_dir / "fixture_metrics.py")
            (helper_dir / "kagent_metrics.py").write_text(
                "import runpy, sys, time\nfrom pathlib import Path\n"
                "impl = Path(__file__).with_name('fixture_metrics.py')\n"
                "open_metrics = runpy.run_path(str(impl))['open_metrics']\n"
                "if __name__ == '__main__':\n"
                "    print('WARNING phase4 controlled observation', file=sys.stderr, flush=True)\n"
                "    time.sleep(150)\n"
                "    runpy.run_path(str(impl), run_name='__main__')\n"
            )


def transport(host):
    assert host in aliases
    online = (fixture / (host + ".online")).exists()
    data = root / host
    env = dict(os.environ, TMUX_TMPDIR=str(data), KAGENT_STATE_DIR=str(data / "jobs"))
    env.pop("TMUX", None)
    text = sys.stdin.read()
    if text.startswith("export LC_ALL="):
        if not online:
            sys.exit("test node offline")
        # Match only the read-only probe embedded in the checked-out desktop.
        repo = Path(__file__).resolve().parents[4]
        source = (repo / "crates/kagent-core/src/resources.rs").read_text().split(
            "pub const LINUX_PROC_PROBE: &str = concat!(")[1].split("\n);")[0]
        probe = "".join(json.loads(line.strip().removesuffix(",")) for line in source.splitlines() if line.strip())
        assert text == probe
        subprocess.run(["sh", "-c", probe], env=env, check=True)
        return
    args = shlex.split(text)
    if args[:5] == ["python3", "-I", "-S", "-B", "--"]:
        assert online and host == aliases[0] and len(args) == 8
        assert args[5:7] == [str(data / "remote/kagent_pairing.py"), "paired"]
        audit = json.loads(base64.urlsafe_b64decode(args[7] + "==="))
        assert audit["roots"] == [str(root / alias / "experiment") for alias in aliases]
        subprocess.run(args, env=env, check=True)
        return
    if args[0].startswith("KAGENT_RECENT_OPERATIONS="):
        _, value = args.pop(0).split("=", 1)
        assert all(re.fullmatch("[a-f0-9]{32}", item) for item in value.split(","))
        env["KAGENT_RECENT_OPERATIONS"] = value
    assert args[:4] == ["python3", "-B", "--", str(data / "remote/kagent_tmux.py")]
    action, *values = args[4:]
    workdirs = {str(data / "experiment"), str(data / "variant"), str(data / "failed")}
    if action == "preflight":
        assert len(values) == 2 and values[0] == "metrics_summary" and values[1] in workdirs
    elif action in ("dispatch", "cancel"):
        assert len(values) == 4 and values[1] == "metrics_summary" and values[2] in workdirs
        assert re.fullmatch("[a-f0-9]{32}", values[0]) and re.fullmatch("[a-f0-9]{64}", values[3])
        suffix = action if online else action + "-offline"
        with (fixture / (host + "." + suffix)).open("a") as log:
            print(values[0], file=log)
    elif action == "terminals":
        assert not values
    else:
        assert action in ("events", "status") and re.fullmatch("[a-f0-9]{32}", values[0])
        assert len(values) == (3 if action == "events" else 1) and all(v.isdigit() for v in values[1:])
    if not online:
        sys.exit("test node offline")
    subprocess.run(args, env=env, check=True)


if mode in ("setup", "setup-comparison", "setup-split", "setup-observations", "setup-predictions", "setup-variants"):
    configure(Path(sys.argv[3]), mode)
elif mode in ("change-split", "change-sample", "change-observation", "change-predictions"):
    work = root / "smoke-b" / "experiment"
    manifest_path = work / "experiment.json"
    manifest = json.loads(manifest_path.read_bytes())
    if mode == "change-predictions":
        write_predictions(work, manifest, changed=True)
    elif mode == "change-observation":
        write_observations(work, "smoke-b", manifest, changed=True)
    elif mode == "change-sample":
        write_membership(work, "smoke-b", manifest, changed=True)
    else:
        manifest["split"] = "validation"
    manifest_path.write_text(json.dumps(manifest))
elif mode == "source-digests":
    print(json.dumps({
        alias: [hashlib.sha256((root / alias / "experiment" / name).read_bytes()).hexdigest()
                for name in ("metrics.csv", "experiment.json", "split.csv", "predictions.csv")
                if (root / alias / "experiment" / name).exists()]
        for alias in aliases
    }))
elif mode in ("audit","audit-comparison"):
    audited = []
    for alias in aliases:
        data = root / alias
        ops = (fixture / (alias + ".dispatch")).read_text().splitlines()
        assert len(ops) == len(set(ops)) == (2 if mode == "audit-comparison" else 1)
        sessions = subprocess.run(["tmux", "-L", "kagent", "list-sessions"],
            env=dict(os.environ, TMUX_TMPDIR=str(data), LC_ALL="C"), capture_output=True, text=True)
        assert not sessions.stdout and sessions.returncode == 1
        assert any(msg in sessions.stderr for msg in ("no server running", "No such file or directory", "Connection refused"))
        for op in ops:
            job = data / "jobs" / op
            request, receipt = [json.loads((job / f).read_text()) for f in ("request.json", "receipt.json")]
            assert request["operation_id"] == receipt["operation_id"] == op
            assert request["workdir"] == str(data / "experiment")
            if mode == "audit-comparison" or alias == "smoke-a":
                assert receipt["exit_code"] == 0 and not receipt["cancelled"]
            else:
                assert receipt["exit_code"] in (137, 143) and receipt["cancelled"]
            audited.append(dict(host=alias, operation=op, exit_code=receipt["exit_code"],
                                cancelled=receipt["cancelled"], live_sessions=0))
    print(json.dumps(audited))
else:
    transport(mode)
