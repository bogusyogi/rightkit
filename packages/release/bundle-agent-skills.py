#!/usr/bin/env python3
"""Bundle a pinned release's agent skills into an app that runs an agent on a phone.

An agent embedded in a phone app has no installed skill pack. This build step copies the skills of
the release named in the app's lock file into the app bundle, so the embedded runtime finds them as
`<out>/<skill>/SKILL.md`.

Only skills that can run on a phone are copied. A skill is left out when its frontmatter declares
the `process-exec` effect (iOS starts no processes) or any `hostRequirements` (a CLI, a repository
graph or a third-party service, none of which exist on the phone). Only text files are copied
(Markdown, JSON, YAML, plain text): never scripts or binaries. `catalog.json` in the output lists
every skill of the release, with `runsOn: "phone"` or `runsOn: "computer"` and the reasons, so the
app can say what is not available on the phone.

The lock file is JSON: `repository`, `tag`, `commit`, `catalogSchema` (the `schema` of
catalog.json) and `catalogSource` (the catalog.json key that records the tag and commit).

Usage:
  bundle-agent-skills.py --lock FILE --out DIR [--source CHECKOUT] [--cache DIR]

Without `--source` the pinned commit is fetched (shallow) into the cache directory and reused on
later builds. With `--source`, that checkout is used and must be at the pinned commit. Standard
library only, so it runs from an Xcode build phase with the system Python.
"""
from __future__ import annotations

import argparse
import re
import json
import os
import shutil
import subprocess
import sys
from pathlib import Path

TEXT_SUFFIXES = {".md", ".json", ".yaml", ".yml", ".txt"}
SKIP_DIRS = {"evals", "tests", "fixtures", "node_modules", ".git"}
PHONE_BLOCKING_EFFECTS = {"process-exec"}


def fail(message: str) -> None:
    print(f"bundle-agent-skills: {message}", file=sys.stderr)
    sys.exit(1)


def git(*args: str, cwd: Path) -> str:
    result = subprocess.run(["git", *args], cwd=cwd, capture_output=True, text=True)
    if result.returncode != 0:
        fail(f"git {' '.join(args)} failed in {cwd}: {result.stderr.strip()}")
    return result.stdout.strip()


def fetch_pinned(lock: dict, cache: Path) -> Path:
    checkout = cache / lock["commit"]
    if (checkout / ".git").is_dir() and git("rev-parse", "HEAD", cwd=checkout) == lock["commit"]:
        return checkout
    if checkout.exists():
        shutil.rmtree(checkout)
    checkout.mkdir(parents=True)
    git("init", "-q", cwd=checkout)
    git("remote", "add", "origin", lock["repository"], cwd=checkout)
    git("fetch", "-q", "--depth", "1", "origin", lock["commit"], cwd=checkout)
    git("-c", "advice.detachedHead=false", "checkout", "-q", "FETCH_HEAD", cwd=checkout)
    return checkout


# The two lists that decide where a skill runs. A form of them this cannot read stops the bundle: passing it over
# would put the skill on the phone.
PLACEMENT_KEYS = ("effects", "hostRequirements")


def scalar(key: str | None, value: str) -> str:
    value = value.strip()
    if key in PLACEMENT_KEYS:
        value = re.sub(r"\s+#.*$", "", value)
        if value[:1] in ("[", "{", "&", "*", "!") or value[:1] in ('"', "'") and value[-1:] != value[:1]:
            fail(f"cannot read {key}: {value!r}; write it as a list of names")
    return value.strip("\"'")


def frontmatter(text: str) -> dict:
    lines = text.splitlines()
    if not lines or lines[0].strip() != "---":
        return {}
    out: dict = {}
    key = None
    for line in lines[1:]:
        if line.strip() == "---":
            break
        if not line.strip() or line.lstrip().startswith("#"):
            continue
        if not line.startswith((" ", "\t", "- ")) and ":" in line:
            key, _, value = line.partition(":")
            key = key.strip()
            value = value.strip()
            if key in PLACEMENT_KEYS:
                value = re.sub(r"(^|\s+)#.*$", "", value)
            inline = re.fullmatch(r"\[([^\[\]{}]*)\]", value)
            if value in ("", "|", ">"):
                if key in PLACEMENT_KEYS and value:
                    fail(f"cannot read {key}: {value!r}; write it as a list of names")
                out[key] = []
            elif inline:
                out[key] = [scalar(key, item) for item in inline.group(1).split(",") if item.strip()]
            else:
                out[key] = scalar(key, value)
        elif key is not None and line.strip().startswith("- ") and isinstance(out.get(key), list):
            out[key].append(scalar(key, line.strip()[2:]))
        elif key in PLACEMENT_KEYS:
            fail(f"cannot read {key} at {line.strip()!r}; write it as a list of names")
    return out


def placement(meta: dict) -> list[str]:
    reasons = []
    effects = meta.get("effects") or []
    if isinstance(effects, str):
        effects = [effects]  # one effect written without a list; its letters are not effects
    for effect in sorted(PHONE_BLOCKING_EFFECTS.intersection(effects)):
        reasons.append(f"needs the {effect} effect (iOS starts no processes)")
    for requirement in meta.get("hostRequirements") or []:
        reasons.append(f"needs {requirement}, which is not on the phone")
    return reasons


def copy_text_tree(src: Path, dst: Path) -> int:
    copied = 0
    for root, dirs, files in os.walk(src):
        dirs[:] = sorted(d for d in dirs if d not in SKIP_DIRS and not d.startswith("."))
        for name in sorted(files):
            path = Path(root) / name
            if path.suffix.lower() not in TEXT_SUFFIXES or path.is_symlink():
                continue
            target = dst / path.relative_to(src)
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(path, target)
            copied += 1
    return copied


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--lock", required=True, type=Path)
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--source", type=Path)
    parser.add_argument("--cache", type=Path, default=Path.home() / "Library/Caches/rightkit/agent-skills")
    args = parser.parse_args()

    lock = json.loads(args.lock.read_text())
    missing = [key for key in ("repository", "tag", "commit", "catalogSchema", "catalogSource") if not lock.get(key)]
    if missing:
        fail(f"{args.lock} has no {', '.join(missing)}")
    if args.source:
        checkout = args.source.resolve()
        head = git("rev-parse", "HEAD", cwd=checkout)
        if head != lock["commit"]:
            fail(f"{checkout} is at {head}, not the pinned {lock['tag']} ({lock['commit']})")
    else:
        checkout = fetch_pinned(lock, args.cache)

    skills_root = checkout / "skills"
    if not skills_root.is_dir():
        fail(f"{checkout} has no skills/ directory")

    out = args.out
    if out.exists():
        shutil.rmtree(out)
    out.mkdir(parents=True)

    catalog = []
    for skill_md in sorted(skills_root.glob("*/SKILL.md")):
        skill_dir = skill_md.parent
        meta = frontmatter(skill_md.read_text())
        name = meta.get("name") or skill_dir.name
        reasons = placement(meta)
        entry = {
            "name": name,
            "description": meta.get("description", ""),
            "runsOn": "computer" if reasons else "phone",
        }
        if reasons:
            entry["reasons"] = reasons
        else:
            entry["files"] = copy_text_tree(skill_dir, out / skill_dir.name)
        catalog.append(entry)

    shared = skills_root / "_shared"
    if shared.is_dir():
        copy_text_tree(shared, out / "_shared")
    license_file = checkout / "LICENSE"
    if license_file.is_file():
        shutil.copyfile(license_file, out / "LICENSE")

    phone = [entry["name"] for entry in catalog if entry["runsOn"] == "phone"]
    (out / "catalog.json").write_text(
        json.dumps(
            {
                "schema": lock["catalogSchema"],
                lock["catalogSource"]: {"tag": lock["tag"], "commit": lock["commit"]},
                "skills": catalog,
            },
            indent=2,
        )
        + "\n"
    )
    print(
        f"bundle-agent-skills: {lock['catalogSource']} {lock['tag']}: {len(phone)} of {len(catalog)} skills "
        f"bundled for the phone ({', '.join(phone)}) -> {out}"
    )


if __name__ == "__main__":
    main()
