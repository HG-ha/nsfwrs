> [中文](../zh/benchmarks.md) · [English](benchmarks.md)

# Benchmarks & Sizing

Host: DGX Spark (`aarch64` / `20 vCPU`). Images exclude model weights; benchmarks mount `i3 + freepik + PP-OCRv5 + Qwen3-ASR-0.6B` read-only.

## Size & Footprint

| Metric | `nsfwrs:cpu` | `nsfwrs:cuda13` |
| --- | --- | --- |
| Image size | **`593 MB`** (`593,418,271` bytes) | **`2.84 GB`** |
| Binary size | `38 MB` (`/usr/local/bin/nsfwrs`) | — |
| Cold start (4 models) | `1.66 s` (`1656 ms`) | — |
| RAM (20 vCPU idle → post-load) | `2.74 GiB` → `3.26 GiB` | — |
| RAM (4 vCPU idle → post-load) | `2.53 GiB` → `2.88 GiB` | — |

## Concurrency: `nsfwrs:cpu` (`20 vCPU`, `max_conc=4`, `asr_threads=8`)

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

## Concurrency: `nsfwrs:cpu` (`--cpus=4`, `max_conc=2`, `asr_threads=4`)

| Workload | Conc `c` | `n` | QPS | p50 | p95 | max |
| --- | :---: | :---: | :---: | :---: | :---: | :---: |
| Image vision only (no cache) | 1 | 12 | `14.43` | `69.2 ms` | `71.8 ms` | `72.0 ms` |
| Image vision only (no cache) | 4 | 12 | **`15.45`** | `229.0 ms` | `310.1 ms` | `320.8 ms` |
| Image vision+OCR+QR (no cache) | 1 | 12 | `3.99` | `239.7 ms` | `305.7 ms` | `333.4 ms` |
| Image vision+OCR+QR (no cache) | 4 | 12 | **`9.25`** | `378.9 ms` | `500.2 ms` | `591.4 ms` |
| Audio ASR (0.6B) | 1 | 6 | **`0.49`** | `2037.4 ms` | `2132.0 ms` | `2132.0 ms` |
| Audio ASR (0.6B) | 2 | 6 | `0.46` | `4314.5 ms` | `4522.4 ms` | `4522.4 ms` |
| Text rules | 8 | 48 | **`1386.37`** | `2.1 ms` | `22.1 ms` | `25.1 ms` |

## Video & Audio (`nsfwrs:cpu` vs `nsfwrs:cuda13`)

| Sample | `nsfwrs:cpu` (20 vCPU) | `nsfwrs:cuda13` |
| --- | --- | --- |
| `test_4ch.mp4` (4-channel) | `2.34 s` | **`1.24 s`** |
| `test_4ch.mp4` (vision only) | `1.99 s` | — |
| `test_cn_spam.aiff` (ASR 0.6B) | `912 ms` (single) / `619 ms` (steady) | `629–743 ms` (also runs on CPU) |

## Sizing Guidance

1. **Small/medium image & text traffic**: Multiple `4 vCPU / 4 GiB` `nsfwrs:cpu` replicas reach `75%–90%` of 20 vCPU throughput per core and scale far better horizontally than raising `max_conc` on a single container.
2. **Heavy video or local L2 VLM review**: Run `nsfwrs:cuda13` on GPU nodes.
3. **High-volume audio ASR**: The current `qwen-asr` backend runs on CPU in both images and scales strongly with core count (`8` threads `619 ms` vs `4` threads `2.04 s`); isolate ASR onto dedicated 8+ vCPU replicas.
