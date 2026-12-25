#!/usr/bin/env bash
set -euo pipefail

# One-click model downloader for nsfwrs offline / Docker deployments.
# Usage:
#   ./scripts/download_models.sh [OPTIONS]
#
# Options:
#   --dir <PATH>     Target models directory (default: ./models or $NSFWRS_MODELS_DIR)
#   --vision         Download i3model.onnx (86 MB, default if no flag given)
#   --vision-all     Download i3model.onnx + m2model.onnx + model.onnx
#   --ocr            Download PP-OCRv5_mobile ONNX (21 MB) and generate rec_dict.txt
#   --asr            Download Qwen3-ASR-0.6B (1.8 GB)
#   --modern         Export marqo (22 MB) + freepik (331 MB) via scripts/export_models.py
#   --all            Download --vision --ocr --asr
#   -h, --help       Show this help message
#
# Mirrors:
#   HF_ENDPOINT=https://hf-mirror.com        # HuggingFace mirror (OCR & ASR)
#   NSFWRS_USE_CHINA_MIRROR=1                # Use ghproxy.cn for GitHub vision models
#   NSFWRS_GITHUB_MIRROR=https://...         # Custom GitHub mirror prefix

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
OUT_DIR="${NSFWRS_MODELS_DIR:-$ROOT/models}"
HF_BASE="${HF_ENDPOINT:-https://huggingface.co}"
HF_BASE="${HF_BASE%/}"

DO_VISION=0
DO_VISION_ALL=0
DO_OCR=0
DO_ASR=0
DO_MODERN=0

if [[ $# -eq 0 ]]; then
  DO_VISION=1
fi

while [[ $# -gt 0 ]]; do
  case "$1" in
    --dir)
      OUT_DIR="$2"
      shift 2
      ;;
    --vision)
      DO_VISION=1
      shift
      ;;
    --vision-all)
      DO_VISION=1
      DO_VISION_ALL=1
      shift
      ;;
    --ocr)
      DO_OCR=1
      shift
      ;;
    --asr)
      DO_ASR=1
      shift
      ;;
    --modern)
      DO_MODERN=1
      shift
      ;;
    --all)
      DO_VISION=1
      DO_OCR=1
      DO_ASR=1
      shift
      ;;
    -h|--help)
      sed -n '3,21p' "$0"
      exit 0
      ;;
    *)
      echo "Unknown option: $1" >&2
      exit 1
      ;;
  esac
done

mkdir -p "$OUT_DIR"

gh_url() {
  local raw="$1"
  if [[ -n "${NSFWRS_GITHUB_MIRROR:-}" ]]; then
    echo "${NSFWRS_GITHUB_MIRROR%/}/${raw}"
  elif [[ "${NSFWRS_USE_CHINA_MIRROR:-0}" == "1" ]]; then
    echo "https://ghproxy.cn/${raw}"
  else
    echo "$raw"
  fi
}

fetch() {
  local dest="$1"
  shift
  if [[ -s "$dest" ]]; then
    echo "[skip] $dest (already exists)"
    return 0
  fi
  local tmp="${dest}.part"
  mkdir -p "$(dirname "$dest")"
  for url in "$@"; do
    echo "[download] $url -> $dest"
    if curl -fL --retry 3 --retry-delay 2 -o "$tmp" "$url"; then
      mv -f "$tmp" "$dest"
      return 0
    fi
    rm -f "$tmp"
  done
  echo "[error] failed to download $dest" >&2
  return 1
}

if [[ "$DO_VISION" == "1" ]]; then
  echo "=== Vision baseline models ==="
  fetch "$OUT_DIR/i3model.onnx" \
    "$(gh_url https://github.com/HG-ha/nsfwrs/raw/main/model/i3model.onnx)" \
    "$(gh_url https://github.com/HG-ha/nsfwpy/raw/main/model/i3model.onnx)"
  if [[ "$DO_VISION_ALL" == "1" ]]; then
    fetch "$OUT_DIR/m2model.onnx" \
      "$(gh_url https://github.com/HG-ha/nsfwrs/raw/main/model/m2model.onnx)" \
      "$(gh_url https://github.com/HG-ha/nsfwpy/raw/main/model/m2model.onnx)"
    fetch "$OUT_DIR/model.onnx" \
      "$(gh_url https://github.com/HG-ha/nsfwrs/raw/main/model/model.onnx)" \
      "$(gh_url https://github.com/HG-ha/nsfwpy/raw/main/model/model.onnx)"
  fi
fi

if [[ "$DO_OCR" == "1" ]]; then
  echo "=== PP-OCRv5_mobile ONNX ==="
  OCR_DIR="$OUT_DIR/ppocrv5"
  fetch "$OCR_DIR/det.onnx" "${HF_BASE}/PaddlePaddle/PP-OCRv5_mobile_det_onnx/resolve/main/inference.onnx"
  fetch "$OCR_DIR/det.yml" "${HF_BASE}/PaddlePaddle/PP-OCRv5_mobile_det_onnx/resolve/main/inference.yml"
  fetch "$OCR_DIR/rec.onnx" "${HF_BASE}/PaddlePaddle/PP-OCRv5_mobile_rec_onnx/resolve/main/inference.onnx"
  fetch "$OCR_DIR/rec.yml" "${HF_BASE}/PaddlePaddle/PP-OCRv5_mobile_rec_onnx/resolve/main/inference.yml"
  if [[ ! -s "$OCR_DIR/rec_dict.txt" ]]; then
    echo "[extract] generating $OCR_DIR/rec_dict.txt from rec.yml..."
    python3 - "$OCR_DIR/rec.yml" "$OCR_DIR/rec_dict.txt" <<'PY'
import sys

yml_path, out_path = sys.argv[1], sys.argv[2]
chars = []
try:
    import yaml
    with open(yml_path, "r", encoding="utf-8") as f:
        data = yaml.safe_load(f) or {}
    chars = (data.get("PostProcess") or {}).get("character_dict") or []
except Exception:
    # Stdlib fallback parser for `character_dict:` YAML list (preserves full-width spaces like U+3000).
    in_dict = False
    base_indent = 0
    with open(yml_path, "r", encoding="utf-8") as f:
        for raw_line in f:
            line = raw_line.rstrip("\r\n")
            lstripped = line.lstrip(" ")
            stripped = line.strip()
            if not in_dict:
                if stripped == "character_dict:":
                    in_dict = True
                    base_indent = len(line) - len(lstripped)
                continue
            indent = len(line) - len(lstripped)
            if stripped and indent <= base_indent and not lstripped.startswith("-"):
                break
            if lstripped.startswith("- "):
                val = lstripped[2:]
                if len(val) >= 2 and val[0] == val[-1] and val[0] in ("'", '"'):
                    val = val[1:-1]
                    if val == "''":
                        val = "'"
                chars.append(val)

if not chars:
    raise SystemExit("Failed to extract character_dict from rec.yml")
with open(out_path, "w", encoding="utf-8") as f:
    for c in chars:
        f.write(f"{c}\n")
print(f"Wrote {len(chars)} characters to {out_path}")
PY
  else
    echo "[skip] $OCR_DIR/rec_dict.txt (already exists)"
  fi
fi

if [[ "$DO_ASR" == "1" ]]; then
  echo "=== Qwen3-ASR-0.6B (Apache-2.0) ==="
  ASR_DIR="$OUT_DIR/qwen3-asr-0.6b"
  mkdir -p "$ASR_DIR"
  for f in \
    config.json \
    generation_config.json \
    preprocessor_config.json \
    tokenizer_config.json \
    vocab.json \
    merges.txt \
    model.safetensors; do
    fetch "$ASR_DIR/$f" "${HF_BASE}/Qwen/Qwen3-ASR-0.6B/resolve/main/${f}"
  done
fi

if [[ "$DO_MODERN" == "1" ]]; then
  echo "=== Exporting Marqo & Freepik ONNX ==="
  python3 "$ROOT/scripts/export_models.py" --models marqo freepik --out-dir "$OUT_DIR"
fi

echo "Done! Models ready in: $OUT_DIR"
du -sh "$OUT_DIR" "$OUT_DIR"/* 2>/dev/null || true
