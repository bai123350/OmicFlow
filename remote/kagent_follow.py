"""Stream one tmux job's append-only logs as resumable JSON lines."""

import base64
from contextlib import ExitStack
import json
import os
from pathlib import Path
import subprocess
import time
from kagent_terminal import command_line, printable


def _emit(event):
    print(json.dumps(event, separators=(",", ":")), flush=True)


def _request(job_dir):
    with (job_dir / "request.json").open(encoding="utf-8") as request_file:
        request = json.load(request_file)
    if (not isinstance(request, dict) or request.get("operation_id") != job_dir.name
            or not request.get("request_hash")):
        raise ValueError("invalid recorded request for this operation")
    return request


def _receipt(job_dir, request=None):
    try:
        with (job_dir / "receipt.json").open(encoding="utf-8") as receipt:
            data = json.load(receipt)
    except FileNotFoundError:
        return None
    if (not isinstance(data, dict) or type(data.get("exit_code")) is not int
            or not 0 <= data["exit_code"] <= 255):
        raise ValueError("invalid job receipt: expected exit_code from 0 to 255")
    for key in ("stdout_size", "stderr_size"):
        if type(data.get(key)) is not int or data[key] < 0:
            raise ValueError(f"invalid job receipt: expected a non-negative {key}")
    if request is None:
        request = _request(job_dir)
    if (data.get("operation_id") != job_dir.name
            or data.get("request_hash") != request["request_hash"]):
        raise ValueError("job receipt does not match the recorded request")
    return data


def events(job_dir, out_offset, err_offset):
    """Read one non-blocking page of both append-only streams at the supplied cursors."""
    receipt = _receipt(job_dir, _request(job_dir))
    page = {"operation_id": job_dir.name, "complete": receipt is not None}
    for name, offset in (("stdout", out_offset), ("stderr", err_offset)):
        if type(offset) is not int or offset < 0:
            raise ValueError(f"invalid {name} offset")
        # Logs are created before tmux starts. A missing file is not an empty stream.
        with (job_dir / (name + ".log")).open("rb") as stream:
            end = os.fstat(stream.fileno()).st_size
            if receipt is not None and end != receipt[name + "_size"]:
                raise ValueError(f"{name} log size does not match the job receipt")
            if offset > end:
                raise ValueError(f"{name} cursor exceeds the log size")
            count = min(8192, end - offset)
            stream.seek(offset)
            chunk = stream.read(count)
            if len(chunk) != count:
                raise ValueError(f"{name} log shrank during the read")
            page[name] = {"offset": offset, "data": base64.b64encode(chunk).decode("ascii"), "end": end}
            if offset + count < end:
                page["complete"] = False
    return page


def _session_available(job_dir):
    try:
        probe = subprocess.run(
            ["tmux", "-L", "kagent", "has-session", "-t", "=kagent-" + job_dir.name],
            stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            timeout=2,
        )
    except (OSError, subprocess.TimeoutExpired):
        return False
    return probe.returncode == 0


def _output_tail(job_dir, receipt):
    parts = []
    for name in ("stderr", "stdout"):
        try:
            stream = (job_dir / (name + ".log")).open("rb")
        except FileNotFoundError:
            if receipt is not None:
                raise ValueError(f"finished job has no {name} log")
            continue
        with stream:
            size = os.fstat(stream.fileno()).st_size
            if receipt is not None and size != receipt[name + "_size"]:
                raise ValueError(f"{name} log size does not match the job receipt")
            tail_size = min(2048, size)
            stream.seek(size - tail_size)
            raw = stream.read(tail_size)
            if raw:
                text = printable(raw.decode("utf-8", errors="replace"), "\n\t")
                parts.append(f"[{name}] " + ("… " if size > tail_size else "") + text)
    return "\n".join(parts)


def completed_terminal(job_dir):
    """Recover a closed desktop-dispatched pane from its bound receipt and log tails."""
    if not (job_dir / "receipt.json").exists():
        return None
    request = _request(job_dir)
    if request.get("kind") not in ("directory", "disk", "metrics_summary"):
        return None
    receipt = _receipt(job_dir, request)
    if receipt is None:
        return None
    return {"operation_id": job_dir.name, "session": "kagent-" + job_dir.name,
            "workdir": request["workdir"], "command": command_line(request["argv"]),
            "screen": _output_tail(job_dir, receipt), "exit_code": receipt["exit_code"]}


def status(job_dir):
    """Fetch a bounded display tail. Only a validated receipt can close a job."""
    result = {"operation_id": job_dir.name, "phase": "unknown", "exit_code": None, "output": ""}
    if not (job_dir / "request.json").exists():
        return result
    receipt = _receipt(job_dir)
    if receipt is None:
        if (job_dir / "launched.json").exists() and _session_available(job_dir):
            result["phase"] = "running"
        else:
            # The worker publishes the receipt just before the tmux pane exits.
            receipt = _receipt(job_dir)
    result["output"] = _output_tail(job_dir, receipt)
    if receipt is not None:
        result["exit_code"] = receipt["exit_code"]
        if receipt["exit_code"] == 0 and "experiment" in receipt:
            result["experiment"] = receipt["experiment"]
        if receipt.get("cancelled") is True:
            if receipt["exit_code"] not in (137, 143):
                raise ValueError("cancelled job receipt has inconsistent exit code")
            result["phase"] = "cancelled"
        else:
            result["phase"] = "succeeded" if receipt["exit_code"] == 0 else "failed"
    return result


def follow(job_dir, out_offset=0, err_offset=0):
    """Flush each available chunk and its byte range, then the final status."""
    job_dir = Path(job_dir)
    if not job_dir.is_dir():
        raise FileNotFoundError(f"unknown job directory: {job_dir}")
    offsets = {"stdout": out_offset, "stderr": err_offset}
    if any(type(value) is not int or value < 0 for value in offsets.values()):
        raise ValueError("log offsets must be non-negative integers")

    launch_deadline = time.monotonic() + 10
    next_probe = 0
    streams = {}
    receipt = None
    with ExitStack() as files:
        while True:
            # Observing the receipt before reading ensures both logs have been
            # drained past their last write before a finished event is emitted.
            if receipt is None:
                receipt = _receipt(job_dir)
            emitted = False
            for name, offset in offsets.items():
                if name not in streams:
                    try:
                        stream = (job_dir / (name + ".log")).open("rb", buffering=0)
                    except FileNotFoundError:
                        if receipt is not None:
                            raise ValueError(f"finished job has no {name} log")
                        continue
                    streams[name] = files.enter_context(stream)
                    stream.seek(offset)
                stream = streams[name]
                size = os.fstat(stream.fileno()).st_size
                if receipt is not None and size != receipt[name + "_size"]:
                    raise ValueError(f"{name} log size does not match the job receipt")
                if offset > size:
                    raise ValueError(f"{name} cursor exceeds the log size")
                chunk = stream.read(32 * 1024)
                if chunk:
                    next_offset = offset + len(chunk)
                    _emit({
                        "type": "output",
                        "stream": name,
                        "offset": offset,
                        "next_offset": next_offset,
                        "data": base64.b64encode(chunk).decode("ascii"),
                    })
                    offsets[name] = next_offset
                    emitted = True
            if emitted:
                continue

            cursors = {"stdout_offset": offsets["stdout"], "stderr_offset": offsets["stderr"]}
            if receipt is not None:
                if any(offset != receipt[name + "_size"] for name, offset in offsets.items()):
                    raise ValueError("logs ended before the recorded sizes")
                _emit({"type": "finished", "exit_code": receipt["exit_code"], **cursors})
                return
            now = time.monotonic()
            if now >= next_probe:
                next_probe = now + 2
                launched = (job_dir / "launched.json").exists()
                if (launched or now >= launch_deadline) and not _session_available(job_dir):
                    # The worker may have published its receipt during the probe.
                    receipt = _receipt(job_dir)
                    if receipt is not None:
                        continue
                    reason = "session_unavailable" if launched else "launch_unconfirmed"
                    _emit({"type": "unknown", "reason": reason, **cursors})
                    return
            time.sleep(0.1)
