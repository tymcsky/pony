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
# None of their methods change anything.
FIXED = (str, bytes, int, float, bool, tuple)
SIMPLE_FUNCTIONS = {f.__name__: f for f in (abs, float, int, len, max, min, round, str, sum)}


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
    if isinstance(node, ast.Call):
        add_call(node, frame, values)
        return
    for child in ast.iter_child_nodes(node):
        # The statements inside of this one run in steps of their own.
        if not isinstance(child, ast.stmt):
            add_values(child, frame, values)


def add_call(node, frame, values):
    """Adds what a call gives after what it reads, if it is one that `call` can make."""
    for child in ast.iter_child_nodes(node):
        # The name of a method alone says nothing.
        is_method = child is node.func and isinstance(child, ast.Attribute)
        add_values(child.value if is_method else child, frame, values)
    value = call(node, frame)
    if value is not MISSING:
        name = ast.unparse(node)
        if isinstance(node.func, ast.Attribute) and isinstance(node.func.value, ast.Call):
            name = name.removeprefix(ast.unparse(node.func.value))
        values[name if len(name) <= MAX_CHARS else name[:MAX_CHARS] + "…"] = shown(value)


def call(node, frame):
    """What a call of Python itself gives, if it cannot change anything."""
    if isinstance(node.func, ast.Attribute):
        owner = value_of(node.func.value, frame)
        function = getattr(owner, node.func.attr, None) if type(owner) in FIXED else None
    elif isinstance(node.func, ast.Name):
        function = SIMPLE_FUNCTIONS.get(node.func.id)
        if value_of(node.func, frame) is not MISSING:
            function = None
    else:
        function = None
    given = [value_of(arg, frame) for arg in node.args]
    named = {arg.arg: value_of(arg.value, frame) for arg in node.keywords}
    all_given = [*given, *named.values()]
    if function is None or None in named or not all(is_simple(value) for value in all_given):
        return MISSING
    # The width of a text can fill the memory with one number.
    is_method = isinstance(node.func, ast.Attribute)
    if is_method and any(type(value) is int and abs(value) > MAX_STEPS for value in all_given):
        return MISSING
    try:
        return function(*given, **named)
    except Exception:
        return MISSING


def is_simple(value):
    if type(value) is list:
        return all(type(part) in FIXED for part in value)
    return value is None or type(value) in FIXED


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
    if isinstance(node, ast.Call):
        return call(node, frame)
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
        is_inside = self.now and self.place["inside"]
        if frame is self.now and (event == "return" or event == "line" and not is_inside):
            self.now = None
        if event != "line":
            return self.on_step
        if self.now is None:
            self.place = self.places.get((os.path.normcase(path), frame.f_lineno))
            if self.place:
                self.now = frame
                self.runs += 1
                self.steps_of_one = 0
            if not self.place or not self.place["inside"]:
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
