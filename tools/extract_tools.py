#!/usr/bin/env python3
"""Compile the /api/tools/* Flask handlers into tools.json and verify them against the originals."""
import ast
import json
import os
import re
import sys
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import MagicMock

ROOT = Path(__file__).resolve().parent.parent
SERVER = ROOT / "hexstrike_server.py"
OUT = ROOT / "tools" / "tools.json"
GOLDEN = ROOT / "tools" / "golden.json"
ROUTES = ROOT / "tools" / "routes.json"

EXEC_NAMES = ("execute_command", "execute_command_with_recovery")
ENVELOPE_KEYS = {"stdout", "stderr", "return_code", "success", "timed_out", "partial_results", "execution_time", "timestamp"}
COMPARE_OPS = {ast.Eq: "eq", ast.NotEq: "ne", ast.In: "in", ast.NotIn: "not_in", ast.Is: "is", ast.IsNot: "is_not",
               ast.Gt: "gt", ast.GtE: "ge", ast.Lt: "lt", ast.LtE: "le"}
SHELL_META = set("|&;<>()$`*?[")
WRAPPERS = {"sudo", "nohup", "env", "time"}
SHELL_BUILTINS = {"cd", "echo", "export", "set", "source", "test", "pwd", "true", "false", "exec", "eval", "printf", "unset", "wait"}


class Unsupported(Exception):
    pass


class Mismatch(Exception):
    pass


def to_json(v):
    if isinstance(v, (tuple, list)):
        return [to_json(x) for x in v]
    if isinstance(v, dict):
        return {str(k): to_json(x) for k, x in v.items()}
    if v is None or isinstance(v, (bool, int, float, str)):
        return v
    raise Unsupported(f"literal {v!r}")


class Compiler:
    def __init__(self, shared):
        self.shared = shared
        self.ops = []

    @property
    def env(self):
        return self.shared["env"]

    @property
    def params(self):
        return self.shared["params"]

    @property
    def builders(self):
        return self.shared["builders"]

    def literal(self, node):
        if isinstance(node, ast.Name) and node.id in self.shared["consts"]:
            return self.shared["consts"][node.id]
        try:
            return to_json(ast.literal_eval(node))
        except Exception:
            raise Unsupported(f"literal {ast.unparse(node)[:60]}")

    def is_param(self, node):
        if isinstance(node, ast.Subscript) and isinstance(node.value, ast.Name) and node.value.id == "params" \
                and isinstance(node.slice, ast.Constant) and isinstance(node.slice.value, str):
            self.params.setdefault(node.slice.value, {"default": None, "has_default": False})
            return [{"var": node.slice.value}]
        f = node.func
        if not (isinstance(f, ast.Attribute) and f.attr == "get" and isinstance(f.value, ast.Name)
                and f.value.id == "params" and node.args and not node.keywords
                and isinstance(node.args[0], ast.Constant) and isinstance(node.args[0].value, str)
                and len(node.args) <= 2):
            return None
        name = node.args[0].value
        default = self.literal(node.args[1]) if len(node.args) == 2 else None
        self.params.setdefault(name, {"default": default, "has_default": len(node.args) == 2})
        return [{"var": name}]

    def value(self, node):
        if isinstance(node, ast.Constant):
            if node.value == "":
                return []
            return [node.value] if isinstance(node.value, str) else [{"lit": to_json(node.value)}]
        if isinstance(node, ast.JoinedStr):
            parts = []
            for v in node.values:
                if isinstance(v, ast.Constant):
                    parts += [v.value] if v.value != "" else []
                elif isinstance(v, ast.FormattedValue):
                    if (v.conversion and v.conversion != -1) or v.format_spec is not None:
                        raise Unsupported("f-string conversion or format spec")
                    parts += self.value(v.value)
                else:
                    raise Unsupported("f-string part")
            return parts
        if isinstance(node, ast.BinOp) and isinstance(node.op, ast.Add):
            return self.value(node.left) + self.value(node.right)
        if isinstance(node, ast.Name):
            if node.id in self.env:
                if self.env[node.id] is None:
                    raise Unsupported(f"opaque name {node.id}")
                return self.env[node.id]
            if node.id in self.builders:
                return [{"var": node.id}]
            raise Unsupported(f"unknown name {node.id}")
        if isinstance(node, ast.Call) and isinstance(node.func, ast.Attribute) and node.func.attr == "replace" \
                and len(node.args) == 2 and all(isinstance(a, ast.Constant) and isinstance(a.value, str) for a in node.args):
            base = self.value(node.func.value)
            if len(base) == 1 and isinstance(base[0], dict) and "var" in base[0]:
                return [{**base[0], "replace": [[node.args[0].value, node.args[1].value]]}]
            raise Unsupported("replace on non-variable")
        if isinstance(node, ast.Call):
            param = self.is_param(node)
            if param is not None:
                return param
        if isinstance(node, (ast.List, ast.Tuple, ast.Dict)):
            return [{"lit": self.literal(node)}]
        raise Unsupported(f"expr {ast.unparse(node)[:70]}")

    def cond(self, t):
        if isinstance(t, ast.Name):
            return {"truthy": self.value(t)}
        if isinstance(t, ast.UnaryOp) and isinstance(t.op, ast.Not):
            return {"not": self.cond(t.operand)}
        if isinstance(t, ast.BoolOp):
            return {("and" if isinstance(t.op, ast.And) else "or"): [self.cond(v) for v in t.values]}
        if isinstance(t, ast.Call) and isinstance(t.func, ast.Name) and t.func.id in ("all", "any") and len(t.args) == 1 \
                and isinstance(t.args[0], (ast.List, ast.Tuple)):
            return {("and" if t.func.id == "all" else "or"): [self.cond(e) for e in t.args[0].elts]}
        if isinstance(t, ast.Compare) and len(t.ops) == 1 and type(t.ops[0]) in COMPARE_OPS:
            right = t.comparators[0]
            try:
                other = self.value(right)
            except Unsupported:
                other = [{"lit": self.literal(right)}]
            return {COMPARE_OPS[type(t.ops[0])]: [self.value(t.left), other]}
        raise Unsupported(f"cond {ast.unparse(t)[:70]}")

    def emit(self, op):
        self.ops.append(op)

    def block(self, stmts):
        sub = Compiler(self.shared)
        sub.compile(stmts)
        return sub.ops

    def compile(self, stmts):
        for s in stmts:
            self.stmt(s)

    def stmt(self, s):
        if isinstance(s, ast.Expr):
            if isinstance(s.value, ast.Constant):
                return
            if isinstance(s.value, ast.Call):
                if not self.is_log(s.value):
                    self.call_stmt(s.value)
                return
        elif isinstance(s, ast.Assign):
            self.assign(s)
            return
        elif isinstance(s, ast.AugAssign) and isinstance(s.op, ast.Add) and isinstance(s.target, ast.Name):
            self.augassign(s)
            return
        elif isinstance(s, ast.If):
            self.if_stmt(s)
            return
        elif isinstance(s, ast.Return):
            self.ret(s.value)
            return
        elif isinstance(s, ast.Pass):
            return
        raise Unsupported(f"stmt {ast.unparse(s)[:70]}")

    def is_log(self, call):
        f = call.func
        return (isinstance(f, ast.Attribute) and isinstance(f.value, ast.Name) and f.value.id == "logger") or (
            isinstance(f, ast.Name) and f.id == "print")

    def is_exec(self, node):
        return isinstance(node, ast.Call) and isinstance(node.func, ast.Name) and node.func.id in EXEC_NAMES

    def exec_op(self, call):
        name, args = call.func.id, call.args
        builder = self.builder_arg(args[1 if name == "execute_command_with_recovery" else 0])
        cache = [{"lit": True}]
        if name == "execute_command_with_recovery":
            if len(args) != 3:
                raise Unsupported("recovery call shape")
            return {"op": "exec", "kind": "recovery", "tool": self.literal(args[0]), "cache": cache, "cmd": builder}
        if not args or len(args) > 2:
            raise Unsupported("exec call shape")
        extra = {}
        for kw in call.keywords:
            if kw.arg == "use_cache":
                cache = self.value(kw.value)
            elif kw.arg == "timeout":
                extra["timeout"] = self.value(kw.value)
            else:
                raise Unsupported(f"exec kwargs {ast.unparse(call)[:60]}")
        if not call.keywords and len(args) == 2:
            cache = self.value(args[1])
        return {"op": "exec", "kind": "plain", "tool": None, "cache": cache, "cmd": builder, **extra}

    def builder_arg(self, node):
        if isinstance(node, ast.Name) and node.id in self.builders:
            return node.id
        raise Unsupported(f"exec argument {ast.unparse(node)[:60]}")

    def assign(self, s):
        if len(s.targets) != 1:
            raise Unsupported("multiple targets")
        t, v = s.targets[0], s.value
        if isinstance(t, ast.Name):
            name = t.id
            if name == "params":
                return
            if name == "result" and self.is_exec(v):
                self.emit(self.exec_op(v))
                return
            try:
                template = self.value(v)
            except Unsupported:
                if name in self.builders or name == "result":
                    raise
                self.env[name] = None
                return
            if name == "result":
                raise Unsupported("result assigned without exec")
            if len(template) == 1 and isinstance(template[0], dict) and "var" in template[0] and name not in self.builders:
                self.env[name] = template
                return
            self.builders.add(name)
            self.env.pop(name, None)
            self.emit({"op": "bset", "target": name, "text": template})
            return
        if (isinstance(t, ast.Subscript) and isinstance(t.value, ast.Name) and t.value.id == "result"
                and isinstance(t.slice, ast.Constant)):
            self.emit({"op": "result_set", "key": t.slice.value, "value": self.value(v)})
            return
        raise Unsupported(f"assign target {ast.unparse(t)[:60]}")

    def augassign(self, s):
        name, template = s.target.id, self.value(s.value)
        if name in self.builders:
            self.emit({"op": "badd", "target": name, "text": template})
            return
        if name in self.env and self.env[name] is not None:
            self.builders.add(name)
            merged = self.env.pop(name) + template
            self.emit({"op": "bset", "target": name, "text": merged})
            return
        raise Unsupported(f"{name} += without init")

    def if_stmt(self, s):
        then, other = self.block(s.body), self.block(s.orelse)
        alone = lambda ops: ops[0] if len(ops) == 1 and ops[0]["op"] == "exec" else None
        t_exec, e_exec = alone(then), alone(other)
        if t_exec and e_exec and {t_exec["kind"], e_exec["kind"]} == {"recovery", "plain"}:
            rec, plain = (t_exec, e_exec) if t_exec["kind"] == "recovery" else (e_exec, t_exec)
            self.emit({"op": "exec", "kind": "recovery", "tool": rec["tool"], "cache": plain["cache"],
                       "cmd": rec["cmd"], "recovery_cond": self.cond(s.test)})
            return
        if has_exec(then) or has_exec(other):
            raise Unsupported("exec inside a branch")
        self.emit({"op": "if", "cond": self.cond(s.test), "then": then, "else": other})

    def call_stmt(self, call):
        f, args = call.func, call.args
        if isinstance(f, ast.Attribute) and f.attr == "mkdir" and isinstance(f.value, ast.Call) \
                and isinstance(f.value.func, ast.Name) and f.value.func.id == "Path" and f.value.args:
            self.emit({"op": "mkdir", "path": self.value(f.value.args[0])})
            return
        if isinstance(f, ast.Attribute) and f.attr == "makedirs" and isinstance(f.value, ast.Name) \
                and f.value.id == "os" and args:
            self.emit({"op": "mkdir", "path": self.value(args[0])})
            return
        raise Unsupported(f"call {ast.unparse(call)[:70]}")

    def ret(self, node):
        if node is None:
            raise Unsupported("bare return")
        value, status = node, 200
        if isinstance(node, ast.Tuple) and len(node.elts) == 2 and isinstance(node.elts[1], ast.Constant) \
                and isinstance(node.elts[1].value, int):
            value, status = node.elts[0], node.elts[1].value
        if not (isinstance(value, ast.Call) and isinstance(value.func, ast.Name) and value.func.id == "jsonify"
                and len(value.args) == 1 and not value.keywords):
            raise Unsupported("return shape")
        arg = value.args[0]
        if isinstance(arg, ast.Name) and arg.id == "result":
            if status != 200:
                raise Unsupported("result with status")
            if not has_exec(self.ops):
                raise Unsupported("return result before exec")
            return
        if isinstance(arg, ast.Dict) and all(isinstance(k, ast.Constant) and isinstance(k.value, str) for k in arg.keys):
            self.emit({"op": "respond", "status": status,
                       "body": {k.value: self.value(v) for k, v in zip(arg.keys, arg.values)}})
            return
        raise Unsupported(f"return {ast.unparse(arg)[:60]}")


def has_exec(ops):
    return any(op["op"] == "exec" or (op["op"] == "if" and (has_exec(op["then"]) or has_exec(op["else"]))) for op in ops)


def module_consts(tree):
    consts = {}
    for node in tree.body:
        if isinstance(node, ast.Assign) and len(node.targets) == 1 and isinstance(node.targets[0], ast.Name):
            try:
                consts[node.targets[0].id] = to_json(ast.literal_eval(node.value))
            except Exception:
                pass
    return consts


def all_routes(tree):
    for node in ast.walk(tree):
        if not isinstance(node, ast.FunctionDef):
            continue
        for dec in node.decorator_list:
            if not (isinstance(dec, ast.Call) and isinstance(dec.func, ast.Attribute) and dec.func.attr == "route"
                    and dec.args and isinstance(dec.args[0], ast.Constant) and isinstance(dec.args[0].value, str)):
                continue
            methods = [e.value for kw in dec.keywords if kw.arg == "methods" and isinstance(kw.value, (ast.List, ast.Tuple))
                       for e in kw.value.elts] or ["GET"]
            yield {"path": dec.args[0].value, "methods": methods, "handler": node.name,
                   "line": node.lineno, "lines": node.end_lineno - node.lineno + 1}


def tool_routes(tree):
    for node in ast.walk(tree):
        if not isinstance(node, ast.FunctionDef):
            continue
        for dec in node.decorator_list:
            if not (isinstance(dec, ast.Call) and isinstance(dec.func, ast.Attribute) and dec.func.attr == "route" and dec.args):
                continue
            path = dec.args[0].value if isinstance(dec.args[0], ast.Constant) else None
            if isinstance(path, str) and path.startswith("/api/tools/"):
                methods = [kw.value for kw in dec.keywords if kw.arg == "methods"]
                method = methods[0].elts[0].value if methods and methods[0].elts else "GET"
                yield path[len("/api/tools/"):], method, node


def blank(route, method, reason, lines=None, fn=None):
    spec = {"route": route, "method": method, "tool": None, "manual": True, "manual_reason": reason, "shell": False}
    if fn is not None:
        spec["source_code"] = "\n".join(lines[fn.lineno - 1:fn.end_lineno])
    return spec


def has_status(stmts, code):
    return any(isinstance(s, ast.Constant) and s.value == code
               for s in ast.walk(ast.Module(body=stmts, type_ignores=[])))


def compile_handler(fn, consts, lines):
    try:
        body = fn.body
        if body and isinstance(body[0], ast.Expr) and isinstance(body[0].value, ast.Constant):
            body = body[1:]
        if len(body) == 1 and isinstance(body[0], ast.Try):
            t = body[0]
            if t.orelse or t.finalbody or not all(has_status(h.body, 500) for h in t.handlers):
                raise Unsupported("try shape")
            body = t.body
        c = Compiler({"env": {}, "params": {}, "builders": set(), "consts": consts})
        c.compile(body)
        indexes = [i for i, op in enumerate(c.ops) if op["op"] == "exec"]
        if len(indexes) != 1:
            raise Unsupported(f"{len(indexes)} top-level exec ops")
        i = indexes[0]
        return {"route": None, "method": "POST", "tool": None, "manual": False, "manual_reason": "", "shell": False,
                "params": c.params, "pre": c.ops[:i], "exec": c.ops[i], "post": c.ops[i + 1:]}
    except Unsupported as e:
        return blank(None, "POST", str(e), lines, fn)


class EvalError(Exception):
    pass


def val(parts, vars, builders):
    if not parts:
        return ""
    if len(parts) == 1 and isinstance(parts[0], dict):
        p = parts[0]
        if "var" in p:
            raw = vars[p["var"]] if p["var"] in vars else builders[p["var"]]
            if p.get("replace"):
                if raw is None:
                    raise EvalError("replace on None")
                for a, b in p["replace"]:
                    raw = str(raw).replace(a, b)
            return raw
        return p["lit"]
    return "".join(str(val([p], vars, builders)) if isinstance(p, dict) else p for p in parts)


def render(spec, payload):
    try:
        return render_inner(spec, payload), None
    except (EvalError, TypeError, KeyError, AttributeError, IndexError):
        return {"status": 500, "body": {"error": "Server error"}}, None


def render_inner(spec, payload):
    vars, builders = {}, {"command": ""}
    for name, meta in spec["params"].items():
        if name in payload:
            vars[name] = payload[name]
        elif meta["has_default"]:
            vars[name] = meta["default"]
        else:
            raise KeyError(name)
    out = {"mkdirs": [], "sets": []}

    def ev(c):
        k, v = next(iter(c.items()))
        if k == "truthy":
            return bool(val(v, vars, builders))
        if k == "not":
            return not ev(v)
        if k in ("and", "or"):
            return all(ev(x) for x in v) if k == "and" else any(ev(x) for x in v)
        a, b = (val(x, vars, builders) for x in v)
        return {"eq": lambda: a == b, "ne": lambda: a != b, "in": lambda: a in b, "not_in": lambda: a not in b,
                "is": lambda: a is b, "is_not": lambda: a is not b, "gt": lambda: a > b, "ge": lambda: a >= b,
                "lt": lambda: a < b, "le": lambda: a <= b}[k]()

    def run(ops):
        for op in ops:
            k = op["op"]
            if k == "bset":
                builders[op["target"]] = val(op["text"], vars, builders)
            elif k == "badd":
                builders[op["target"]] += val(op["text"], vars, builders)
            elif k == "mkdir":
                target = val(op["path"], vars, builders)
                if target is None:
                    raise TypeError("mkdir on None")
                out["mkdirs"].append(str(target))
            elif k == "result_set":
                out["sets"].append((op["key"], val(op["value"], vars, builders)))
            elif k == "if":
                r = run(op["then"] if ev(op["cond"]) else op["else"])
                if r is not None:
                    return r
            elif k == "respond":
                return ("respond", op["status"], {key: val(v, vars, builders) for key, v in op["body"].items()})
        return None

    r = run(spec["pre"])
    if r is not None:
        return {"status": r[1], "body": r[2]}
    ex = spec["exec"]
    recovery = ev(ex["recovery_cond"]) if "recovery_cond" in ex else ex["kind"] == "recovery"
    out["exec"] = {"kind": "recovery" if recovery else "plain", "tool": ex.get("tool") if recovery else None,
                   "command": builders[ex["cmd"]], "cache": val(ex["cache"], vars, builders),
                   "timeout": val(ex["timeout"], vars, builders) if "timeout" in ex else None}
    r = run(spec["post"])
    if r is not None:
        return {"status": r[1], "body": r[2]}
    return {"status": 200, **out}


def needs_shell(cmd):
    i, n, started = 0, len(cmd), False
    while i < n:
        c = cmd[i]
        if c in "'\"":
            started, i = True, i + 1
            while i < n and cmd[i] != c:
                i += 2 if c == '"' and cmd[i] == "\\" else 1
            if i >= n:
                return True
            i += 1
        elif c == "\\":
            i += 2
        elif c.isspace():
            if started:
                started = False
            i += 1
        else:
            if (c == "~" and not started) or c in SHELL_META:
                return True
            started, i = True, i + 1
    return False


def pick_tool(command):
    tokens = command.split()
    if not tokens:
        return None
    tool = tokens[0]
    if tool == "timeout":
        tool = next((t for t in tokens[1:] if not t.isdigit()), tool)
    elif tool in WRAPPERS:
        tool = tokens[1] if len(tokens) > 1 else tool
    return None if tool in SHELL_BUILTINS else tool


def truthy_value(d):
    if isinstance(d, bool):
        return not d
    if isinstance(d, (int, float)):
        return d + 1
    if isinstance(d, list):
        return ["ZQ1", "ZQ2"]
    if isinstance(d, dict):
        return {"ZQ": "1"}
    if isinstance(d, str) and d:
        return d if d.startswith(("-", "/")) else d + "ZQ"
    return "ZQ"


def falsy_value(d):
    if isinstance(d, bool):
        return False
    if isinstance(d, (int, float)):
        return 0
    if isinstance(d, list):
        return []
    if isinstance(d, dict):
        return {}
    return ""


def cases_for(params):
    names = list(params)
    all_set = {n: truthy_value(params[n]["default"]) for n in names}
    cases = [("defaults", {}), ("all_set", dict(all_set))]
    for n in names:
        for label, value in (("falsy", falsy_value(params[n]["default"])), ("null", None)):
            cases.append((f"{n}={label}", {**all_set, n: value}))
        cases.append((f"only_{n}", {n: all_set[n]}))
        cases.append((f"missing_{n}", {k: v for k, v in all_set.items() if k != n}))
    cases.append(("awkward", {n: 'a b"c\'d\\e' for n in names}))
    strings = [n for n in names if isinstance(params[n]["default"], str)]
    integers = [n for n in names if isinstance(params[n]["default"], int) and not isinstance(params[n]["default"], bool)]
    if strings:
        cases.append(("trap_unicode", {**all_set, **{n: "\u00f1\u20ac\U0001D11E\u00e9 x" for n in strings}}))
    for label, value in (("trap_negative", -7), ("trap_bool", True), ("trap_big", 2 ** 63), ("trap_float", 1.5)):
        if integers:
            cases.append((label, {**all_set, **{n: value for n in integers}}))
    return cases


class Fake:
    def __call__(self, *a, **k):
        return self

    def __getattr__(self, name):
        return self

    def __str__(self):
        return "<fake>"

    def __repr__(self):
        return "<fake>"

    def __format__(self, spec):
        return "<fake>"

    def __int__(self):
        return 0


def envelope():
    return {"stdout": "", "stderr": "", "return_code": 0, "success": True, "timed_out": False,
            "partial_results": False, "execution_time": 0.0, "timestamp": "T"}


def run_original(fn, payload):
    calls, mkdirs = [], []

    def record(kind, args, kwargs):
        calls.append((kind, args, kwargs))
        return envelope()

    def mkdir(path, *a, **k):
        mkdirs.append(str(path))

    def fake_path(target):
        if not isinstance(target, (str, os.PathLike)):
            raise TypeError(f"expected str, bytes or os.PathLike object, not {type(target).__name__}")
        return SimpleNamespace(mkdir=lambda *a, **k: mkdir(target))

    g = fn.__globals__
    g.update({"request": SimpleNamespace(json=payload), "jsonify": lambda x: x, "logger": MagicMock(),
              "execute_command": lambda *a, **k: record("plain", a, k),
              "execute_command_with_recovery": lambda *a, **k: record("recovery", a, k),
              "Path": fake_path,
              "os": SimpleNamespace(makedirs=mkdir, path=Fake())})
    for _ in range(15):
        try:
            return fn(), calls, mkdirs
        except NameError as e:
            found = re.search(r"name '(\w+)' is not defined", str(e))
            if not found:
                raise
            g[found.group(1)] = Fake()
    raise Mismatch("too many missing names")


def normalize_original(resp, calls, mkdirs):
    status, body = (200, resp) if isinstance(resp, dict) else (resp[1], resp[0])
    if status != 200:
        return {"status": status, "body": body}
    if len(calls) != 1:
        raise Mismatch(f"{len(calls)} exec calls")
    kind, args, kwargs = calls[0]
    if kind == "recovery":
        tool, command, cache = args[0], args[1], kwargs.get("use_cache", True)
    else:
        tool, command = None, args[0]
        cache = kwargs.get("use_cache", args[1] if len(args) > 1 else True)
    if not isinstance(command, str) or not all(isinstance(k, str) for k in body) or not isinstance(tool, (str, type(None))):
        raise Mismatch("non-string command, tool or body keys")
    return {"status": 200, "kind": kind, "tool": tool, "command": command, "cache": cache,
            "mkdirs": mkdirs, "timeout": kwargs.get("timeout"),
            "extra": {k: v for k, v in body.items() if k not in ENVELOPE_KEYS}}


def normalize_reference(r):
    if r["status"] != 200:
        return r
    return {"status": 200, "kind": r["exec"]["kind"], "tool": r["exec"]["tool"], "command": r["exec"]["command"],
            "cache": r["exec"]["cache"], "timeout": r["exec"]["timeout"],
            "mkdirs": r["mkdirs"], "extra": {k: v for k, v in r["sets"]}}


def jsonable(v):
    try:
        return json.loads(json.dumps(v, default=list))
    except Exception:
        return str(v)


def full_payload(spec):
    return {n: truthy_value(m["default"]) for n, m in spec["params"].items()}


def main():
    source = SERVER.read_text()
    lines = source.splitlines()
    tree = ast.parse(source)
    consts = module_consts(tree)
    specs, golden, manual, verified, failures = [], [], [], 0, []
    for route, method, fn in sorted(tool_routes(tree), key=lambda x: x[0]):
        spec = compile_handler(fn, consts, lines)
        spec["route"], spec["method"] = route, method
        if spec["manual"]:
            manual.append((route, spec["manual_reason"]))
            specs.append(spec)
            continue
        try:
            ns = {"__builtins__": __builtins__, **consts}
            exec(compile("\n".join(lines[fn.lineno - 1:fn.end_lineno]), f"<{route}>", "exec"), ns)
            first_command, shell = "", False
            for label, payload in cases_for(spec["params"]):
                expected = normalize_original(*run_original(ns[fn.name], payload))
                actual = normalize_reference(render(spec, payload)[0])
                same = actual["status"] == 500 if expected["status"] == 500 else expected == actual
                if not same:
                    raise Mismatch(f"[{label}] original={jsonable(expected)} reference={jsonable(actual)}")
                golden.append({"route": route, "params": payload, **jsonable(expected)})
                if expected["status"] == 200 and label != "awkward":
                    first_command = first_command or expected["command"]
                    shell = shell or needs_shell(expected["command"])
            spec["shell"] = shell
            spec["tool"] = pick_tool(first_command)
            verified += 1
        except Exception as e:
            message = f"{type(e).__name__}: {str(e)[:300]}"
            failures.append((route, message))
            spec = blank(route, method, message, lines, fn)
        specs.append(spec)
    OUT.write_text(json.dumps(specs, indent=1) + "\n")
    GOLDEN.write_text(json.dumps(golden, indent=0) + "\n")
    routes = sorted(all_routes(tree), key=lambda r: r["line"])
    ROUTES.write_text(json.dumps(routes, indent=1) + "\n")
    total = len(specs)
    print(f"python_routes={len(routes)} routes={total} verified={verified} manual={total - verified} "
          f"golden_cases={len(golden)} shell={sum(1 for s in specs if not s['manual'] and s['shell'])}")
    for route, reason in manual:
        print(f"  MANUAL  {route}: {reason[:110]}")
    for route, reason in failures:
        print(f"  MISMATCH {route}: {reason[:300]}")
    return 0 if not failures else 1


if __name__ == "__main__":
    sys.exit(main())
