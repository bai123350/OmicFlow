"""Interactive, user-triggered notebook. Interpreter state lives only in this process."""
import ast
import contextlib
import io
import os
import reprlib
import signal
import sys
import traceback

os.environ["MPLBACKEND"] = "Agg"
scope = {"__name__": "__main__"}
source, sys.stdin = sys.stdin, io.StringIO()


class Output(io.StringIO):
    def write(self, text):
        left = 8192 - self.tell()
        if left >= 0:
            super().write(text[:left])
            if len(text) > left:
                super().write("\n[truncated]")
        return len(text)


def execute(code):
    tree = ast.parse(code, "<cell>")
    last = tree.body[-1] if tree.body else None
    if isinstance(last, ast.Expr):
        tree.body.pop()
    exec(compile(tree, "<cell>", "exec"), scope)
    if isinstance(last, ast.Expr):
        value = eval(compile(ast.Expression(last.value), "<cell>", "eval"), scope)
        if value is not None:
            print(reprlib.repr(value))


def preview():
    plots = sys.modules.get("matplotlib.pyplot")
    if plots is None or not plots.get_fignums():
        return b""
    figure = plots.gcf()
    if not figure.stale:
        return b""
    image = io.BytesIO()
    figure.savefig(image, format="png", dpi=100)
    figure.stale = False
    if image.tell() > 524288:
        print("[plot exceeds 512 KiB]")
        return b""
    return image.getvalue()


for line in source:
    signal.alarm(60)
    out, status, image = Output(), "ok", b""
    with contextlib.redirect_stdout(out), contextlib.redirect_stderr(out):
        try:
            execute(bytes.fromhex(line).decode("utf-8"))
            image = preview()
        except BaseException:
            status = "error"
            traceback.print_exc(limit=-3)
        rows = []
        for key in sorted(k for k in scope if isinstance(k, str) and not k.startswith("_"))[:64]:
            value = scope[key]
            try:
                desc = reprlib.repr(value)[:96]
            except BaseException:
                desc = "…"
            rows.append(f"{key[:64]} · {type(value).__name__[:48]}   {desc}")
    signal.alarm(0)
    print("NB1", status, out.getvalue().encode("utf-8", "replace").hex(),
          "\n".join(rows).encode("utf-8", "replace").hex(), image.hex(), sep="\t", flush=True)
