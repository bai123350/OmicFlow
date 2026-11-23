"""Read-only tmux pane display for server jobs. The two raw log files stay authoritative."""

import codecs
from contextlib import ExitStack
import os
import shlex
import subprocess
from threading import Event, Thread


def command_line(argv):
    # Keep a multiline argument on the command line without executing terminal controls.
    return _printable(shlex.join(argv))


def _printable(text, whitespace=""):
    return "".join(c if c.isprintable() or c in whitespace else ascii(c)[1:-1] for c in text)


def _write_pane(text):
    pending = memoryview(text.encode("utf-8"))
    while pending:
        pending = pending[os.write(1, pending):]


def _display(job_dir, request, done):
    try:
        with ExitStack() as files:
            streams = []
            for name in ("stdout.log", "stderr.log"):
                reader = files.enter_context((job_dir / name).open("rb", buffering=0))
                decoder = codecs.getincrementaldecoder("utf-8")(errors="backslashreplace")
                streams.append((reader, decoder))
            _write_pane(f"{_printable(request['workdir'])}\n$ {command_line(request['argv'])}\n")
            while True:
                finished = done.is_set()
                received = False
                for reader, decoder in streams:
                    chunk = reader.read(8192)
                    if chunk:
                        _write_pane(_printable(decoder.decode(chunk), "\r\n\t"))
                        received = True
                if received:
                    continue
                if finished:
                    for _, decoder in streams:
                        _write_pane(_printable(decoder.decode(b"", final=True), "\r\n\t"))
                    return
                done.wait(0.05)
    except OSError:
        # A closed tty must not prevent the worker recording its exit status.
        return


class PaneDisplay:
    def __init__(self, job_dir, request):
        self.done = Event()
        self.thread = Thread(target=_display, args=(job_dir, request, self.done), daemon=True)

    def __enter__(self):
        self.thread.start()

    def __exit__(self, *_):
        self.done.set()
        # Do not hold up the receipt if the tty is paused or far behind a busy job.
        self.thread.join(timeout=0.15)


def tmux_query(*args):
    return subprocess.run(
        ["tmux", "-u", "-L", "kagent", *args], stdin=subprocess.DEVNULL,
        capture_output=True, timeout=3, env={**os.environ, "LC_ALL": "C"},
    )


def no_server(result):
    return any(fragment in result.stderr for fragment in (
        b"no server running", b"No such file or directory", b"Connection refused",
    ))
