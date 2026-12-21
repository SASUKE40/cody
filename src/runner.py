# Persistent Python worker for Cody's `code` tool.
# Protocol: one JSON object per line on the original stdin ({"code": str}),
# one JSON object per line on the original stdout ({"output": str, "ok": bool}).
# While user code runs, fds 1 and 2 point at a temp file (so subprocess output
# is captured too) and fd 0 points at /dev/null. Between calls fd 1 joins stderr:
# a thread left running may print then, and only replies belong on the protocol pipe.
import _thread
import ast
import json
import os
import queue
import signal
import sys
import tempfile
import traceback

proto_in = os.fdopen(os.dup(0), "r", encoding="utf-8")
proto_out = os.fdopen(os.dup(1), "w", encoding="utf-8")
devnull = os.open(os.devnull, os.O_RDONLY)
os.dup2(devnull, 0)
os.dup2(2, 1)
worker = os.getpid()
requests = queue.SimpleQueue()


# Cody holds the other end of stdin. It closes however Cody ends, even by SIGKILL,
# so stop the call in progress and its subprocesses then.
def listen():
    for line in proto_in:
        requests.put(line)
    if os.name == "nt":
        import subprocess

        taskkill = os.path.join(os.environ.get("SystemRoot", r"C:\Windows"), "System32", "taskkill.exe")
        try:
            subprocess.run([taskkill, "/F", "/T", "/PID", str(worker)], capture_output=True, creationflags=0x08000000)
        finally:
            os._exit(1)
    os.killpg(0, signal.SIGKILL)


_thread.start_new_thread(listen, ())

ns = {"__name__": "__main__", "context_path": os.environ.get("CODY_CONTEXT", "")}


def run(code):
    tree = ast.parse(code, "<code>", "exec")
    last = None
    if tree.body and isinstance(tree.body[-1], ast.Expr):
        last = ast.Expression(tree.body.pop().value)
    exec(compile(tree, "<code>", "exec"), ns)
    if last is not None:
        value = eval(compile(last, "<code>", "eval"), ns)
        if value is not None:
            print(repr(value))


while True:
    req = json.loads(requests.get())
    ok = True
    with tempfile.TemporaryFile(mode="w+b") as out:
        saved = os.dup(1), os.dup(2)
        sys.stdout.flush()
        sys.stderr.flush()
        os.dup2(out.fileno(), 1)
        os.dup2(out.fileno(), 2)
        try:
            if "init" in req:
                for source in req["init"]:
                    exec(compile(source, "<extension>", "exec"), ns)
            else:
                run(req["code"])
        except SystemExit as e:
            print(f"SystemExit: {e.code}")
        except BaseException:
            ok = False
            etype, evalue, tb = sys.exc_info()
            # Drop this file's own frames so the traceback starts at the user's code.
            while tb is not None and tb.tb_frame.f_code.co_filename == run.__code__.co_filename:
                tb = tb.tb_next
            traceback.print_exception(etype, evalue, tb)
        finally:
            sys.stdout.flush()
            sys.stderr.flush()
            os.dup2(saved[0], 1)
            os.dup2(saved[1], 2)
            os.close(saved[0])
            os.close(saved[1])
        if os.getpid() != worker:
            os._exit(0)  # A fork of the user's code ended here. Only the worker replies.
        out.seek(0)
        output = out.read().decode("utf-8", "replace")
    proto_out.write(json.dumps({"output": output, "ok": ok}) + "\n")
    proto_out.flush()
