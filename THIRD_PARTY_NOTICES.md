# Third-Party Notices & Model Provenance

`nsfwrs` itself is licensed under the **MIT License** (see `LICENSE`).

## Optional Models

| Model | File | Upstream | License | Notes |
| --- | --- | --- | --- | --- |
| `marqo` | `marqo-nsfw-384.onnx` | `Marqo/nsfw-image-detection-384` | **Apache 2.0** | Export locally via `scripts/export_models.py` (saves `config.json` & `README.md` snapshot) |
| `freepik` | `freepik-nsfw-448.onnx` | `Freepik/nsfw_image_detector` | **MIT** | Export locally via `scripts/export_models.py` (saves `config.json` & `README.md` snapshot) |
| `PP-OCRv5_mobile` | `ppocrv5/` | `PaddlePaddle/PaddleOCR` | **Apache 2.0** | Offline OCR detection & recognition models |
| `Qwen3-ASR-0.6B` | `qwen3-asr-0.6b/` | `Qwen/Qwen3-ASR-0.6B` | **Apache 2.0** | Offline CPU audio transcription via pure Rust `qwen-asr` (MIT) |
| `YuFeng-XGuard-Reason-0.6B` | `guard/yufeng-xguard-0.6b-onnx/` | `Alibaba-AAIG/YuFeng-XGuard-Reason-0.6B` | **Apache 2.0** | Single-forward `risk_logsumexp` ONNX exported via `scripts/export_yufeng_onnx.py` (29 risk categories, FP16) |
| `prompt-injection-guard-cjk-small` | `guard/prompt-injection-cjk-small/` | `CheezOne/prompt-injection-guard-chinese-japanese-korean-english-small` (`CheezOne/prompt-injection-guard-cjk-small`) | **Apache 2.0** | CJK+EN prompt injection & jailbreak detector (CPU defaults to `model_quantized.onnx` INT8) |
| `d` (legacy) | `model.onnx` | `GantMan/nsfw_model` / `infinitered/nsfwjs` | **MIT** (with upstream third-party notice caveats) | SHA-256: `b5431fe98db353ca8febf5053559da8131a78e32d37804207b6c8ca5255f142f` |
| `m2` (legacy) | `m2model.onnx` | `GantMan/nsfw_model` / `infinitered/nsfwjs` | **MIT** (with upstream third-party notice caveats) | SHA-256: `f26a12e393783acb47cd8f6645027b989d4f7aa0712f70d55eb4a1681e5d153a` |
| `i3` (legacy) | `i3model.onnx` | `GantMan/nsfw_model` / `infinitered/nsfwjs` | **MIT** (with upstream third-party notice caveats) | SHA-256: `1ad8a148958863a4c340bbfb89f75de68b339a5d84cd05eb6c3e6b2d9ea14772` |

## Built-in Wordlist Lexicons (`config/wordlists/`)

| Dataset | Upstream | License | Usage |
| --- | --- | --- | --- |
| `Sensitive-lexicon` | `konsheng/Sensitive-lexicon` | **MIT** | Curated & deduplicated subsets from `色情类型.txt`, `色情词库.txt`, `涉枪涉爆.txt`, `暴恐词库.txt`, `政治类型.txt`, `贪腐词库.txt` (filtered to reduce false positives; ambiguous entries placed in `review`) |
| `profanity-list` | `dsojevic/profanity-list` | **MIT** | Curated English profanity/harassment subset from `en.json` (`severity >= 4` → `harassment_block`, `severity == 3` → `harassment_review`, filtered for clean substring safety) |

## Runtime Dependencies

- **ONNX Runtime** (`microsoft/onnxruntime`) & **`ort`** (`pykeio/ort`): MIT / Apache-2.0.
- **`rqrr`** (QR code decoder): MIT / Apache-2.0.
- **`qwen-asr`** (pure Rust Qwen3-ASR inference): MIT.
- **`tokenizers`** (`huggingface/tokenizers`): Apache-2.0.
- **DirectML** (`crates/core/embedded_gpu/DirectML.dll`, Windows only): MIT / Microsoft Redistributable terms.
- **FFmpeg** (invoked strictly as an external subprocess, not linked): LGPL/GPL depending on the system package build flags. Verify the build license of your installed `ffmpeg` binary if redistributing containers or appliances.
