#!/usr/bin/env bash
# Whisper -> CoreML/ANE (full encoder + decoder) via whisperkittools.
#
# RUNS ON: Linux or WSL2 (same environment as the Parakeet conversion).
#   env: pip install -r ../requirements/coreml-whisper.txt   (Argmax open tooling, MIT;
#        its own virtual environment, it cannot share the Parakeet one)
#
# WHEN YOU NEED THIS: only for a CUSTOM quantization variant or a fine-tune.
# For STOCK large-v3-turbo the converted CoreML model is already published open
# (argmaxinc/whisperkit-coreml) -- skip conversion and benchmark it straight on
# the Mac (it downloads the open model).
#
# This is the PARITY path (full enc+dec on ANE), the Whisper analog of our
# Parakeet conversion -- NOT whisper.cpp -DWHISPER_COREML (encoder-only).
set -euo pipefail

MODEL="${1:-openai/whisper-large-v3-turbo}"
OUT="${2:-./out/whisper_lv3turbo}"

REQUIREMENTS="$(dirname "$0")/../requirements/coreml-whisper.txt"
PINNED="$(sed -n 's/^whisperkit @ .*@\([0-9a-f]\{40\}\).*/\1/p' "$REQUIREMENTS")"

if ! command -v whisperkit-generate-model >/dev/null 2>&1; then
  echo "whisperkit-generate-model not found: pip install -r $REQUIREMENTS" >&2
  exit 1
fi

INSTALLED="$(python3 -c 'import importlib.metadata as m, json; print(json.loads(m.distribution("whisperkit").read_text("direct_url.json") or "{}").get("vcs_info", {}).get("commit_id", "unknown"))')"
if [ "$INSTALLED" != "$PINNED" ]; then
  echo "whisperkittools commit $INSTALLED installed, $PINNED required: pip install -r $REQUIREMENTS" >&2
  exit 1
fi

echo "[whisper-convert] model=$MODEL out=$OUT whisperkittools=$INSTALLED"
whisperkit-generate-model \
  --model-version "$MODEL" \
  --output-dir "$OUT"

# LEVER #2 (palettization) for Whisper: whisperkittools exposes per-encoder /
# per-decoder quantization (mixed-bit palettization) -- sweep it like Parakeet §3.
# e.g. add `--generate-quantized-variants` or `--allowed-nbits <n>`.

echo "[done] copy $OUT to the Mac and benchmark it there"
