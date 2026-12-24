"""Explicit version checks and offline library reconstruction for unlocked scripts."""
import base64
from contextlib import ExitStack
import hashlib
from importlib import metadata
import json
import os
from pathlib import Path
import platform
import re
import shlex
import shutil
import site
import stat
import subprocess
import sys
import time
import uuid

sys.path.insert(0, str(Path(__file__).resolve().parent))
import kagent_experiment as runner


def python_packages(library):
    # -I -S keeps project code, PYTHONPATH, .pth hooks and user customizations
    # out of this reader. Inspect distribution metadata without importing it.
    paths = [str(library)] if library else [site.getusersitepackages(), *site.getsitepackages()]
    packages = {}
    for dist in metadata.distributions(path=paths):
        name = re.sub(r"[-_.]+", "-", dist.metadata["Name"] or "").lower()
        if not name or not dist.version:
            raise ValueError("unreadable Python package version")
        packages.setdefault(name, dist.version)
    return platform.python_version(), packages


def r_packages(library):
    # Report the first visible copy of each package, following .libPaths().
    probe = """
        cat(as.character(getRversion()), "\\n", sep="")
        paths <- .libPaths()
        if (nzchar(Sys.getenv("OMICS_LIBRARY"))) paths <- c(Sys.getenv("OMICS_LIBRARY"), .Library)
        for (path in paths) {
            items <- utils::installed.packages(lib.loc=path, noCache=TRUE)
            for (i in seq_len(nrow(items))) cat(items[i,"Package"], "\\t", items[i,"Version"], "\\n", sep="")
        }
    """
    env = {**os.environ, "OMICS_LIBRARY": str(library) if library else ""}
    if library:
        env.update(R_LIBS="NULL", R_LIBS_SITE="NULL", R_LIBS_USER="NULL")
    result = subprocess.run(["Rscript", "--vanilla", "--default-packages=NULL", "-e", probe],
                            stdin=subprocess.DEVNULL, capture_output=True, env=env, timeout=35)
    if result.returncode:
        raise ValueError("R package metadata is unavailable")
    lines = result.stdout.decode().splitlines()
    packages = {}
    for line in lines[1:]:
        name, version = line.split("\t")
        packages.setdefault(name, version)
    if "base" not in packages:
        raise ValueError("missing R base package")
    return lines[0], packages


def profile(language, library=None):
    version, packages = python_packages(library) if language == "python" else r_packages(library)
    if len(packages) > 4096 or any(not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9_+.!~-]{0,159}", s or "")
                                   for s in [version, *packages, *packages.values()]):
        raise ValueError("incomplete or invalid package versions")
    manifest = {"language": language, "version": version, "machine": platform.machine(),
                "system": platform.system(), "packages": packages}
    data = json.dumps(manifest, sort_keys=True, separators=(",", ":")).encode()
    if len(data) > 180 * 1024:
        raise ValueError("package list exceeds 180 KiB")
    return {"manifest": manifest, "sha256": hashlib.sha256(data).hexdigest(), "directory": None}


def fail_walk(error):
    raise error


def inspect_library(source, language, deadline, destination=None):
    # A local already-installed library is the only input. No package manager,
    # build hooks, registry or remote URL participates in reconstruction.
    size = count = 0
    for directory, subdirs, files, fd in os.fwalk(".", dir_fd=source, follow_symlinks=False, onerror=fail_walk):
        runner.deadline_check(deadline)
        target = destination / directory if destination else None
        count += len(subdirs) + len(files)
        if count > 150000:
            raise ValueError("local package library exceeds 150000 entries")
        for name in subdirs:
            if not stat.S_ISDIR(os.stat(name, dir_fd=fd, follow_symlinks=False).st_mode):
                raise ValueError("only regular package files and directories are accepted")
            if language == "python" and name in ("sitecustomize", "usercustomize"):
                raise ValueError("Python startup hooks are unsupported")
            if target:
                (target / name).mkdir(mode=0o700)
        for name in files:
            info = os.stat(name, dir_fd=fd, follow_symlinks=False)
            if not stat.S_ISREG(info.st_mode):
                raise ValueError("only regular package files are accepted")
            if language == "python" and (name.endswith(".pth") or name.split(".")[0] in
                                          ("sitecustomize", "usercustomize")):
                raise ValueError("Python startup hooks are unsupported")
            size += info.st_size
            if size > 4 * 1024**3:
                raise ValueError("local package library exceeds 4 GiB")
            if target:
                runner.snapshot(fd, name, target / name, deadline=deadline)
                if info.st_mode & 0o111:
                    (target / name).chmod(0o700)


def rebuild(root, language, expected, stack):
    try:
        source = runner.directories(stack, root, [".omicflow-packages", language])
    except FileNotFoundError as exc:
        raise ValueError(f"prepare an installed offline library in .omicflow-packages/{language}") from exc
    deadline = time.monotonic() + 235
    # Validate even the metadata paths before invoking either version reader.
    inspect_library(source, language, deadline)
    staged = profile(language, Path(f"/proc/{os.getpid()}/fd/{source}"))
    if staged["sha256"] != expected:
        return staged
    runs = runner.private_directory(stack, root, runner.RUNS, True)
    parent = runner.private_directory(stack, runs, ".environments", True)
    os.fchdir(parent)
    path = Path.cwd() / str(uuid.uuid4())
    path.mkdir(mode=0o700)
    try:
        if language == "python":
            subprocess.run([sys.executable, "-I", "-S", "-B", "-m", "venv", "--without-pip",
                            "--copies", str(path)], stdin=subprocess.DEVNULL,
                           capture_output=True, timeout=25, check=True)
            library = path / "lib" / f"python{sys.version_info.major}.{sys.version_info.minor}" / "site-packages"
            if not library.is_dir():
                raise ValueError("unsupported venv layout")
        else:
            library = path / "library"
            library.mkdir(mode=0o700)
            (path / "bin").mkdir(mode=0o700)
            wrapper = path / "bin" / "Rscript"
            binary = shutil.which("Rscript")
            if not binary:
                raise ValueError("Rscript not installed")
            wrapper.write_text("#!/bin/sh\nexport R_LIBS=NULL R_LIBS_SITE=NULL R_LIBS_USER="
                               + shlex.quote(str(library)) + "\nexec " + shlex.quote(binary)
                               + ' --vanilla "$@"\n', encoding="utf-8")
            wrapper.chmod(0o700)
        inspect_library(source, language, deadline, library)
        measured = profile(language, library)
        if measured["sha256"] != expected:
            raise ValueError("offline library changed during reconstruction")
        measured["directory"] = str(path)
        return measured
    except Exception:
        # Only the fresh directory created above may be removed.
        shutil.rmtree(path)
        raise


def main(action, token):
    if action not in ("capture", "rebuild") or len(token) > 24000 or not re.fullmatch(r"[\w-]+", token):
        raise ValueError("invalid package request")
    payload = base64.urlsafe_b64decode(token + "=" * (-len(token) % 4))
    request = json.loads(payload, object_pairs_hook=runner.object_pairs)
    fields = {"root", "script"} if action == "capture" else {"root", "script", "sha256"}
    if not isinstance(request, dict) or set(request) != fields:
        raise ValueError("unexpected package request fields")
    runner.check_script(request["script"])
    language = "python" if request["script"].lower().endswith(".py") else "R"
    os.umask(0o077)
    with ExitStack() as stack:
        base = os.open("/", runner.DIRECTORY)
        stack.callback(os.close, base)
        root = runner.directories(stack, base, runner.path_parts(request["root"], absolute=True))
        if action == "capture":
            return profile(language)
        if not runner.digest_string(request["sha256"]):
            raise ValueError("invalid package lock digest")
        return rebuild(root, language, request["sha256"], stack)


if __name__ == "__main__":
    try:
        print(runner.wire_json(main(*sys.argv[1:])))
    except (OSError, ValueError, TypeError, RecursionError, subprocess.SubprocessError) as error:
        print(str(error)[:512], file=sys.stderr)
        sys.exit(1)
