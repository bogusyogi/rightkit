#!/usr/bin/env python3
from __future__ import annotations

import argparse
import json
import sys
import types
from pathlib import Path

HERE = Path(__file__).resolve().parent
COREML_DIR = HERE.parent / "coreml"

def load_canonical_norm():
    if "coremltools" not in sys.modules:
        class _Any:
            def __getattr__(self, _name):
                return _Any()

            def __call__(self, *_a, **_k):
                return _Any()

        stub = types.ModuleType("coremltools")
        stub.__getattr__ = lambda _name: _Any()
        sys.modules["coremltools"] = stub
    sys.path.insert(0, str(COREML_DIR))
    try:
        from pico_eval import norm
    except Exception as exc:
        sys.exit(f"cannot import norm() from {COREML_DIR/'pico_eval.py'}: {exc}")
    return norm

def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--corpus", required=True, help="canonical-eval dir")
    ap.add_argument("--hyps", required=True)
    ap.add_argument("--label", default="engine")
    ap.add_argument("--out")
    ap.add_argument("--report-corpus", required=True, help="corpus name the report states")
    args = ap.parse_args()

    from jiwer import wer

    norm = load_canonical_norm()

    corpus = Path(args.corpus).expanduser()
    truth = json.loads((corpus / "_scorer_private" / "id_to_truth.json").read_text())
    hyps = json.loads(Path(args.hyps).expanduser().read_text())

    errored = [h for h in hyps if h.get("error")]
    rows = []
    missing = []
    for h in hyps:
        if h.get("error"):
            continue
        clip = h.get("clip_id") or Path(h.get("wav", "")).stem
        entry = truth.get(clip)
        if entry is None:
            missing.append(clip)
            continue
        rows.append((entry["ground_truth"], h["hyp"], entry["group"], h))

    if not rows:
        sys.exit("no scorable pairs — check that hyps came from the canonical corpus")

    refs = [norm(gt) for gt, _, _, _ in rows]
    hypn = [norm(hy) for _, hy, _, _ in rows]
    overall = wer(refs, hypn)

    audio_s = sum(h["dur_s"] for _, _, _, h in rows)
    elapsed_s = sum(h["elapsed_s"] for _, _, _, h in rows)

    by_group: dict[str, list] = {}
    for r, hy, group, _ in zip(refs, hypn, [g for _, _, g, _ in rows], rows):
        by_group.setdefault(group, []).append((r, hy))

    print(f"engine       : {args.label}")
    print(f"corpus       : {json.loads((corpus/'corpus-lock.json').read_text())['name']}")
    print(f"clips scored : {len(rows)}  (errors: {len(errored)}, unmatched: {len(missing)})")
    print(f"OVERALL WER  : {overall*100:.2f}%")
    print(f"audio        : {audio_s/60:.1f} min")
    print(f"decode       : {elapsed_s/60:.1f} min  (RTF {elapsed_s/audio_s:.3f})")
    print("\nby group:")
    per_group = {}
    for group, pairs in sorted(by_group.items()):
        g = wer([r for r, _ in pairs], [h for _, h in pairs])
        per_group[group] = {"wer": g, "clips": len(pairs)}
        print(f"  {group:26s} {g*100:6.2f}%  ({len(pairs)} clips)")

    if args.out:
        out = Path(args.out).expanduser()
        out.parent.mkdir(parents=True, exist_ok=True)
        out.write_text(json.dumps({
            "engine": args.label,
            "corpus": args.report_corpus,
            "clips_scored": len(rows),
            "errors": len(errored),
            "unmatched": missing,
            "overall_wer": overall,
            "audio_seconds": audio_s,
            "decode_seconds": elapsed_s,
            "rtf": elapsed_s / audio_s if audio_s else None,
            "by_group": per_group,
        }, indent=2))
        print(f"\nwrote {out}")

if __name__ == "__main__":
    main()
