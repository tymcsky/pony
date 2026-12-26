"""Follows a program of Python step by step, from some places on.

Python runs this file before the program, because it is the `sitecustomize` module of the folder that Pony adds to
PYTHONPATH. It writes down each line of the project's code that runs, with the values that it reads. Each line of the
result is one step, in JSON.
"""

import ast
import json
import os
import sys
import types

MAX_STEPS = 3000
MAX_STEPS_OF_ONE = 500
MAX_VALUES = 10
MAX_CHARS = 80
NOT_SHOWN = (
    type,
    types.ModuleType,
    types.FunctionType,
    types.MethodType,
    types.BuiltinFunctionType,
)
MISSING = object()


def statements_in(path):
    """Each statement of a file with the text of its first line, by the number of that line."""
    with open(path, encoding="utf-8") as file:
        source = file.read()
    lines = source.splitlines()
    found = {}
    for node in ast.walk(ast.parse(source)):
        if isinstance(node, ast.stmt):
            found.setdefault(node.lineno, (lines[node.lineno - 1].strip(), node))
    return found


def add_values(node, frame, values):
    """Adds what a statement reads: names, and parts such as `a.b` and `a[b]`."""
    if isinstance(node, (ast.Name, ast.Attribute, ast.Subscript)):
        value = MISSING if isinstance(node.ctx, ast.Store) else value_of(node, frame)
        if value is not MISSING:
            if not isinstance(value, NOT_SHOWN):
                text = shown(value)
                # The address of an object says nothing.
                if " object at 0x" not in text:
                    values[ast.unparse(node)] = text
            if isinstance(node, ast.Subscript):
                add_values(node.slice, frame, values)
            return
    if isinstance(node, ast.AugAssign):
        node.target.ctx = ast.Load()
    for child in ast.iter_child_nodes(node):
        # The statements inside of this one run in steps of their own.
        if not isinstance(child, ast.stmt):
            add_values(child, frame, values)


def value_of(node, frame):
    """The value of an expression, without running any code of the project."""
    if isinstance(node, ast.Constant):
        return node.value
    if isinstance(node, ast.Name):
        return frame.f_locals.get(node.id, frame.f_globals.get(node.id, MISSING))
    if isinstance(node, ast.Attribute):
        owner = value_of(node.value, frame)
        return getattr(owner, "__dict__", {}).get(node.attr, MISSING)
    if isinstance(node, ast.Subscript):
        owner, index = value_of(node.value, frame), value_of(node.slice, frame)
        if type(owner) in (dict, list, tuple, str) and index is not MISSING:
            try:
                return owner[index]
            except (LookupError, TypeError):
                pass
    return MISSING


def shown(value):
    try:
        text = repr(value)
    except Exception:
        text = f"<{type(value).__name__}>"
    return text if len(text) <= MAX_CHARS else text[:MAX_CHARS] + "…"


class Follower:
    def __init__(self, root, places, out):
        # Windows does not care about capital letters in a path.
        self.root = os.path.normcase(os.path.join(root, ""))
        self.places = {(os.path.normcase(place["path"]), place["line"]): place for place in places}
        self.files = {path for path, _ in self.places}
        self.out = out
        self.paths = {}
        self.statements = {}
        self.runs = 0
        self.steps = 0
        # The function with the place that is followed now, and which place it is.
        self.now = None
        self.place = None
        self.steps_of_one = 0

    def own_path(self, name):
        """The path of a file of the project, or None."""
        if name not in self.paths:
            path = os.path.realpath(name)
            parts = path.split(os.sep)
            is_own = os.path.normcase(path).startswith(self.root) and "site-packages" not in parts
            self.paths[name] = path if is_own and path.endswith(".py") else None
        return self.paths[name]

    def on_call(self, frame, _event, _arg):
        path = self.own_path(frame.f_code.co_filename)
        if path and (self.now or os.path.normcase(path) in self.files):
            return self.on_step
        return None

    def on_step(self, frame, event, _arg):
        path = self.own_path(frame.f_code.co_filename)
        if frame is self.now and event in ("line", "return"):
            self.now = None
        if event != "line":
            return self.on_step
        if self.now is None:
            self.place = self.places.get((os.path.normcase(path), frame.f_lineno))
            if self.place:
                self.now = frame
                self.runs += 1
                self.steps_of_one = 0
            return self.on_step
        self.steps += 1
        self.steps_of_one += 1
        if self.steps > MAX_STEPS:
            sys.settrace(None)
        elif self.steps_of_one <= MAX_STEPS_OF_ONE:
            try:
                self.write(path, frame)
            except Exception:
                # The program has to go on as if nobody followed it.
                sys.settrace(None)
        return self.on_step

    def write(self, path, frame):
        if path not in self.statements:
            self.statements[path] = statements_in(path)
        line = frame.f_lineno
        # The other lines of a longer statement belong to it.
        if line not in self.statements[path]:
            return
        text, statement = self.statements[path][line]
        values = {}
        add_values(statement, frame, values)
        step = {"run": self.runs, "from": self.place, "path": path, "line": line, "text": text}
        step["values"] = list(values.items())[:MAX_VALUES]
        with open(self.out, "a", encoding="utf-8") as file:
            file.write(json.dumps(step) + "\n")


work = json.loads(os.environ["PONY_STEPS"])
sys.settrace(Follower(work["root"], work["places"], work["out"]).on_call)
