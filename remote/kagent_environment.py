"""Measure the isolated standard-library Python profile used by locked runs."""
import hashlib
import json
import os
from pathlib import Path
import platform
import sys
import sysconfig


def file_hash(path):
    with path.open("rb") as source:
        result = hashlib.sha256()
        for block in iter(lambda: source.read(1024 * 1024), b""):
            result.update(block)
        return result.hexdigest()


def stdlib_digest():
    # Exclude third-party and cached modules. The locked command disables site
    # processing and uses a new, empty cache prefix instead of existing .pyc.
    records = hashlib.sha256()
    paths = {Path(sysconfig.get_path(key)).resolve() for key in ("stdlib", "platstdlib")}
    for root in sorted(paths):
        if not (root / "os.py").is_file():
            raise ValueError("Python standard library cannot be verified")
        for directory, subdirs, files in os.walk(root, onerror=raise_walk_error):
            subdirs[:] = sorted(d for d in subdirs if d not in
                                ("__pycache__", "site-packages", "dist-packages"))
            for name in sorted(files):
                path = Path(directory) / name
                if name.endswith((".py", ".so", ".zip")):
                    records.update(os.fsencode(path.relative_to(root)) + b"\0")
                    records.update(file_hash(path).encode())
    return records.hexdigest()


def raise_walk_error(error):
    raise error


def manifest():
    if not sys.flags.isolated or not sys.flags.no_site or sys.version_info < (3, 8):
        raise ValueError("locked mode needs Python 3.8 or newer in isolated mode")
    folder = Path(__file__).resolve().parent
    return {
        "profile": "python-stdlib-v1",
        "python": sys.version.replace("\n", " "),
        "executable": sys.executable,
        "executable_sha256": file_hash(Path(sys.executable)),
        "stdlib_sha256": stdlib_digest(),
        "runner_sha256": file_hash(folder / "kagent_experiment.py"),
        "probe_sha256": file_hash(Path(__file__)),
        "comparison_sha256": file_hash(folder / "kagent_comparison.py")
                             if (folder / "kagent_comparison.py").is_file() else "unavailable",
        "system": platform.system(),
        "kernel": platform.release(),
        "machine": platform.machine(),
        "libc": " ".join(platform.libc_ver()),
        "threads": "1",
        "timezone": "UTC",
    }


if __name__ == "__main__":
    print(json.dumps(manifest(), sort_keys=True))
