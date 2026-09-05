# nsfwrs

Rust rewrite of [nsfwpy](https://github.com/HG-ha/nsfwpy): NSFW image/video classification with ONNX Runtime.

Program name: `nsfwrs`. Models are **not** bundled; they download on first run from nsfwpy:

- https://github.com/HG-ha/nsfwpy/raw/main/model/model.onnx
- https://github.com/HG-ha/nsfwpy/raw/main/model/m2model.onnx
- https://github.com/HG-ha/nsfwpy/raw/main/model/i3model.onnx

Cache directory: `%LOCALAPPDATA%\nsfwrs` (Windows) or `~/.cache/nsfwrs`. If an existing nsfwpy cache is present, it is reused.

## Build

```bat
cargo build -p nsfwrs-cli --release --no-default-features --features cpu
```

GPU (DirectML / CUDA / TensorRT when available):

```bat
cargo build -p nsfwrs-cli --release --no-default-features --features gpu
```

Windows one-file packages: `build.bat` → `dist\cpu\nsfwrs-cpu.exe`, `dist\gpu\nsfwrs-gpu.exe`.

## Usage

```bat
nsfwrs --input image.jpg
nsfwrs --input video.mp4 -s 0.1 -f 100
nsfwrs --web --port 8000
```

API: `POST /classify`, `POST /classify-many`, `POST /classify-video`, `GET /health`, `GET /docs`.

## Environment

`NSFWARS_*` (also accepts `NSFWPY_*` as fallback):

- `NSFWARS_ONNX_MODEL` / `NSFWARS_MODEL_TYPE` (`d` / `m2` / `i3`)
- `NSFWARS_USE_CHINA_MIRROR` / `NSFWARS_GITHUB_MIRROR`
- `NSFWARS_INTRA_THREADS` / `NSFWARS_INTER_THREADS`
- `NSFWARS_GPU_MEM_LIMIT` / `NSFWARS_TRT_MAX_WORKSPACE`
- `NSFWARS_HOST` / `NSFWARS_PORT` / `NSFWARS_DEVICE`
