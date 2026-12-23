"""Static scan for clippy lints that a removed comment can newly trigger.

usage: lintscan.py <base-commit> <file>...
Prints the findings in each file at the working tree that the same file at <base-commit> did not have.
Files are Rust, rustfmt-formatted. Lints: collapsible_if, collapsible_else_if, needless_else,
needless_if, if_same_then_else.
"""
import collections
import re
import subprocess
import sys

STR = re.compile(r'"(\\.|[^"\\])*"')
CHR = re.compile(r"'(\\.|[^'\\])'")
IF_HEAD = re.compile(r"^\s*(\}\s*else\s+)?if\b|^\s*\}\s*else\s*\{|^\s*else\s*\{")


def indent(s):
    return len(s) - len(s.lstrip(" "))


def scan_text(text):
    out = []
    L = text.split("\n")
    n = len(L)

    def close_of(i):
        """The line whose `}` closes the block that the `{` ending line i opens."""
        depth = 1
        for j in range(i + 1, n):
            code = CHR.sub("''", STR.sub('""', L[j]))
            code = code.split("//")[0]
            for ch in code:
                if ch == "{":
                    depth += 1
                elif ch == "}":
                    depth -= 1
                    if depth == 0:
                        return j
        return None

    def chain_end(j):
        """From the line that closes an `if` block, the line that closes its whole else chain."""
        while j is not None and L[j].strip().startswith("} else"):
            k = j
            while k < n and not L[k].strip().endswith("{"):
                k += 1
            j = close_of(k) if k < n else None
        return j

    def is_code(k):
        s = L[k].strip()
        return bool(s) and not s.startswith("//")

    for i, line in enumerate(L):
        s = line.strip()
        if not s.endswith("{") or s.startswith("//"):
            continue
        h = i
        while h > 0 and h > i - 12 and not IF_HEAD.match(L[h]) and not L[h - 1].strip().endswith((";", "{", "}")):
            h -= 1
        head = L[h].strip()
        ind = indent(L[h])
        is_if = re.match(r"^if\b", head) is not None
        is_else_block = h == i and re.match(r"^\}\s*else\s*\{$", s) is not None
        any_if = re.search(r"(^|[\s=(>])if\b", head) is not None
        end = close_of(i)
        if end is None:
            continue
        if any_if and L[end].strip().startswith("} else"):
            k = end
            while k < n and not L[k].strip().endswith("{"):
                k += 1
            e2 = close_of(k) if k < n else None
            if e2:
                a = [x.strip() for x in L[i + 1:end] if x.strip()]
                b = [x.strip() for x in L[k + 1:e2] if x.strip()]
                if a and a == b and not any(x.startswith("//") for x in a):
                    out.append((h + 1, "if_same_then_else"))
        if not (is_if or is_else_block):
            continue
        inside = [k for k in range(i + 1, end) if L[k].strip()]
        if not inside:
            tail = L[end].strip()
            if is_else_block and tail == "}":
                out.append((i + 1, "needless_else"))
            elif is_if and tail == "}":
                out.append((h + 1, "needless_if"))
            continue
        has_comment = any(L[k].strip().startswith("//") for k in inside)
        first = inside[0]
        if not has_comment and re.match(r"^if\b", L[first].strip()) and indent(L[first]) == ind + 4:
            k = first
            while k < end and not L[k].strip().endswith("{"):
                k += 1
            inner_first = close_of(k)
            inner_end = chain_end(inner_first)
            if inner_end is not None:
                rest = [m for m in range(inner_end + 1, end) if L[m].strip()]
                if not rest and L[end].strip() == "}":
                    if is_if and inner_first == inner_end:
                        out.append((h + 1, "collapsible_if"))
                    elif is_else_block:
                        out.append((i + 1, "collapsible_else_if"))
    return out


def comment_at(line):
    code = CHR.sub("''", STR.sub('""', line))
    at = code.find("//")
    if at < 0:
        return None
    text = code[at:]
    if text.startswith(("///", "//!")) or text.startswith("// SAFETY:"):
        return None
    return code[:at].strip(), text


def shielded(text):
    """Comments of the old text that sat where clippy looks for one: alone or with one statement in a
    block, between the arms of a short match, or inside a call or a literal."""
    out = []
    L = text.split("\n")
    n = len(L)

    def bare(k):
        found = comment_at(L[k])
        return found[0] if found else L[k].strip()

    def close_from(i):
        depth = 1
        for j in range(i + 1, n):
            for ch in CHR.sub("''", STR.sub('""', L[j])).split("//")[0]:
                if ch in "{[(":
                    depth += 1
                elif ch in "}])":
                    depth -= 1
                    if depth == 0:
                        return j
        return None

    for i in range(n):
        found = comment_at(L[i])
        if not found or not L[i].strip():
            continue
        ci = indent(L[i])
        o = i - 1
        while o >= 0 and not (L[o].strip() and indent(L[o]) < ci and bare(o).endswith(("{", "(", "["))):
            o -= 1
        if o < 0:
            continue
        head = bare(o)
        if re.match(r"^(pub(\([a-z ]+\))? )?(unsafe )?(async )?(const )?(fn|impl|mod|trait|struct|enum|union|extern)\b", head):
            continue
        end = close_from(o)
        if end is None or end <= i:
            continue
        inner = indent(L[o]) + 4
        starts = [k for k in range(o + 1, end) if indent(L[k]) == inner and bare(k) and bare(k)[0] not in ")}]"]
        is_match = re.search(r"(^|[\s=(])match\b", head) is not None and head.endswith("{")
        if is_match:
            arms = [k for k in starts if "=>" in L[k]]
            flat = all(re.search(r"=>\s*(true|false),?$", bare(k)) for k in arms) if arms else False
            if len(arms) <= 3 or flat:
                out.append((i + 1, "match", head, found[1]))
        elif len(starts) <= 1:
            kind = "empty" if not starts else "single"
            if head.endswith(("(", "[")):
                kind = "literal" if len(starts) <= 1 else kind
            out.append((i + 1, kind, head, found[1]))
    return out


def main():
    base = sys.argv[1]
    total = 0
    review = 0
    for p in sys.argv[2:]:
        try:
            now = open(p, encoding="utf-8").read().replace("\r\n", "\n")
        except OSError:
            continue
        r = subprocess.run(["git", "show", f"{base}:{p}"], capture_output=True)
        old = r.stdout.decode("utf-8", "replace").replace("\r\n", "\n") if r.returncode == 0 else ""
        NL = now.split("\n")
        OL = old.split("\n")
        had = collections.Counter((w, OL[ln - 1].strip()) for ln, w in scan_text(old)) if old else collections.Counter()
        for ln, w in scan_text(now):
            key = (w, NL[ln - 1].strip())
            if had[key] > 0:
                had[key] -= 1
                continue
            j = ln
            while j < len(NL) and not NL[j].strip():
                j += 1
            inner = NL[j].strip() if j < len(NL) else ""
            let = " [let]" if (" let " in NL[ln - 1] or inner.startswith("if let")) else ""
            print(f"{p}:{ln}: {w}{let} | {NL[ln - 1].strip()[:64]} || {inner[:56]}")
            total += 1
        kept = collections.Counter(found[1] for found in map(comment_at, NL) if found)
        for ln, kind, head, words in shielded(old) if old else []:
            if kept[words] > 0:
                kept[words] -= 1
                continue
            print(f"REVIEW {p}@{base[:9]}:{ln}: {kind} | {head[:60]} || {words[:60]}")
            review += 1
    print("NEW findings:", total, "in", len(sys.argv) - 2, "files")
    print("REVIEW sites:", review, "(a removed comment sat where clippy looks for one; read each)")


if __name__ == "__main__":
    main()
