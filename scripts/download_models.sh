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
#   --ocr            Download PP-OCRv5_mobile ONNX (21 MB) and rec_dict.txt
#   --asr            Download Qwen3-ASR-0.6B (1.8 GB)
#   --modern         Download pre-exported marqo (22 MB) + freepik (331 MB) ONNX (falls back to export_models.py)
#   --guard          Download text guard ONNX bundles (YuFeng-XGuard-Reason-0.6B FP16 + prompt-injection-cjk-small)
#   --all            Download --vision --ocr --asr
#   --source <MODE>  Primary source: modelscope (default) or upstream (GitHub/HuggingFace)
#   -h, --help       Show this help message
#
# Mirrors:
#   NSFWRS_MODELSCOPE_BASE=https://modelscope.cn/models/yiminger/content-guard-models/resolve/master
#   HF_ENDPOINT=https://hf-mirror.com        # HuggingFace mirror fallback (OCR & ASR)
#   NSFWRS_USE_CHINA_MIRROR=1                # Use ghproxy.cn for GitHub vision fallback
#   NSFWRS_GITHUB_MIRROR=https://...         # Custom GitHub mirror prefix

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
OUT_DIR="${NSFWRS_MODELS_DIR:-$ROOT/models}"
MS_BASE="${NSFWRS_MODELSCOPE_BASE:-https://modelscope.cn/models/yiminger/content-guard-models/resolve/master}"
MS_BASE="${MS_BASE%/}"
HF_BASE="${HF_ENDPOINT:-https://huggingface.co}"
HF_BASE="${HF_BASE%/}"
MODEL_SOURCE="${NSFWRS_MODEL_SOURCE:-modelscope}"

DO_VISION=0
DO_VISION_ALL=0
DO_OCR=0
DO_ASR=0
DO_MODERN=0
DO_GUARD=0

if [[ $# -eq 0 ]]; then
  DO_VISION=1
fi

while [[ $# -gt 0 ]]; do
  case "$1" in
    --dir)
      [[ $# -ge 2 ]] || { echo "Missing argument for --dir" >&2; exit 1; }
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
    --guard)
      DO_GUARD=1
      shift
      ;;
    --source)
      [[ $# -ge 2 ]] || { echo "Missing argument for --source" >&2; exit 1; }
      MODEL_SOURCE="$2"
      shift 2
      ;;
    --all)
      DO_VISION=1
      DO_OCR=1
      DO_ASR=1
      shift
      ;;
    -h|--help)
      sed -n '3,26p' "$0"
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
  mkdir -p "$(dirname "$dest")"
  local tmp
  tmp="$(mktemp "$(dirname "$dest")/.download.XXXXXX")"
  for url in "$@"; do
    echo "[download] $url -> $dest"
    if curl -fL --proto '=https' --proto-redir '=https' --max-redirs 5 --connect-timeout 15 --max-time 600 --retry 3 --retry-delay 2 -o "$tmp" "$url"; then
      chmod 0644 "$tmp"
      mv -f "$tmp" "$dest"
      return 0
    fi
    rm -f "$tmp"
    tmp="$(mktemp "$(dirname "$dest")/.download.XXXXXX")"
  done
  rm -f "$tmp"
  echo "[error] failed to download $dest" >&2
  return 1
}

verify_guard_meta_sha256() {
  local dir="$1"
  local meta="$dir/guard_meta.json"
  [[ -s "$meta" ]] || return 0
  python3 - "$dir" "$meta" <<'PY'
import hashlib, json, sys
from pathlib import Path

d = Path(sys.argv[1])
meta = json.loads(Path(sys.argv[2]).read_text(encoding="utf-8"))
files = meta.get("files") or {}
for fname, info in files.items():
    p = d / fname
    exp = str(info.get("sha256") or "").strip().lower()
    if not p.is_file() or not exp:
        continue
    h = hashlib.sha256()
    with p.open("rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    got = h.hexdigest()
    if got != exp:
        p.unlink(missing_ok=True)
        raise SystemExit(f"SHA-256 mismatch for {fname}: expected {exp}, got {got}")
    print(f"[sha256 ok] {fname}")
PY
}

fetch_ms_or_upstream() {
  local dest="$1"
  local ms_rel="$2"
  shift 2
  if [[ "$MODEL_SOURCE" == "upstream" ]]; then
    fetch "$dest" "$@" "${MS_BASE}/${ms_rel}"
  else
    fetch "$dest" "${MS_BASE}/${ms_rel}" "$@"
  fi
}

if [[ "$DO_VISION" == "1" ]]; then
  echo "=== Vision baseline models ==="
  fetch_ms_or_upstream "$OUT_DIR/i3model.onnx" "vision/i3model.onnx" \
    "$(gh_url https://github.com/HG-ha/nsfwrs/raw/main/model/i3model.onnx)" \
    "$(gh_url https://github.com/HG-ha/nsfwpy/raw/main/model/i3model.onnx)"
  if [[ "$DO_VISION_ALL" == "1" ]]; then
    fetch_ms_or_upstream "$OUT_DIR/m2model.onnx" "vision/m2model.onnx" \
      "$(gh_url https://github.com/HG-ha/nsfwrs/raw/main/model/m2model.onnx)" \
      "$(gh_url https://github.com/HG-ha/nsfwpy/raw/main/model/m2model.onnx)"
    fetch_ms_or_upstream "$OUT_DIR/model.onnx" "vision/model.onnx" \
      "$(gh_url https://github.com/HG-ha/nsfwrs/raw/main/model/model.onnx)" \
      "$(gh_url https://github.com/HG-ha/nsfwpy/raw/main/model/model.onnx)"
  fi
fi

if [[ "$DO_OCR" == "1" ]]; then
  echo "=== PP-OCRv5_mobile ONNX ==="
  OCR_DIR="$OUT_DIR/ppocrv5"
  fetch_ms_or_upstream "$OCR_DIR/det.onnx" "ocr/ppocrv5/det.onnx" "${HF_BASE}/PaddlePaddle/PP-OCRv5_mobile_det_onnx/resolve/main/inference.onnx"
  fetch_ms_or_upstream "$OCR_DIR/det.yml" "ocr/ppocrv5/det.yml" "${HF_BASE}/PaddlePaddle/PP-OCRv5_mobile_det_onnx/resolve/main/inference.yml"
  fetch_ms_or_upstream "$OCR_DIR/rec.onnx" "ocr/ppocrv5/rec.onnx" "${HF_BASE}/PaddlePaddle/PP-OCRv5_mobile_rec_onnx/resolve/main/inference.onnx"
  fetch_ms_or_upstream "$OCR_DIR/rec.yml" "ocr/ppocrv5/rec.yml" "${HF_BASE}/PaddlePaddle/PP-OCRv5_mobile_rec_onnx/resolve/main/inference.yml"
  if [[ ! -s "$OCR_DIR/rec_dict.txt" ]] && [[ "$MODEL_SOURCE" != "upstream" ]]; then
    fetch "$OCR_DIR/rec_dict.txt" "${MS_BASE}/ocr/ppocrv5/rec_dict.txt" || true
  fi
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
    fetch_ms_or_upstream "$ASR_DIR/$f" "asr/qwen3-asr-0.6b/${f}" "${HF_BASE}/Qwen/Qwen3-ASR-0.6B/resolve/main/${f}"
  done
fi

if [[ "$DO_MODERN" == "1" ]]; then
  echo "=== Modern Vision ONNX (Marqo Apache-2.0 & Freepik MIT) ==="
  if [[ "$MODEL_SOURCE" != "upstream" ]]; then
    fetch "$OUT_DIR/marqo-nsfw-384.onnx" "${MS_BASE}/vision/marqo-384.onnx" || true
    fetch "$OUT_DIR/marqo-nsfw-384.json" "${MS_BASE}/vision/marqo-384.json" || true
    fetch "$OUT_DIR/freepik-nsfw-448.onnx" "${MS_BASE}/vision/freepik-448.onnx" || true
    fetch "$OUT_DIR/freepik-nsfw-448.json" "${MS_BASE}/vision/freepik-448.json" || true
  fi
  if [[ ! -s "$OUT_DIR/marqo-nsfw-384.onnx" || ! -s "$OUT_DIR/freepik-nsfw-448.onnx" ]]; then
    echo "[fallback] exporting via scripts/export_models.py..."
    python3 "$ROOT/scripts/export_models.py" --models marqo freepik --out-dir "$OUT_DIR"
  fi
fi

if [[ "$DO_GUARD" == "1" ]]; then
  echo "=== Text Guard ONNX (YuFeng-XGuard-Reason-0.6B FP16 risk_logsumexp & prompt-injection-guard-cjk-small) ==="
  YF_DIR="$OUT_DIR/guard/yufeng-xguard-0.6b-onnx"
  if [[ "$MODEL_SOURCE" == "upstream" ]]; then
    echo "[info] upstream mode: exporting YuFeng-XGuard-Reason-0.6B via scripts/export_yufeng_onnx.py..."
    python3 "$ROOT/scripts/export_yufeng_onnx.py" --out-dir "$YF_DIR" --dtype fp16
  else
    for f in model.onnx model.onnx.data tokenizer.json tokenizer_config.json special_tokens_map.json guard_meta.json LICENSE README.md; do
      fetch "$YF_DIR/$f" "${MS_BASE}/guard/yufeng-xguard-0.6b-onnx/${f}"
    done
    verify_guard_meta_sha256 "$YF_DIR"
  fi
  PI_DIR="$OUT_DIR/guard/prompt-injection-cjk-small"
  pi_onnx_files=(model_quantized.onnx)
  if [[ "${NSFWRS_INJECTION_DOWNLOAD_FP32:-0}" == "1" ]]; then
    pi_onnx_files+=(model.onnx)
  fi
  for f in "${pi_onnx_files[@]}" tokenizer.json tokenizer_config.json special_tokens_map.json config.json LICENSE README.md; do
    fetch_ms_or_upstream "$PI_DIR/$f" "guard/prompt-injection-cjk-small/${f}" \
      "${HF_BASE}/CheezOne/prompt-injection-guard-cjk-small/resolve/main/$(if [[ "$f" == *.onnx ]]; then echo "onnx/${f}"; else echo "${f}"; fi)"
  done
fi

echo "Done! Models ready in: $OUT_DIR"
du -sh "$OUT_DIR" "$OUT_DIR"/* 2>/dev/null || true
