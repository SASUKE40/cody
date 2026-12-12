# Persistent Python worker for Cody's `code` tool.
# Protocol: one JSON object per line on the original stdin ({"code": str}),
# one JSON object per line on the original stdout ({"output": str, "ok": bool}).
# While user code runs, fds 1 and 2 point at a temp file (so subprocess output
# is captured too) and fd 0 points at /dev/null.
import ast
import json
import os
import sys
import tempfile
import traceback

proto_in = os.fdopen(os.dup(0), "r", encoding="utf-8")
proto_out = os.fdopen(os.dup(1), "w", encoding="utf-8")
devnull = os.open(os.devnull, os.O_RDONLY)
os.dup2(devnull, 0)

ns = {"__name__": "__main__", "context_path": os.environ.get("CODY_CONTEXT", "")}


def read(path, start=1, end=None):
    """Read a UTF-8 file, optionally selecting one-based lines (inclusive)."""
    from itertools import islice
    if start < 1 or (end is not None and end < start):
        raise ValueError("invalid line range")
    with open(path, encoding="utf-8") as f:
        return "".join(islice(f, start - 1, end))


def search(pattern, path=".", limit=10):
    """Return regex matches with path and line numbers, skipping binary and generated files."""
    import re
    from pathlib import Path
    regex = re.compile(pattern)
    hits = []
    root = Path(path)
    for file in ([root] if root.is_file() else root.rglob("*")):
        if any(part in (".git", ".cody", "target", "node_modules", ".venv") for part in file.parts):
            continue
        if file.is_symlink() or not file.is_file():
            continue
        try:
            with file.open(encoding="utf-8") as f:
                for i, line in enumerate(f, 1):
                    if regex.search(line):
                        hits.append(f"{file}:{i}:{line.rstrip()}")
                        if len(hits) >= limit:
                            return "\n".join(hits)
        except (UnicodeError, OSError):
            continue
    return "\n".join(hits)


def edit(path, old, new):
    """Replace exactly one literal match. Refuse ambiguous or stale edits."""
    from pathlib import Path
    p = Path(path)
    text = p.read_bytes().decode()
    if not old or text.count(old) != 1:
        raise ValueError("expected exactly one match, read the file and retry")
    p.write_bytes(text.replace(old, new, 1).encode())
    print(f"Edited {p}")


def shell(command, *, check=True, timeout=None):
    """Run a shell command and print combined output. Raise on failure by default."""
    import subprocess
    result = subprocess.run(command, shell=True, timeout=timeout)
    if check:
        result.check_returncode()
    return result.returncode


ns.update(read=read, search=search, edit=edit, shell=shell)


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


for line in proto_in:
    req = json.loads(line)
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
        out.seek(0)
        output = out.read().decode("utf-8", "replace")
    proto_out.write(json.dumps({"output": output, "ok": ok}) + "\n")
    proto_out.flush()
