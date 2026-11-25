"""Linux-side tmux transport for a previously authorized foreground job."""

import fcntl
from contextlib import contextmanager
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import signal
import subprocess
import sys
import tempfile

from kagent_terminal import PaneDisplay, command_line, no_server, tmux_query


def state_root():
    root = Path(os.environ.get("KAGENT_STATE_DIR", "~/.local/state/kagent/jobs"))
    root = root.expanduser().absolute()
    root.mkdir(mode=0o700, parents=True, exist_ok=True)
    info = root.stat()
    if root.is_symlink() or info.st_uid != os.geteuid() or info.st_mode & 0o077:
        raise ValueError("job state directory must be private and owned by the current user")
    return root


def check_id(value):
    if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9_-]{0,63}", value):
        raise ValueError("invalid operation ID")
    return value


def sync_directory(path):
    directory_fd = os.open(path, os.O_DIRECTORY)
    try:
        os.fsync(directory_fd)
    finally:
        os.close(directory_fd)


def write_json(path, data):
    temporary = path.with_suffix(".tmp")
    with temporary.open("x", encoding="utf-8") as stream:
        json.dump(data, stream, ensure_ascii=True)
        stream.flush()
        os.fsync(stream.fileno())
    os.replace(temporary, path)
    sync_directory(path.parent)


def read_json(path):
    return json.loads(path.read_text(encoding="utf-8"))


@contextmanager
def start_lock(root):
    with (root / ".start.lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        yield


def cancellation_file(root, operation):
    return root / (operation + ".cancel.json")


@contextmanager
def metric_capture(kind):
    capture = None
    if kind == "metrics_summary":
        try:
            capture = tempfile.TemporaryFile()
        except OSError:
            pass
    try:
        yield capture
    finally:
        if capture is not None:
            try:
                capture.close()
            except OSError:
                pass


def read_capture(capture):
    if capture is not None:
        try:
            if 0 < capture.tell() <= 160 * 1024:
                capture.seek(0)
                packet = json.load(capture)
                if isinstance(packet, dict) and packet.keys() == {"capture", "summary"}:
                    return packet
        except (OSError, ValueError, RecursionError):
            pass
    return None


def run_catalog(job_dir, request, cwd, out, err, capture):
    """Only this worker signals the foreground process it actually spawned."""
    marker = cancellation_file(job_dir.parent, request["operation_id"])
    with start_lock(job_dir.parent):
        if marker.exists():
            write_json(job_dir / "not-started.json", {"request_hash": request["request_hash"]})
            return None, False
        env = os.environ.copy()
        env.pop("OMICFLOW_METRICS_CAPTURE_FD", None)
        fds = ()
        if capture is not None:
            env["OMICFLOW_METRICS_CAPTURE_FD"] = str(capture.fileno())
            fds = (capture.fileno(),)
        child = subprocess.Popen(request["argv"], cwd=cwd, env=env, pass_fds=fds,
                                 stdin=subprocess.DEVNULL, stdout=out, stderr=err)
    with child:
        while True:
            try:
                return child.wait(timeout=0.2), False
            except subprocess.TimeoutExpired:
                if marker.exists():
                    child.terminate()
                    try:
                        code = child.wait(timeout=2)
                    except subprocess.TimeoutExpired:
                        child.kill()
                        code = child.wait()
                    # A natural completion racing the signal keeps its real outcome.
                    return code, code in (-signal.SIGTERM, -signal.SIGKILL)


@contextmanager
def bound_directory(path):
    # Read identity from the opened directory, not from a second resolution of
    # the input path. The worker can enter this exact inode using fchdir.
    if not Path(path).is_absolute():
        raise ValueError("workdir must be absolute")
    fd = os.open(path, os.O_RDONLY | os.O_DIRECTORY)
    try:
        fd_path = f"/proc/self/fd/{fd}"
        if not os.access(fd_path, os.X_OK):
            raise ValueError("workdir is not searchable")
        resolved = os.readlink(fd_path)
        machine = Path("/etc/machine-id").read_text(encoding="ascii").strip()
        if not re.fullmatch("[a-fA-F0-9]{32}", machine):
            raise ValueError("unavailable machine identity")
        info = os.fstat(fd)
        identity = [machine.lower(), os.geteuid(), resolved, info.st_dev, info.st_ino]
        binding = hashlib.sha256(json.dumps(identity).encode("ascii")).hexdigest()
        yield fd, resolved, binding
    finally:
        os.close(fd)


def worker(job_dir):
    request = read_json(job_dir / "request.json")
    # Even a second invocation of the internal entry point cannot start the job twice.
    (job_dir / "worker.claim").touch(mode=0o600, exist_ok=False)
    cancelled = False
    experiment = None
    with (job_dir / "stdout.log").open("ab") as out, (job_dir / "stderr.log").open("ab") as err, PaneDisplay(job_dir, request):
        try:
            cwd = request["workdir"]
            if "binding" in request:
                with bound_directory(request["requested_workdir"]) as (fd, _, binding):
                    if binding != request["binding"]:
                        raise ValueError("server or directory binding changed before execution")
                    os.fchdir(fd)
                cwd = None  # The worker process now holds the verified directory as its cwd.
            if "kind" in request:
                with metric_capture(request["kind"]) as capture:
                    status, cancelled = run_catalog(job_dir, request, cwd, out, err, capture)
                    if status == 0:
                        experiment = read_capture(capture)
                if status is None:
                    return
            else:
                status = subprocess.run(request["argv"], cwd=cwd, stdin=subprocess.DEVNULL,
                                        stdout=out, stderr=err, check=False).returncode
        except (OSError, ValueError) as exc:
            err.write(f"Cannot start job: {exc}\n".encode("utf-8", errors="replace"))
            status = 127 if isinstance(exc, FileNotFoundError) else 126
        for stream in (out, err):
            stream.flush()
            os.fsync(stream.fileno())
        stdout_size = os.fstat(out.fileno()).st_size
        stderr_size = os.fstat(err.fileno()).st_size
    receipt = {
        "operation_id": request["operation_id"],
        "request_hash": request["request_hash"],
        "exit_code": status if status >= 0 else 128 - status,
        "cancelled": cancelled,
        "stdout_size": stdout_size,
        "stderr_size": stderr_size,
    }
    if experiment is not None:
        receipt["experiment"] = dict(workdir=request["requested_workdir"], binding=request["binding"],
                                     **experiment)
    write_json(job_dir / "receipt.json", receipt)
    # The pane's sole command returns here. With the private tmux server's
    # default remain-on-exit=off, tmux removes this pane and its session.


def start(operation_id, workdir, argv=None, *, kind=None, expected=None):
    directory = Path(workdir)
    if not directory.is_absolute():
        raise ValueError("workdir must be an absolute path on the remote host")
    root = state_root()
    job_dir = root / operation_id
    session = "kagent-" + operation_id
    # Keep duplicate starts from observing the gap between mkdir and request publication.
    # This lock is held for tmux startup only, never for the lifetime of the command.
    with start_lock(root):
        if cancellation_file(root, operation_id).exists():
            # May race a dispatch whose SSH client timed out. The ID is sealed.
            raise ValueError("operation has a cancellation record; query the original receipt")
        if kind is not None:
            if job_dir.exists():
                # A prior start may have run even when its reply never arrived.
                # Never classify an already claimed operation as a preflight rejection.
                recorded = read_json(job_dir / "request.json")
                if (recorded.get("kind"), recorded.get("requested_workdir"), recorded.get("binding")) != (kind, workdir, expected):
                    raise ValueError("operation ID already belongs to a different request")
                return {"result": "accepted", "operation_id": operation_id, "session": session, "reused": True}
            try:
                argv = catalog_job(kind)
                with bound_directory(workdir) as (_, resolved, binding):
                    if binding != expected:
                        raise ValueError("server or directory binding changed since preflight")
            except (OSError, ValueError) as exc:
                return {"result": "rejected", "operation_id": operation_id, "reason": str(exc)}
            request = {"operation_id": operation_id, "workdir": resolved, "argv": argv,
                       "kind": kind, "requested_workdir": workdir, "binding": binding}
        else:
            request = {"operation_id": operation_id, "workdir": str(directory.resolve()), "argv": argv}
        digest = hashlib.sha256(json.dumps(request, sort_keys=True).encode("utf-8")).hexdigest()
        request["request_hash"] = digest
        if job_dir.exists():
            recorded = job_dir / "request.json"
            if not recorded.exists():
                raise ValueError("operation was claimed but its request is missing; reconcile it")
            if read_json(recorded)["request_hash"] != digest:
                raise ValueError("operation ID already belongs to a different request")
            return {"operation_id": operation_id, "session": session, "reused": True}

        if not directory.is_dir():
            raise ValueError("remote workdir does not exist or is not a directory")
        tmux = shutil.which("tmux")
        if tmux is None:
            raise ValueError("this job requires tmux on the remote host")
        job_dir.mkdir(mode=0o700)
        sync_directory(root)
        write_json(job_dir / "request.json", request)
        for name in ("stdout.log", "stderr.log"):
            (job_dir / name).touch(mode=0o600, exist_ok=False)
        launched = subprocess.run(
            [tmux, "-L", "kagent", "-f", "/dev/null", "new-session", "-d",
             "-P", "-F", "#{pane_id}", "-s", session,
             sys.executable, str(Path(__file__).resolve()), "_worker", str(job_dir)],
            check=True, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, text=True,
        )
        write_json(job_dir / "launched.json", {
            "operation_id": operation_id, "session": session, "pane_id": launched.stdout.strip(),
        })
    return {"operation_id": operation_id, "session": session, "reused": False}


def session_present(operation):
    probe = tmux_query("list-sessions", "-F", "#{session_name}")
    if probe.returncode:
        if no_server(probe):
            return False
        raise ValueError("cannot verify the private tmux server")
    return ("kagent-" + operation).encode() in probe.stdout.splitlines()


def cancel(operation, kind, workdir, binding):
    from kagent_follow import _request, status
    root = state_root()
    job_dir = root / operation
    marker = cancellation_file(root, operation)
    expected = {"operation_id": operation, "kind": kind, "workdir": workdir, "binding": binding}
    reply = dict(expected, phase="pending", exit_code=None, output="")
    if kind != "metrics_summary" or not re.fullmatch("[a-f0-9]{64}", binding):
        raise ValueError("invalid research cancellation binding")
    with start_lock(root):
        recorded_marker = read_json(marker) if marker.exists() else None
        if recorded_marker is not None and any(recorded_marker.get(k) != v for k, v in expected.items()):
            raise ValueError("cancellation belongs to a different request")
        if not job_dir.exists():
            if recorded_marker and recorded_marker["registered"]:
                return reply  # A previously observed request has gone missing. Its outcome is unknown.
            with bound_directory(workdir) as (_, _, actual):
                if binding != actual or session_present(operation):
                    raise ValueError("cannot confirm the original host, directory and inactive session")
            if recorded_marker is None:
                write_json(marker, dict(expected, registered=False))
            return dict(reply, phase="fenced")
        request = _request(job_dir)
        if (request.get("kind"), request.get("requested_workdir"), request.get("binding")) != (kind, workdir, binding):
            raise ValueError("operation belongs to a different research binding")
        observation = status(job_dir)
        if observation["phase"] in ("succeeded", "failed", "cancelled"):
            if observation["phase"] == "cancelled" and session_present(operation):
                return reply
            reply.update(observation)
            return reply
        if recorded_marker is None:
            write_json(marker, dict(expected, registered=True))
        skipped = job_dir / "not-started.json"
        if skipped.exists() and read_json(skipped).get("request_hash") == request["request_hash"] and not session_present(operation):
            return dict(reply, phase="fenced")
        # A missing receipt or vanished session alone cannot confirm a stop.
        return reply


def live_terminals(root):
    panes = tmux_query("list-panes", "-a", "-F", "#{session_name}:#{pane_id}")
    if panes.returncode:
        if no_server(panes):
            return []
        raise ValueError(panes.stderr.decode(errors="replace").strip())
    result = []
    for line in panes.stdout.decode(errors="replace").splitlines():
        match = re.fullmatch(r"(kagent-([A-Za-z0-9][A-Za-z0-9_-]{0,63})):(%[0-9]+)", line)
        if not match:
            continue
        session, operation, pane_id = match.groups()
        job_dir = root / operation
        if (job_dir / "receipt.json").exists():
            continue
        try:
            request = read_json(job_dir / "request.json")
            launch = read_json(job_dir / "launched.json")
        except FileNotFoundError:
            continue
        if (request["operation_id"] != operation or launch["session"] != session
                or launch.get("pane_id", pane_id) != pane_id):
            continue
        capture = tmux_query("capture-pane", "-p", "-J", "-S", "-80", "-t", pane_id)
        if capture.returncode:
            if no_server(capture) or b"can't find pane" in capture.stderr:
                continue  # A short job may exit between listing and capture.
            raise ValueError(capture.stderr.decode(errors="replace").strip())
        screen = capture.stdout.rstrip().decode("utf-8", errors="replace")[-16384:]
        result.append({"operation_id": operation, "session": session, "workdir": request["workdir"],
                       "command": command_line(request["argv"]), "screen": screen})
    return sorted(result, key=lambda job: job["operation_id"])


def terminals():
    root = state_root()
    live = live_terminals(root)
    hints = os.environ.get("KAGENT_RECENT_OPERATIONS", "")
    if not hints:
        return live
    operations = hints.split(",")
    if len(operations) > 8:
        raise ValueError("too many terminal operations")
    from kagent_follow import completed_terminal
    seen = {row["operation_id"] for row in live}
    for operation in operations:
        check_id(operation)
        if operation in seen:
            continue
        seen.add(operation)
        try:
            row = completed_terminal(root / operation)
        except (OSError, ValueError, KeyError, TypeError):
            # Damaged historical evidence cannot establish an exit status.
            # It must not hide valid receipts or live panes on this host.
            continue
        if row is not None:
            live.append(row)
    return live


def catalog_job(kind):
    commands = {"directory": ["ls", "-la", "--", "."], "disk": ["df", "-Pk", "--", "."]}
    if kind == "metrics_summary":
        script = Path(__file__).resolve().with_name("kagent_metrics.py")
        if not script.is_file():
            raise ValueError("请在远端辅助程序目录安装 kagent_metrics.py")
        commands[kind] = [sys.executable, "-I", "-B", "-X", "utf8", str(script)]
    if kind not in commands:
        raise ValueError("unsupported catalog job")
    if shutil.which("tmux") is None:
        raise ValueError("tmux is not installed on this host")
    program, *args = commands[kind]
    executable = shutil.which(program, path=os.defpath)
    if executable is None:
        raise ValueError(f"required program is missing: {program}")
    return [executable, *args]


def main(args):
    os.umask(0o077)
    if len(args) >= 4 and args[0] == "start":
        print(json.dumps(start(check_id(args[1]), args[2], args[3:])), flush=True)
    elif len(args) == 3 and args[0] == "preflight":
        catalog_job(args[1])
        with bound_directory(args[2]) as (fd, _, binding):
            if args[1] == "metrics_summary":
                from kagent_metrics import open_metrics
                with open_metrics(fd):
                    pass  # Auto placement may try another host when its copy is unavailable.
            print(json.dumps({"ready": True, "binding": binding}), flush=True)
    elif len(args) == 5 and args[0] == "dispatch":
        reply = start(check_id(args[1]), args[3], kind=args[2], expected=args[4])
        reply.setdefault("result", "accepted")
        print(json.dumps(reply), flush=True)
    elif len(args) == 5 and args[0] == "cancel":
        print(json.dumps(cancel(check_id(args[1]), *args[2:])), flush=True)
    elif len(args) == 2 and args[0] == "status":
        from kagent_follow import status
        print(json.dumps(status(state_root() / check_id(args[1]))), flush=True)
    elif len(args) == 4 and args[0] == "events":
        from kagent_follow import events
        page = events(state_root() / check_id(args[1]), int(args[2]), int(args[3]))
        print(json.dumps(page, separators=(",", ":")), flush=True)
    elif args == ["terminals"]:
        print(json.dumps(terminals()), flush=True)
    elif len(args) in (2, 4) and args[0] == "follow":
        from kagent_follow import follow
        job_dir = state_root() / check_id(args[1])
        if not job_dir.is_dir():
            raise ValueError("no job record for this operation ID")
        out_offset, err_offset = map(int, args[2:]) if len(args) == 4 else (0, 0)
        follow(job_dir, out_offset, err_offset)
    elif len(args) == 2 and args[0] == "_worker":
        worker(Path(args[1]))
    else:
        raise ValueError("usage: terminals | preflight KIND DIR | dispatch/cancel OP KIND DIR BINDING | status OP | "
                         "start OP ABS_WORKDIR PROGRAM [ARG...] | follow OP [OUT_OFFSET ERR_OFFSET] | "
                         "events OP OUT_OFFSET ERR_OFFSET")


if __name__ == "__main__":
    try:
        main(sys.argv[1:])
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        print(f"kagent-tmux: {error}", file=sys.stderr)
        sys.exit(1)
