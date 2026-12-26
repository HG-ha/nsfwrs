> [中文](../zh/benchmarks.md) · [English](benchmarks.md)

# Benchmarks & Sizing

Host: DGX Spark (`aarch64` / `20 vCPU` / GB10 CUDA 13). Images exclude model weights; both suites mount `i3 + freepik + PP-OCRv5 + Qwen3-ASR-0.6B` read-only and run the exact same harness with `err=0`.

## Size & Footprint

| Metric | `nsfwrs:cpu` | `nsfwrs:cuda13` |
| --- | --- | --- |
| Image size | **`593 MB`** (`593,418,271` bytes) | **`2.84 GB`** (`2,843,438,914` bytes) |
| Binary size | `38 MB` (`/usr/local/bin/nsfwrs`) | `35 MB` + CUDA/TRT provider `.so` (~`138 MB`) |
| Cold start (4 models) | `1.66 s` (`1656 ms`) | `2.09 s` (`2093 ms`) |
| RAM (idle → post-load) | `2.74 → 3.26 GiB` (4 vCPU: `2.53 → 2.88 GiB`) | `2.66 → 3.88 GiB` (GB10 unified memory) |

## `nsfwrs:cuda13` (GB10 CUDA 13, `max_conc=4`, `asr_threads=8`)

| Workload | Conc `c` | `n` | QPS | p50 | p95 | max | Stage |
| --- | :---: | :---: | :---: | :---: | :---: | :---: | --- |
| Image vision only (no cache) | 1 | 16 | `49.98` | `20.0 ms` | `21.9 ms` | `22.1 ms` | `l1-fast-pass` |
| Image vision only (no cache) | 2 | 16 | `94.56` | `19.2 ms` | `21.9 ms` | `36.2 ms` | `l1-fast-pass` |
| Image vision only (no cache) | 4 | 16 | `157.65` | `20.9 ms` | `30.5 ms` | `39.6 ms` | `l1-fast-pass` |
| Image vision only (no cache) | 8 | 16 | **`181.63`** | **`36.0 ms`** | `50.3 ms` | `54.6 ms` | `l1-fast-pass` |
| Image vision+OCR+QR (no cache) | 1 | 16 | `8.36` | `113.1 ms` | `139.9 ms` | `176.0 ms` | `l1-fast-pass+ocr` |
| Image vision+OCR+QR (no cache) | 2 | 16 | `16.68` | `113.8 ms` | `138.2 ms` | `145.3 ms` | `l1-fast-pass+ocr` |
| Image vision+OCR+QR (no cache) | 4 | 16 | `21.03` | `175.4 ms` | `205.8 ms` | `247.7 ms` | `l1-fast-pass+ocr` |
| Image vision+OCR+QR (no cache) | 8 | 16 | **`21.26`** | `326.6 ms` | `394.0 ms` | `440.6 ms` | `l1-fast-pass+ocr` |
| Image hot cache (SQLite) | 8 | 64 | **`750.47`** | `8.8 ms` | `13.9 ms` | `14.2 ms` | `l0-cache` |
| Text rules | 8 | 64 | `1873.82` | `2.7 ms` | `13.2 ms` | `13.8 ms` | `review` |
| Text rules | 16 | 64 | **`1998.54`** | `3.8 ms` | `16.2 ms` | `17.8 ms` | `review` |
| Audio ASR (0.6B, CPU) | 1 | 8 | **`1.57`** | `622.7 ms` | `785.5 ms` | `785.5 ms` | `asr+text-rule` |
| Audio ASR (0.6B, CPU) | 2 | 8 | `1.54` | `1334.6 ms` | `1452.7 ms` | `1452.7 ms` | `asr+text-rule` |
| Audio ASR (0.6B, CPU) | 4 | 8 | `1.42` | `2545.2 ms` | `3230.2 ms` | `3230.2 ms` | `asr+text-rule` |

## `nsfwrs:cpu` (`20 vCPU`, `max_conc=4`, `asr_threads=8`)

| Workload | Conc `c` | `n` | QPS | p50 | p95 | max | Stage |
| --- | :---: | :---: | :---: | :---: | :---: | :---: | --- |
| Image vision only (no cache) | 1 | 16 | `14.72` | `67.6 ms` | `71.5 ms` | `72.1 ms` | `l1-fast-pass` |
| Image vision only (no cache) | 2 | 16 | `18.93` | `105.7 ms` | `110.9 ms` | `119.3 ms` | `l1-fast-pass` |
| Image vision only (no cache) | 4 | 16 | **`20.83`** | `188.9 ms` | `201.1 ms` | `204.6 ms` | `l1-fast-pass` |
| Image vision only (no cache) | 8 | 16 | `20.61` | `381.7 ms` | `389.3 ms` | `396.1 ms` | `l1-fast-pass` |
| Image vision+OCR+QR (no cache) | 1 | 16 | `4.22` | `237.0 ms` | `257.2 ms` | `260.3 ms` | `l1-fast-pass+ocr` |
| Image vision+OCR+QR (no cache) | 2 | 16 | `7.88` | `247.4 ms` | `264.4 ms` | `304.7 ms` | `l1-fast-pass+ocr` |
| Image vision+OCR+QR (no cache) | 4 | 16 | **`10.44`** | `351.5 ms` | `415.7 ms` | `500.2 ms` | `l1-fast-pass+ocr` |
| Image vision+OCR+QR (no cache) | 8 | 16 | `10.49` | `668.6 ms` | `814.1 ms` | `900.0 ms` | `l1-fast-pass+ocr` |
| Image hot cache (SQLite) | 8 | 64 | **`682.10`** | `11.7 ms` | `14.0 ms` | `15.1 ms` | `l0-cache` |
| Text rules | 8 | 64 | `1598.55` | `2.4 ms` | `21.5 ms` | `22.5 ms` | `review` |
| Text rules | 16 | 64 | **`1952.98`** | `3.8 ms` | `16.4 ms` | `17.9 ms` | `review` |
| Audio ASR (0.6B) | 1 | 8 | **`1.62`** | `618.8 ms` | `644.5 ms` | `644.5 ms` | `asr+text-rule` |
| Audio ASR (0.6B) | 2 | 8 | `1.45` | `1383.9 ms` | `1602.3 ms` | `1602.3 ms` | `asr+text-rule` |
| Audio ASR (0.6B) | 4 | 8 | `1.39` | `2905.8 ms` | `3008.9 ms` | `3008.9 ms` | `asr+text-rule` |

## `nsfwrs:cpu` (`--cpus=4`, `max_conc=2`, `asr_threads=4`)

| Workload | Conc `c` | `n` | QPS | p50 | p95 | max |
| --- | :---: | :---: | :---: | :---: | :---: | :---: |
| Image vision only (no cache) | 1 | 12 | `14.43` | `69.2 ms` | `71.8 ms` | `72.0 ms` |
| Image vision only (no cache) | 4 | 12 | **`15.45`** | `229.0 ms` | `310.1 ms` | `320.8 ms` |
| Image vision+OCR+QR (no cache) | 1 | 12 | `3.99` | `239.7 ms` | `305.7 ms` | `333.4 ms` |
| Image vision+OCR+QR (no cache) | 4 | 12 | **`9.25`** | `378.9 ms` | `500.2 ms` | `591.4 ms` |
| Audio ASR (0.6B) | 1 | 6 | **`0.49`** | `2037.4 ms` | `2132.0 ms` | `2132.0 ms` |
| Audio ASR (0.6B) | 2 | 6 | `0.46` | `4314.5 ms` | `4522.4 ms` | `4522.4 ms` |
| Text rules | 8 | 48 | **`1386.37`** | `2.1 ms` | `22.1 ms` | `25.1 ms` |

## Head-to-Head Summary (CPU vs CUDA 13)

| Workload | `nsfwrs:cpu` (20 vCPU) | `nsfwrs:cuda13` (GB10) | Speedup |
| --- | :---: | :---: | :---: |
| Image vision `c=1` | `14.72 QPS` (`67.6 ms`) | **`49.98 QPS`** (`20.0 ms`) | **3.4×** |
| Image vision `c=8` | `20.61 QPS` (`381.7 ms`) | **`181.63 QPS`** (`36.0 ms`) | **8.8×** (10.6× lower p50) |
| Image vision+OCR+QR `c=8` | `10.49 QPS` (`668.6 ms`) | **`21.26 QPS`** (`326.6 ms`) | **2.0×** |
| Video vision only (`test_4ch.mp4`) | `1,986 ms` | **`363 ms`** | **5.5×** |
| Video 4-channel (`test_4ch.mp4`) | `2,338 ms` | **`876 ms`** | **2.7×** |
| Audio ASR (`0.6B`, CPU in both) | `618.8 ms` (`1.62 QPS`) | `622.7 ms` (`1.57 QPS`) | `1.0×` |
| Text rules `c=16` | `1,953 QPS` | `1,999 QPS` | `1.0×` |

## Text Safety Guard Benchmarks (DGX Spark GB10, `risk_logsumexp`)

With `YuFeng-XGuard-Reason-0.6B` exported using `output_mode: "risk_logsumexp"` (29 risk logits + full-vocab `logsumexp` = `120 B` FP32) and `prompt-injection-guard-cjk-small` defaulting to INT8 (`model_quantized.onnx`) on CPU:

| Metric | Before | Current (`v0.3.0`) | Notes |
| --- | :---: | :---: | --- |
| `YuFeng-0.6B` single forward (CUDA FP16) | `17.67 ms` | **`15.54 ms`** | `120 B` GPU→CPU transfer (-12%) |
| `PI-CJK` inference (CPU, 229 MB INT8 vs 563 MB FP32) | `14.03 ms` (FP32) | `18.15 ms` (INT8) | ARM64 lacks VNNI; saves ~`333 MB` RAM (`NSFWRS_INJECTION_QUANTIZED=0` forces FP32) |
| `/v2/classify-guard` `default` parallel avg | — | **`20.51 ms`** (p95 `22.23 ms`) | `YuFeng` + `PI-CJK` in parallel |
| `/v2/classify-guard` `medical` cached policy avg | — | **`17.62 ms`** | Reuses cached prefix token IDs |
| Container RAM (`nsfwrs:cuda13`, guards enabled) | `4.164 GiB` | **`3.898 GiB`** | `-266 MiB` (GB10 unified memory) |
| 24-way concurrent burst + `/health` | — | **`24/24 OK`** | `/health` stayed at `12.8 ms` (dedicated guard permits) |

## Sizing Guidance

1. **High-concurrency vision / heavy video / local L2 VLM**: Use `nsfwrs:cuda13` on GPU nodes (**8.8×** vision QPS at `c=8`, **5.5×** faster video vision).
2. **Small/medium image & text traffic**: Multiple `4 vCPU / 4 GiB` `nsfwrs:cpu` replicas reach `75%–90%` of 20 vCPU throughput per core with zero GPU driver overhead.
3. **High-volume audio ASR**: The current `qwen-asr` backend runs on CPU in both images and scales strongly with core count (`8` threads `619 ms` vs `4` threads `2.04 s`); isolate ASR onto dedicated 8+ vCPU replicas.
