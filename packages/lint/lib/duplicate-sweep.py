#!/usr/bin/env python3
"""RightKit duplicate sweep.

Lists every `rightkit-*` package a Cargo workspace depends on and looks for
local code that still duplicates it:

  * item level: a local `fn` / `struct` / `enum` / `trait` definition with the
    same name as a `pub` item of an adopted package, classified by body
    similarity (DUPLICATE / SIMILAR / NAME ONLY);
  * file level: a local source file whose text is a copy of a package file of
    the same name (this also catches copies of items that are not `pub`
    upstream, which the item pass cannot see);
  * crate level: local crates that are pure re-export shims, and local crates
    that share a name stem with a RightKit package but still hold code.

Run:  rightkit-lint duplicates [--root <dir>] [--workspace <dir>]
Prints a Markdown report. Exit code 1 when a DUPLICATE item or a copied file is
found, 0 otherwise.

Options:
  --root <dir>          the repository root (default: the current directory).
  --workspace <dir>     the Cargo workspace, relative to the root (default: the root).
  --crate-prefix <p>    a prefix local package names carry, ignored when name
                        stems are compared.
  --transitive   also scan RightKit packages that are only in Cargo.lock
                 (pulled in by another RightKit package, not named by a
                 workspace manifest).

Python 3.11+, standard library only. It reads files; it never builds anything.
"""

import argparse
import difflib
import glob
import os
import re
import sys
import tomllib

REPO = os.getcwd()
ENGINE = REPO
WORKSPACE = ""
CRATE_PREFIX = ""
REGISTRY_GLOBS = [os.path.join(os.path.expanduser("~"), ".cargo", "registry", "src", "*")]
REGISTRY_GLOBS += [os.path.join(h, "registry", "src", "*") for h in [os.environ.get("CARGO_HOME", "")] if h]
REGISTRY_GLOBS += [os.path.join(d, "*") for d in os.environ.get("RIGHTKIT_SWEEP_SRC", "").split(os.pathsep) if d]

MIN_NAME_LEN = 8
GENERIC_NAMES = {
    "new", "default", "from_str", "Error", "Config", "Options", "Builder",
    "is_empty", "to_string", "as_string", "into_inner", "as_bytes", "from_bytes",
    "to_bytes", "with_capacity", "from_iter", "into_iter", "try_from", "from_slice",
    "to_owned", "as_slice", "to_vec", "contains", "serialize", "deserialize",
    "from_json", "to_json", "from_value", "to_value", "from_path", "as_path",
    "to_path_buf", "into_string", "is_valid", "validate", "from_env", "builder",
}
DUP_RATIO = 0.8
SIM_RATIO = 0.5
DUP_MIN_LINES = 5
GENERIC_FILES = {"lib.rs", "main.rs", "mod.rs"}


_LEX = re.compile(
    r"""
      (?P<line>//[^\n]*)
    | (?P<block>/\*)
    | (?P<raw>(?<![A-Za-z0-9_])b?r(?P<hashes>\#*)")
    | (?P<str>(?<![A-Za-z0-9_])b?"(?:[^"\\]|\\.)*")
    | (?P<chr>(?<![A-Za-z0-9_])b?'(?:[^'\\\n]|\\(?:x[0-9a-fA-F]{2}|u\{[0-9a-fA-F_]+\}|.))')
    """,
    re.X | re.S,
)


def _blank(s):
    return re.sub(r"[^\n]", " ", s)


def lex(text):
    code, mask = [], []
    pos = 0
    n = len(text)
    while pos < n:
        m = _LEX.search(text, pos)
        if not m:
            break
        start, end = m.start(), m.end()
        code.append(text[pos:start])
        mask.append(text[pos:start])
        kind = m.lastgroup if m.lastgroup != "hashes" else "raw"
        if kind == "block":
            depth, i = 1, end
            while depth and i < n:
                a = text.find("/*", i)
                b = text.find("*/", i)
                if b == -1:
                    i = n
                    break
                if a != -1 and a < b:
                    depth += 1
                    i = a + 2
                else:
                    depth -= 1
                    i = b + 2
            end = i
            code.append(_blank(text[start:end]))
            mask.append(_blank(text[start:end]))
        elif kind == "line":
            code.append(_blank(text[start:end]))
            mask.append(_blank(text[start:end]))
        elif kind == "raw":
            closer = '"' + m.group("hashes")
            j = text.find(closer, end)
            end = n if j == -1 else j + len(closer)
            lit = text[start:end]
            code.append(lit)
            mask.append('"' + _blank(lit[1:-1]) + '"' if len(lit) >= 2 else _blank(lit))
        else:
            lit = text[start:end]
            code.append(lit)
            q = lit.index('"') if kind == "str" else lit.index("'")
            mask.append(lit[: q + 1] + _blank(lit[q + 1 : -1]) + lit[-1])
        pos = end
    code.append(text[pos:])
    mask.append(text[pos:])
    return "".join(code), "".join(mask)


_HEADER = re.compile(r"\b(?:(fn|struct|enum|trait|mod)\s+(?:r#)?([A-Za-z_]\w*)|(impl)\b)")
_ATTR = re.compile(r"#!?\[(?:[^\[\]]|\[(?:[^\[\]]|\[[^\[\]]*\])*\])*\]")
_PREFIX_OK = re.compile(
    r"""^\s*(?:(?P<vis>pub(?:\s*\([^)]*\))?)\s+)?
        (?:(?:default|const|async|unsafe|auto|extern(?:\s*"[^"]*")?)\s+)*$""",
    re.X,
)
_TEST_CFG = re.compile(r"cfg\s*\(\s*(?:all\s*\(\s*)?test\b")
_TEST_ATTR = re.compile(r"#\[\s*(?:\w+::)*test\b|#\[\s*(?:\w+::)*bench\b")
_DELIMS = re.compile(r"[(){};\[\]]")
_TOKEN = re.compile(r"[A-Za-z_]\w*|\d[\w.]*|\"(?:[^\"\\]|\\.)*\"|'(?:[^'\\]|\\.)*'|\S", re.S)


class Item:
    __slots__ = ("kind", "name", "line", "public", "owner", "ctx", "is_test",
                 "sig", "body", "path", "rel", "_tok", "_sig_tok", "nlines", "gates", "path_pub")

    def tokens(self):
        if self._tok is None:
            self._tok = tokenize(self.body)
        return self._tok

    def sig_tokens(self):
        if self._sig_tok is None:
            toks = tokenize(self.sig)
            out, i = [], 0
            while i < len(toks):
                if toks[i] == "pub":
                    i += 1
                    if i < len(toks) and toks[i] == "(":
                        while i < len(toks) and toks[i] != ")":
                            i += 1
                        i += 1
                    continue
                out.append(toks[i])
                i += 1
            self._sig_tok = out
        return self._sig_tok

    def label(self):
        if self.owner:
            return "%s %s::%s" % (self.kind, self.owner, self.name)
        return "%s %s" % (self.kind, self.name)


_FEATURE = re.compile(r'feature\s*=\s*"([^"]+)"')


def feature_gates(attrs):
    out = []
    for a in re.findall(r"#\[\s*cfg\s*\((.*?)\)\s*\]", attrs, re.S):
        positive = re.sub(r"not\s*\([^()]*\)", " ", a)
        names = tuple(sorted(set(_FEATURE.findall(positive))))
        if names:
            out.append(("any" if re.match(r"\s*any\s*\(", a) else "all", names))
    return tuple(out)


def tokenize(text):
    toks = _TOKEN.findall(text)
    out = []
    for i, t in enumerate(toks):
        if t == "," and i + 1 < len(toks) and toks[i + 1] in ")]}":
            continue
        out.append(t)
    return out


def norm_lines(text):
    return [" ".join(l.split()) for l in text.splitlines() if l.strip()]


def scan(path, rel):
    try:
        with open(path, encoding="utf-8", errors="replace") as fh:
            text = fh.read()
    except OSError:
        return [], set(), []
    code, mask = lex(text)

    match = {}
    stack = []
    for m in re.finditer(r"[{}]", mask):
        if m.group() == "{":
            stack.append(m.start())
        elif stack:
            match[stack.pop()] = m.start()

    line_starts = [0]
    for m in re.finditer(r"\n", text):
        line_starts.append(m.end())

    def line_of(pos):
        lo, hi = 0, len(line_starts) - 1
        while lo < hi:
            mid = (lo + hi + 1) // 2
            if line_starts[mid] <= pos:
                lo = mid
            else:
                hi = mid - 1
        return lo + 1

    items = []
    test_children = set()
    mod_decls = []
    containers = []
    skip_until = -1

    for m in _HEADER.finditer(mask):
        kw_pos = m.start()
        if kw_pos < skip_until:
            continue
        kind = m.group(1) or "impl"
        name = m.group(2)
        prev = max(mask.rfind(";", 0, kw_pos), mask.rfind("{", 0, kw_pos), mask.rfind("}", 0, kw_pos))
        raw_prefix = mask[prev + 1 : kw_pos]
        attrs = " ".join(code[prev + 1 + a.start() : prev + 1 + a.end()] for a in _ATTR.finditer(raw_prefix))
        pm = _PREFIX_OK.match(_ATTR.sub(" ", raw_prefix))
        if not pm:
            continue
        vis = pm.group("vis")
        public = vis == "pub"

        depth = 0
        open_pos = term = None
        for d in _DELIMS.finditer(mask, m.end()):
            c = d.group()
            if c in "([":
                depth += 1
            elif c in ")]":
                depth -= 1
            elif depth <= 0:
                if c == "{":
                    open_pos = d.start()
                    break
                if c == ";":
                    term = d.start()
                    break
                if c == "}":
                    break
        while containers and containers[-1][0] < kw_pos:
            containers.pop()
        parent = containers[-1] if containers else None
        in_test = bool(parent and parent[3])
        is_test = in_test or bool(_TEST_CFG.search(attrs)) or bool(_TEST_ATTR.search(attrs))
        gates = (parent[4] if parent else ()) + feature_gates(attrs)

        if kind == "mod":
            if open_pos is None:
                if is_test or name in ("tests", "test"):
                    test_children.add(name)
                inline = tuple(c[2] for c in containers if c[1] == "mod")
                mod_decls.append((inline, name, public, gates))
                continue
            close = match.get(open_pos)
            if close is None:
                continue
            containers.append((close, "mod", name, is_test or name in ("tests", "test"), gates))
            continue

        if kind == "impl":
            if open_pos is None or open_pos not in match:
                continue
            header = " ".join(mask[m.end() : open_pos].split())
            header = re.sub(r"^<[^{]*?>\s+(?=[A-Za-z_&(\[*!])", "", header) if header.startswith("<") else header
            is_trait_impl = bool(re.search(r"\bfor\b(?!\s*<)", header))
            self_ty = header.split(" where ")[0]
            if is_trait_impl:
                self_ty = re.split(r"\bfor\b(?!\s*<)", self_ty)[-1]
            tm = re.search(r"([A-Za-z_]\w*)\s*(?:<.*)?$", self_ty.strip())
            owner = tm.group(1) if tm else "?"
            containers.append((match[open_pos], "trait_impl" if is_trait_impl else "impl", owner, is_test, gates))
            continue

        owner = ""
        ctx = "module"
        if parent and parent[1] in ("impl", "trait_impl", "trait"):
            owner = parent[2]
            ctx = parent[1]
        if open_pos is not None and open_pos in match:
            close = match[open_pos]
            body = code[open_pos + 1 : close]
            sig = code[kw_pos:open_pos]
            end = close
        elif term is not None and kind == "struct" and "(" in mask[m.end() : term]:
            p = mask.index("(", m.end(), term)
            body = code[p:term]
            sig = code[kw_pos:p]
            end = term
        else:
            continue
        if kind == "fn":
            skip_until = end
        elif kind == "trait":
            containers.append((end, "trait", name, is_test, gates))
        it = Item()
        it.kind, it.name, it.line, it.public = kind, name, line_of(kw_pos), public
        it.owner, it.ctx, it.is_test = owner, ctx, is_test
        it.sig, it.body, it.path, it.rel = sig, body, path, rel
        it._tok = it._sig_tok = None
        it.nlines = len(norm_lines(body))
        it.gates = gates
        items.append(it)
    globs = set(re.findall(r"\bpub\s+use\s+(?:(?:self|crate|super)\s*::\s*)*([A-Za-z_]\w*)\s*::\s*\*\s*;", mask))
    mod_decls = [(inl, n, pub or n in globs, g) for inl, n, pub, g in mod_decls]
    for m in re.finditer(r'\binclude!\s*\(\s*"', mask):
        q = code.find('"', m.end())
        if q != -1:
            mod_decls.append((None, code[m.end():q], True, ()))
    return items, test_children, mod_decls


def load_toml(path):
    with open(path, "rb") as fh:
        return tomllib.load(fh)


def dep_tables(manifest):
    for sec in ("dependencies", "build-dependencies", "dev-dependencies"):
        if sec in manifest:
            yield sec, manifest[sec]
    for _cfg, tgt in sorted(manifest.get("target", {}).items()):
        for sec in ("dependencies", "build-dependencies", "dev-dependencies"):
            if sec in tgt:
                yield sec, tgt[sec]


def discover():
    ws = load_toml(os.path.join(ENGINE, "Cargo.toml"))
    ws_deps = ws.get("workspace", {}).get("dependencies", {})

    def resolve(key, spec, via_ws=True):
        if isinstance(spec, str):
            return key, spec
        if spec.get("workspace") and via_ws and key in ws_deps:
            return resolve(key, ws_deps[key], False)
        return spec.get("package", key), spec.get("version", "")

    lock = load_toml(os.path.join(ENGINE, "Cargo.lock"))
    locked = {}
    for p in lock.get("package", []):
        if p["name"].startswith("rightkit-"):
            locked.setdefault(p["name"], []).append(p["version"])

    def pick_version(name, req):
        vs = sorted(locked.get(name, []))
        want = req.lstrip("=^~ ").strip()
        if want in vs:
            return want
        if len(vs) == 1:
            return vs[0]
        cand = [v for v in vs if v.startswith(want)]
        return (cand or vs or [want or "?"])[-1]

    crates = []
    for kind in ("crates", "bins"):
        for mpath in sorted(glob.glob(os.path.join(ENGINE, kind, "*", "Cargo.toml"))):
            d = os.path.dirname(mpath)
            man = load_toml(mpath)
            crates.append((os.path.basename(d), man.get("package", {}).get("name", os.path.basename(d)), d, kind, man))

    pkgs = {}
    def pkg(name, req):
        e = pkgs.get(name)
        if e is None:
            e = pkgs[name] = {"name": name, "version": pick_version(name, req), "users": {},
                              "aliases": set(), "origin": "direct", "features": set(),
                              "default": False}
        return e

    def note_features(e, key, spec):
        specs = [spec]
        if isinstance(spec, dict) and spec.get("workspace") and key in ws_deps:
            specs.append(ws_deps[key])
        default = True
        for sp in specs:
            if isinstance(sp, dict):
                e["features"].update(sp.get("features", []))
                if sp.get("default-features") is False:
                    default = False
        e["default"] = e["default"] or default

    for key, spec in sorted(ws_deps.items()):
        name, req = resolve(key, spec, False)
        if name.startswith("rightkit-"):
            e = pkg(name, req)
            if key != name:
                e["aliases"].add(key)
    for dname, _pname, _d, _kind, man in crates:
        for sec, table in dep_tables(man):
            for key, spec in sorted(table.items()):
                name, req = resolve(key, spec)
                if not name.startswith("rightkit-"):
                    continue
                e = pkg(name, req)
                if key != name:
                    e["aliases"].add(key)
                note_features(e, key, spec)
                is_dev = sec == "dev-dependencies"
                e["users"][dname] = e["users"].get(dname, True) and is_dev
    for _dname, _pname, _d, _kind, man in crates:
        for vals in man.get("features", {}).values():
            for v in vals:
                if "/" in v:
                    dep, feat = v.split("/", 1)
                    dep = dep.rstrip("?")
                    for e in pkgs.values():
                        if dep == e["name"] or dep in e["aliases"]:
                            e["features"].add(feat)
    for name in sorted(locked):
        if name not in pkgs:
            e = pkg(name, "")
            e["origin"] = "transitive"

    roots = sorted({r for g in REGISTRY_GLOBS for r in glob.glob(g)})
    for e in pkgs.values():
        e["src"] = None
        for r in roots:
            cand = os.path.join(r, "%s-%s" % (e["name"], e["version"]), "src")
            if os.path.isdir(cand):
                e["src"] = cand
                break
        e["known_features"] = False
        if e["src"]:
            try:
                table = load_toml(os.path.join(os.path.dirname(e["src"]), "Cargo.toml")).get("features", {})
            except (OSError, tomllib.TOMLDecodeError):
                table = None
            if table is not None:
                e["known_features"] = True
                on = set(e["features"])
                if e["default"]:
                    on.add("default")
                todo = list(on)
                while todo:
                    for v in table.get(todo.pop(), []):
                        if "/" not in v and not v.startswith("dep:") and v not in on:
                            on.add(v)
                            todo.append(v)
                e["features"] = on
    return crates, pkgs


def rust_files(root):
    out = []
    for dirpath, dirnames, filenames in os.walk(root):
        dirnames[:] = sorted(d for d in dirnames if d != "target")
        for f in sorted(filenames):
            if f.endswith(".rs"):
                out.append(os.path.join(dirpath, f))
    return out


def is_test_path(rel):
    parts = rel.replace("\\", "/").split("/")
    if any(p in ("tests", "test", "benches", "examples", "fixtures", "testdata") for p in parts[:-1]):
        return True
    base = parts[-1]
    return (base in ("tests.rs", "test.rs", "test_support.rs", "testing.rs")
            or base.endswith("_tests.rs") or base.endswith("_test.rs") or base.startswith("test_"))


def scan_tree(src_root, rel_base):
    files = rust_files(src_root)
    scanned = {}
    test_files = set()
    children = {}
    for f in files:
        rel = os.path.relpath(f, rel_base).replace(os.sep, "/")
        items, test_children, mod_decls = scan(f, rel)
        scanned[f] = (rel, items)
        d = os.path.dirname(f)
        stem = os.path.splitext(os.path.basename(f))[0]
        sub = d if stem in ("lib", "main", "mod") else os.path.join(d, stem)
        for child in test_children:
            test_files.add(os.path.join(sub, child + ".rs"))
            test_files.add(os.path.join(sub, child) + os.sep)
        for inline, name, public, gates in mod_decls:
            if inline is None:
                children.setdefault(f, []).append(((os.path.normpath(os.path.join(d, name)),), public, gates))
                continue
            base = os.path.join(sub, *inline)
            children.setdefault(f, []).append(
                ((os.path.join(base, name + ".rs"), os.path.join(base, name, "mod.rs")), public, gates))
    file_info = {}
    todo = [(os.path.join(src_root, r), True, ()) for r in ("lib.rs", "main.rs")]
    while todo:
        f, pub, gates = todo.pop()
        if f in file_info or f not in scanned:
            continue
        file_info[f] = (pub, gates)
        for cands, cpub, cgates in children.get(f, []):
            for c in cands:
                todo.append((c, pub and cpub, gates + cgates))
    for f in files:
        pub, gates = file_info.get(f, (False, ()))
        for it in scanned[f][1]:
            it.gates = gates + it.gates
            it.path_pub = pub
    out_items, out_files = [], []
    for f in files:
        rel, items = scanned[f]
        if is_test_path(os.path.relpath(f, src_root)):
            continue
        if f in test_files or any(f.startswith(t) for t in test_files if t.endswith(os.sep)):
            continue
        out_files.append((f, rel))
        out_items.extend(i for i in items if not i.is_test)
    return out_items, out_files


def ratio(a, b):
    if not a and not b:
        return 1.0
    sm = difflib.SequenceMatcher(None, a, b, autojunk=False)
    if sm.real_quick_ratio() < SIM_RATIO or sm.quick_ratio() < SIM_RATIO:
        return min(sm.quick_ratio(), SIM_RATIO - 0.01)
    return sm.ratio()


def chunks(text):
    flat = " ".join(tokenize(text))
    return [c for c in re.split(r"(?<=[;{}])\s", flat) if c]


def file_chunks(path, cache={}):
    if path not in cache:
        with open(path, encoding="utf-8", errors="replace") as fh:
            code, _ = lex(fh.read())
        cache[path] = (chunks(code), len(norm_lines(code)))
    return cache[path]


def stem_tokens(name):
    return [t for t in re.split(r"[-_]", name) if t]


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--transitive", action="store_true",
                    help="also scan RightKit packages that only appear in Cargo.lock")
    ap.add_argument("--root", default=".", help="repository root")
    ap.add_argument("--workspace", default="", help="Cargo workspace, relative to the root")
    ap.add_argument("--crate-prefix", default="", help="prefix of local package names")
    args = ap.parse_args()
    global REPO, ENGINE, WORKSPACE, CRATE_PREFIX
    REPO = os.path.abspath(args.root)
    WORKSPACE = args.workspace.replace("\\", "/").strip("/")
    if WORKSPACE == ".":
        WORKSPACE = ""
    ENGINE = os.path.join(REPO, WORKSPACE) if WORKSPACE else REPO
    CRATE_PREFIX = args.crate_prefix
    at = WORKSPACE + "/" if WORKSPACE else ""

    crates, pkgs = discover()
    adopted = [p for p in sorted(pkgs.values(), key=lambda p: p["name"])
               if p["origin"] == "direct" or args.transitive]
    lock_only = [p for p in sorted(pkgs.values(), key=lambda p: p["name"]) if p["origin"] == "transitive"]

    pkg_index = {}
    pkg_files = {}
    missing = []
    for p in adopted:
        p["n_public"] = 0
        if not p["src"]:
            missing.append(p)
            continue
        base = os.path.dirname(os.path.dirname(p["src"]))
        items, files = scan_tree(p["src"], base)
        pkg_files[p["name"]] = files
        reexported = set()
        for f, _rel in files:
            with open(f, encoding="utf-8", errors="replace") as fh:
                _code, fmask = lex(fh.read())
            for u in re.findall(r"\bpub\s+use\b[^;]*;", fmask):
                reexported.update(re.findall(r"[A-Za-z_]\w*", u))
        p["reexported"] = reexported
        for it in items:
            if not it.public or it.ctx in ("trait_impl", "trait"):
                continue
            p["n_public"] += 1
            if len(it.name) < MIN_NAME_LEN or it.name in GENERIC_NAMES:
                continue
            pkg_index.setdefault((it.kind, it.name), []).append((p, it))

    local_items = []
    local_files = {}
    excluded_trait_impl = 0
    for dname, _pname, d, _kind, _man in crates:
        src = os.path.join(d, "src")
        if not os.path.isdir(src):
            local_files[dname] = []
            continue
        items, files = scan_tree(src, REPO)
        local_files[dname] = files
        for it in items:
            if it.ctx in ("trait_impl", "trait"):
                if (it.kind, it.name) in pkg_index:
                    excluded_trait_impl += 1
                continue
            local_items.append((dname, it))

    findings = []
    counts = {"DUPLICATE": 0, "SIMILAR": 0, "NAME ONLY": 0, "SHORT MATCH": 0}
    for dname, it in local_items:
        cands = pkg_index.get((it.kind, it.name))
        if not cands:
            continue
        best = None
        for p, pit in cands:
            if it.owner != pit.owner:
                continue
            r = ratio(it.tokens(), pit.tokens())
            key = (r, it.owner == pit.owner, os.path.basename(it.rel) == os.path.basename(pit.rel),
                   dname in p["users"], -len(p["name"]), pit.rel, -pit.line)
            if best is None or key > best[0]:
                best = (key, r, p, pit)
        if best is None:
            counts["NAME ONLY"] += 1
            continue
        _, r, p, pit = best
        long_enough = min(it.nlines, pit.nlines) >= DUP_MIN_LINES
        if r >= DUP_RATIO and long_enough:
            cls = "DUPLICATE"
        elif r >= SIM_RATIO and long_enough:
            cls = "SIMILAR"
        elif r >= DUP_RATIO:
            cls = "SHORT MATCH"
        else:
            cls = "NAME ONLY"
        counts[cls] += 1
        if cls != "NAME ONLY":
            findings.append((cls, r, dname, it, p, pit))
    order = {"DUPLICATE": 0, "SIMILAR": 1, "SHORT MATCH": 2}
    findings.sort(key=lambda f: (order[f[0]], f[3].rel, f[3].line, f[3].name))

    by_base = {}
    for pname in sorted(pkg_files):
        for f, rel in pkg_files[pname]:
            by_base.setdefault(os.path.basename(f), []).append((pname, f, rel))
    by_item = {}
    for cls, _r, _dname, it, p, pit in findings:
        if cls == "DUPLICATE":
            by_item.setdefault(it.path, set()).add((p["name"], pit.path, pit.rel))
    file_findings = []
    for dname in sorted(local_files):
        for f, rel in local_files[dname]:
            base = os.path.basename(f)
            cands = set(by_item.get(f, ()))
            if base not in GENERIC_FILES:
                cands.update(by_base.get(base, []))
            if not cands:
                continue
            la, ln = file_chunks(f)
            if ln < 20:
                continue
            best = None
            for pname, pf, prel in sorted(cands):
                pa, pn = file_chunks(pf)
                r = ratio(la, pa)
                if best is None or r > best[0]:
                    best = (r, pname, prel, pn)
            if best and best[0] >= SIM_RATIO:
                file_findings.append((best[0], dname, rel, ln, best[2], best[3], best[1]))
    file_findings.sort(key=lambda f: (-(f[0] >= DUP_RATIO), f[2]))
    file_copies = [f for f in file_findings if f[0] >= DUP_RATIO]

    ident_pkg = {}
    for p in pkgs.values():
        ident_pkg[p["name"].replace("-", "_")] = p["name"]
        for a in p["aliases"]:
            ident_pkg[a.replace("-", "_")] = p["name"]
    shim_re = re.compile(r"^\s*pub\s+use\s+(?:::)?([A-Za-z_]\w*)\b[^;]*;\s*$", re.S)
    crate_rows = []
    for dname, pname, d, kind, man in crates:
        files = rust_files(os.path.join(d, "src")) if os.path.isdir(os.path.join(d, "src")) else []
        total_lines = 0
        code_lines = 0
        only_reexports = bool(files)
        reexports = {}
        for f in files:
            with open(f, encoding="utf-8", errors="replace") as fh:
                text = fh.read()
            total_lines += text.count("\n") + (1 if text and not text.endswith("\n") else 0)
            code, mask = lex(text)
            code_lines += len(norm_lines(code))
            stmts = [s for s in re.split(r"(?<=[;{}])", _ATTR.sub(" ", mask)) if s.strip()]
            for s in stmts:
                m = shim_re.match(s)
                if m and m.group(1) in ident_pkg:
                    name = ident_pkg[m.group(1)]
                    reexports[name] = reexports.get(name, 0) + 1
                else:
                    only_reexports = False
        stems = []
        mine = stem_tokens(dname)
        mine2 = stem_tokens(re.sub("^" + re.escape(CRATE_PREFIX), "", pname))
        for p in sorted(pkgs.values(), key=lambda p: p["name"]):
            theirs = stem_tokens(p["name"])[1:]
            for cand in (mine, mine2):
                k = min(len(cand), len(theirs))
                if k and (cand[-k:] == theirs[-k:]) and (len(cand) == k or len(theirs) == k):
                    if p not in stems:
                        stems.append(p)
        crate_rows.append({"dir": dname, "kind": kind, "files": len(files), "lines": total_lines,
                           "code_lines": code_lines, "shim": only_reexports and bool(reexports),
                           "reexports": reexports, "stems": stems})

    out = []
    w = out.append
    w("# RightKit duplicate sweep")
    w("")
    w("Generated by `rightkit-lint duplicates`%s. Scope: `%sCargo.toml`, "
      "`%scrates/*`, `%sbins/*` and `%sCargo.lock`; package sources from "
      "`~/.cargo/registry/src/*/`, `$CARGO_HOME/registry/src/*/` and each `$RIGHTKIT_SWEEP_SRC/*/`. Test code (`tests/` directories, `#[cfg(test)]` modules, "
      "`#[test]` functions) is left out on both sides."
      % (" --transitive" if args.transitive else "", at, at, at, at))
    w("")
    w("## Adopted RightKit packages (%d)" % len(adopted))
    w("")
    w("| Package | Version | Imported as | Local crates that depend on it | Public items |")
    w("|---|---|---|---|---|")
    for p in adopted:
        users = ", ".join("%s%s" % (u, " (dev)" if dev else "") for u, dev in sorted(p["users"].items()))
        if not users:
            users = "none (only in Cargo.lock)" if p["origin"] == "transitive" else "none (workspace entry only)"
        alias = ", ".join("`%s`" % a.replace("-", "_") for a in sorted(p["aliases"])) or "-"
        n = str(p["n_public"]) if p["src"] else "source not found"
        w("| `%s` | %s | %s | %s | %s |" % (p["name"], p["version"], alias, users, n))
    w("")
    if not args.transitive and lock_only:
        w("%d more RightKit packages are in `Cargo.lock` only (dependencies of the packages above), "
          "not scanned item by item without `--transitive`: %s."
          % (len(lock_only), ", ".join("`%s` %s" % (p["name"], p["version"]) for p in lock_only)))
        w("")

    def pkg_ref(p, pit):
        return "`%s-%s/%s:%d`" % (p["name"], p["version"], pit.rel.split("/", 1)[1], pit.line)

    def pkg_reach(p, pit):
        if pit.path_pub:
            reach = "pub path"
        elif (pit.owner or pit.name) in p["reexported"]:
            reach = "re-exported"
        else:
            reach = "private module"
        gates = []
        for mode, names in pit.gates:
            if mode == "any":
                on = any(n in p["features"] for n in names)
            else:
                on = all(n in p["features"] for n in names)
            g = "%s: %s" % ("\\|".join(names) if mode == "any" else "+".join(names), "on" if on else "OFF")
            if g not in gates:
                gates.append(g)
        return reach + ("; feature " + ", ".join(gates) if gates else "")

    def row_tail(dname, it, p, pit):
        return "%s | %s | %s" % (
            "same" if it.sig_tokens() == pit.sig_tokens() else "differs",
            "yes" if dname in p["users"] else "no", pkg_reach(p, pit))

    w("## Item findings")
    w("")
    w("A row is a local definition whose name and kind match a `pub` item of an adopted package "
      "(a method only matches a method of a type with the same name). "
      "Similarity compares the two bodies token by token, comments and layout removed. "
      "`DUPLICATE`: similarity >= %.1f and both bodies >= %d lines. `SIMILAR`: %.1f to %.1f, same "
      "length rule. `Sig` says whether the two signatures are token-identical. `Dep` says whether "
      "the local crate names the package in its own manifest. `Package item reach`: `pub path` "
      "means every module from the package root to the item is `pub`; `re-exported` means a "
      "`pub use` in the package names it; a feature marked `OFF` is one no workspace manifest "
      "turns on, so the item is not compiled into this build today."
      % (DUP_RATIO, DUP_MIN_LINES, SIM_RATIO, DUP_RATIO))
    w("")
    main_rows = [f for f in findings if f[0] in ("DUPLICATE", "SIMILAR")]
    if main_rows:
        w("| Class | Item | Local file:line | Package file:line | Similarity | Lines (local/package) | Sig | Dep | Package item reach |")
        w("|---|---|---|---|---|---|---|---|---|")
        for cls, r, dname, it, p, pit in main_rows:
            w("| %s | `%s` | `%s:%d` | %s | %.2f | %d/%d | %s |" % (
                cls, it.label(), it.rel, it.line, pkg_ref(p, pit), r, it.nlines, pit.nlines,
                row_tail(dname, it, p, pit)))
    else:
        w("No DUPLICATE or SIMILAR item.")
    w("")
    w("- DUPLICATE: %d" % counts["DUPLICATE"])
    w("- SIMILAR: %d" % counts["SIMILAR"])
    w("- SHORT MATCH (similarity >= %.1f, a body under %d lines): %d"
      % (DUP_RATIO, DUP_MIN_LINES, counts["SHORT MATCH"]))
    w("- NAME ONLY (different code that shares a name: similarity < %.1f, a method of a "
      "different type, or a body under %d lines that is not a short match; not listed): %d"
      % (SIM_RATIO, DUP_MIN_LINES, counts["NAME ONLY"]))
    w("- Left out: %d local trait methods that share a name with a package item "
      "(a trait method is written per implementer and cannot be imported)." % excluded_trait_impl)
    w("")
    summary = {}
    for cls, _r, dname, _it, p, _pit in findings:
        summary.setdefault((p["name"], dname), [0, 0, 0, 0])[order[cls]] += 1
    for f in file_copies:
        summary.setdefault((f[6], f[1]), [0, 0, 0, 0])[3] += 1
    if summary:
        w("### Findings by package and local crate")
        w("")
        w("| Package | Local crate | Depends on it | DUPLICATE | SIMILAR | SHORT MATCH | Copied files |")
        w("|---|---|---|---|---|---|---|")
        for (pname, dname), c in sorted(summary.items()):
            w("| `%s` | %s | %s | %d | %d | %d | %d |" % (
                pname, dname, "yes" if dname in pkgs[pname]["users"] else "no", c[0], c[1], c[2], c[3]))
        w("")
    short = [f for f in findings if f[0] == "SHORT MATCH"]
    if short:
        w("### Short matches")
        w("")
        w("| Item | Local file:line | Package file:line | Similarity | Lines (local/package) | Sig | Dep | Package item reach |")
        w("|---|---|---|---|---|---|---|---|")
        for cls, r, dname, it, p, pit in short:
            w("| `%s` | `%s:%d` | %s | %.2f | %d/%d | %s |" % (
                it.label(), it.rel, it.line, pkg_ref(p, pit), r, it.nlines, pit.nlines,
                row_tail(dname, it, p, pit)))
        w("")

    w("## File-level copies")
    w("")
    w("Each local source file of 20 code lines or more is compared with the package files of the "
      "same file name (`lib.rs`, `main.rs` and `mod.rs` are not paired by name) and with any "
      "package file that holds a DUPLICATE of one of its items. Whole files are compared, tests "
      "included. This also finds copies of items that are not `pub` in the package. "
      "`COPY`: similarity >= %.1f, `SIMILAR`: %.1f to %.1f." % (DUP_RATIO, SIM_RATIO, DUP_RATIO))
    w("")
    if file_findings:
        w("| Class | Local file | Code lines | Package file | Code lines | Similarity |")
        w("|---|---|---|---|---|---|")
        for r, dname, rel, ln, prel, pn, pname in file_findings:
            ver = pkgs[pname]["version"]
            w("| %s | `%s` | %d | `%s-%s/%s` | %d | %.2f |" % (
                "COPY" if r >= DUP_RATIO else "SIMILAR", rel, ln, pname, ver, prel.split("/", 1)[1], pn, r))
    else:
        w("No local file resembles a package file of the same name.")
    w("")

    w("## Shadow crates")
    w("")
    shims = [c for c in crate_rows if c["shim"]]
    if shims:
        w("Pure re-export shims (fine): " + ", ".join(
            "`%s%s/%s` (SHIM, %d re-exports)" % (at, c["kind"], c["dir"], sum(c["reexports"].values())) for c in shims) + ".")
    else:
        w("SHIM: no local crate consists only of `pub use rightkit_...` re-exports.")
    w("")
    renamed = [p for p in adopted if p["aliases"]]
    if renamed:
        w("Packages imported under %s through a Cargo rename, with no local crate "
          "left behind: " % ("a `%s*` name" % CRATE_PREFIX if CRATE_PREFIX else "another name") + ", ".join("`%s` as `%s`" % (p["name"], "`, `".join(sorted(p["aliases"])))
                                      for p in renamed) + ".")
        w("")
    stem_rows = [c for c in crate_rows if c["stems"]]
    unadopted_copies = []
    if stem_rows:
        w("Local crates that share a name stem with a RightKit package and still hold code:")
        w("")
        w("| Local crate | Files | Lines | Code lines | RightKit package | Depends on it | `pub use` of it | Files that copy a package file |")
        w("|---|---|---|---|---|---|---|---|")
        for c in stem_rows:
            for p in c["stems"]:
                dep = "yes" if c["dir"] in p["users"] else ("no (Cargo.lock only)" if p["origin"] == "transitive" else "no")
                if p["name"] in pkg_files:
                    copies = [(f[2], f[0]) for f in file_copies if f[1] == c["dir"] and f[6] == p["name"]]
                elif p["src"]:
                    _items, pfiles = scan_tree(p["src"], os.path.dirname(os.path.dirname(p["src"])))
                    pby = {}
                    for pf, _prel in pfiles:
                        pby.setdefault(os.path.basename(pf), []).append(pf)
                    copies = []
                    for f, rel in local_files.get(c["dir"], []):
                        base = os.path.basename(f)
                        if base in GENERIC_FILES or base not in pby:
                            continue
                        la, ln = file_chunks(f)
                        if ln < 20:
                            continue
                        r = max(ratio(la, file_chunks(pf)[0]) for pf in pby[base])
                        if r >= DUP_RATIO:
                            copies.append((rel, r))
                    unadopted_copies.append((c["dir"], p["name"], len(copies)))
                else:
                    copies = []
                if len(copies) > 6:
                    cell = "%d files, similarity %.2f to %.2f" % (
                        len(copies), min(r for _f, r in copies), max(r for _f, r in copies))
                else:
                    cell = ", ".join("`%s` (%.2f)" % (os.path.basename(f), r) for f, r in copies) or "none"
                w("| `%s%s/%s` | %d | %d | %d | `%s` %s | %s | %d | %s |" % (
                    at, c["kind"], c["dir"], c["files"], c["lines"], c["code_lines"], p["name"], p["version"],
                    dep, c["reexports"].get(p["name"], 0), cell))
        w("")
    else:
        w("No local crate shares a name stem with a RightKit package.")
        w("")

    w("## Verdict")
    w("")
    n_dup = counts["DUPLICATE"]
    n_copy = len(file_copies)
    incomplete = " INCOMPLETE: source not found for %s." % ", ".join(
        "%s-%s" % (p["name"], p["version"]) for p in missing) if missing else ""
    if n_dup or n_copy:
        w("FAIL: %d adopted packages swept; %d DUPLICATE item(s) and %d copied file(s) remain "
          "(%d SIMILAR, %d short matches, %d name-only).%s"
          % (len(adopted), n_dup, n_copy, counts["SIMILAR"], counts["SHORT MATCH"], counts["NAME ONLY"], incomplete))
    else:
        w("PASS: %d adopted packages swept; no DUPLICATE item and no copied file "
          "(%d SIMILAR, %d short matches, %d name-only).%s"
          % (len(adopted), counts["SIMILAR"], counts["SHORT MATCH"], counts["NAME ONLY"], incomplete))
    extra = [u for u in unadopted_copies if u[2]]
    if extra:
        w = lambda line, _at=out.index("## Verdict"): out.insert(_at, line)
        w("")
        w("Not counted in the verdict (the package is in `Cargo.lock` only, no workspace manifest "
          "names it, so it is not an adopted capability yet): " + "; ".join(
              "local crate `%s` has %d file(s) that copy `%s`" % (u[0], u[2], u[1]) for u in extra)
          + ". Run with `--transitive` for the item-level list.")
    sys.stdout.write("\n".join(out) + "\n")
    return 1 if (n_dup or n_copy) else 0


if __name__ == "__main__":
    sys.exit(main())
