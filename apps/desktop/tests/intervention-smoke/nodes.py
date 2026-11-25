"""Two isolated WSL test nodes. B pauses in a fixture workload so a live cancel is reproducible."""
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


def configure(helpers):
    root.mkdir(mode=0o700)
    for host in aliases:
        data = root / host
        work = data / "experiment"
        work.mkdir(parents=True)
        (work / "metrics.csv").write_text("accuracy,F1\n0.7,0.6\n0.9,0.8\n")
        helper_dir = data / "remote"
        shutil.copytree(helpers, helper_dir)
        if host == "smoke-b":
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
    if args[0].startswith("KAGENT_RECENT_OPERATIONS="):
        _, value = args.pop(0).split("=", 1)
        assert all(re.fullmatch("[a-f0-9]{32}", item) for item in value.split(","))
        env["KAGENT_RECENT_OPERATIONS"] = value
    assert args[:4] == ["python3", "-B", "--", str(data / "remote/kagent_tmux.py")]
    action, *values = args[4:]
    if action == "preflight":
        assert values == ["metrics_summary", str(data / "experiment")]
    elif action in ("dispatch", "cancel"):
        assert len(values) == 4 and values[1:3] == ["metrics_summary", str(data / "experiment")]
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


if mode == "setup":
    configure(Path(sys.argv[3]))
elif mode == "audit":
    audited = []
    for alias in aliases:
        data = root / alias
        [op] = (fixture / (alias + ".dispatch")).read_text().splitlines()
        job = data / "jobs" / op
        request, receipt = [json.loads((job / f).read_text()) for f in ("request.json", "receipt.json")]
        assert request["operation_id"] == receipt["operation_id"] == op
        assert request["workdir"] == str(data / "experiment")
        sessions = subprocess.run(["tmux", "-L", "kagent", "list-sessions"],
            env=dict(os.environ, TMUX_TMPDIR=str(data), LC_ALL="C"), capture_output=True, text=True)
        assert not sessions.stdout and sessions.returncode == 1
        assert any(msg in sessions.stderr for msg in ("no server running", "No such file or directory", "Connection refused"))
        if alias == "smoke-a":
            assert receipt["exit_code"] == 0 and not receipt["cancelled"]
        else:
            assert receipt["exit_code"] in (137, 143) and receipt["cancelled"]
        audited.append(dict(host=alias, operation=op, exit_code=receipt["exit_code"],
                            cancelled=receipt["cancelled"], live_sessions=0))
    print(json.dumps(audited))
else:
    transport(mode)
