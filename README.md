# nsfwrs

Rust rewrite of [nsfwpy](https://github.com/HG-ha/nsfwpy): NSFW image/video classification with ONNX Runtime.

Program name: `nsfwrs`. Models live in `model/` (Git LFS) and are **not** packed into the executable. Resolution order: `--model` / env, `./model` next to the cwd or binary, local cache, then download:

- https://github.com/HG-ha/nsfwrs/raw/main/model/model.onnx
- https://github.com/HG-ha/nsfwrs/raw/main/model/m2model.onnx
- https://github.com/HG-ha/nsfwrs/raw/main/model/i3model.onnx

If the nsfwrs URL is unavailable, it falls back to the same files on [nsfwpy](https://github.com/HG-ha/nsfwpy). Cache directory: `%LOCALAPPDATA%\nsfwrs` (Windows) or `~/.cache/nsfwrs`. An existing nsfwpy cache is reused.

## Build

```bat
cargo build -p nsfwrs-cli --release --no-default-features --features cpu
```

GPU (DirectML / CUDA / TensorRT when available):

```bat
cargo build -p nsfwrs-cli --release --no-default-features --features gpu
```

Windows one-file packages: `build.bat` → `dist\cpu\nsfwrs-cpu.exe`, `dist\gpu\nsfwrs-gpu.exe`.

Linux CPU package: `build.sh` → `dist/cpu/nsfwrs` (downloads official ONNX Runtime 1.20.1 if `libonnxruntime.so` is missing).

Push to `main` or tag `v*` runs `.github/workflows/build_release.yml`: Windows CPU/GPU and Linux CPU artifacts; tags also create a GitHub Release.

## Library

```toml
[dependencies]
nsfwrs = { git = "https://github.com/HG-ha/nsfwrs" }
```

```rust
use nsfwrs::{Device, ModelType, NsfwDetector};

fn main() -> Result<(), nsfwrs::NsfwError> {
    let detector = NsfwDetector::new(None, ModelType::D, Device::Auto)?;
    let result = detector.predict_image("photo.jpg")?;
    println!("{:?}", result);
    Ok(())
}
```

## CLI

```bat
nsfwrs image.jpg
nsfwrs video.mp4 -s 0.1 -f 100
nsfwrs --web --port 8000
```

## Video / ffmpeg

Images work with no extra tools. **Video** (`mp4` / `mkv` / `webm` / `mov` / `avi` / `wmv` / `flv`) needs **ffmpeg on `PATH`**. If it is missing, nsfwrs exits with an error and a download link.

Frames are streamed from an ffmpeg pipe (RGB, already scaled to 224 or 299). One reusable buffer is ~150–260KB; raw frames are never collected in memory. Default `--max-frames` is 100.

Install, then confirm `ffmpeg -version`:

- Windows: `winget install ffmpeg` or [ffmpeg.org/download.html](https://ffmpeg.org/download.html)
- Linux: `sudo apt install ffmpeg` (or your distro equivalent)
- macOS: `brew install ffmpeg`

Official builds: https://ffmpeg.org/download.html

API: `POST /classify`, `POST /classify-many`, `POST /classify-video`, `GET /health`, `GET /docs`.

## Environment

`NSFWARS_*` (also accepts `NSFWPY_*` as fallback):

- `NSFWARS_ONNX_MODEL` / `NSFWARS_MODEL_TYPE` (`d` / `m2` / `i3`)
- `NSFWARS_USE_CHINA_MIRROR` / `NSFWARS_GITHUB_MIRROR`
- `NSFWARS_INTRA_THREADS` / `NSFWARS_INTER_THREADS`
- `NSFWARS_GPU_MEM_LIMIT` / `NSFWARS_TRT_MAX_WORKSPACE`
- `NSFWARS_HOST` / `NSFWARS_PORT` / `NSFWARS_DEVICE`
