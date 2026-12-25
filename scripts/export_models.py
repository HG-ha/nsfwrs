#!/usr/bin/env python3
"""
Export modern permissive-license NSFW classifiers (Marqo Apache-2.0 & Freepik MIT)
to dynamic-batch ONNX models with sidecar JSON manifests, numerical parity checks,
SHA-256 digests, and license metadata snapshots for air-gapped nsfwrs deployment.

Usage (on a build machine or DGX Spark before going offline):
    pip install torch timm huggingface_hub onnx onnxruntime numpy pillow
    python3 scripts/export_models.py --models marqo freepik --out-dir model/
    # Optional FP16 copy for CUDA/TensorRT:
    python3 scripts/export_models.py --models marqo freepik --out-dir model/ --fp16
"""

import argparse
import hashlib
import json
from pathlib import Path
from typing import Dict, Any

import numpy as np
import onnx
import onnxruntime as ort
import timm
import torch
from huggingface_hub import hf_hub_download


SPECS: Dict[str, Dict[str, Any]] = {
    "marqo": {
        "hf_repo": "Marqo/nsfw-image-detection-384",
        "license": "Apache-2.0",
        "filename": "marqo-nsfw-384.onnx",
        "input_size": 384,
        "layout": "nchw",
        "normalize": {"mode": "mean_std", "mean": [0.5, 0.5, 0.5], "std": [0.5, 0.5, 0.5]},
        "resize_mode": "center",
        "labels": ["NSFW", "SFW"],
        "apply_softmax": True,
        "risk_weights": {"NSFW": 1.0},
        "review_threshold": 0.30,
        "block_threshold": 0.85,
    },
    "freepik": {
        "hf_repo": "Freepik/nsfw_image_detector",
        "license": "MIT",
        "filename": "freepik-nsfw-448.onnx",
        "input_size": 448,
        "layout": "nchw",
        "normalize": {
            "mode": "mean_std",
            "mean": [0.48145466, 0.4578275, 0.40821073],
            "std": [0.26862954, 0.26130258, 0.27577711],
        },
        "resize_mode": "squash",
        "labels": ["neutral", "low", "medium", "high"],
        "apply_softmax": True,
        "risk_weights": {"low": 0.2, "medium": 0.6, "high": 1.0},
        "review_threshold": 0.25,
        "block_threshold": 0.75,
    },
}


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest()


def verify_parity(model: torch.nn.Module, onnx_path: Path, dim: int, tol: float = 1e-3) -> float:
    sess = ort.InferenceSession(str(onnx_path), providers=["CPUExecutionProvider"])
    input_name = sess.get_inputs()[0].name
    max_err = 0.0
    for batch in (1, 3):
        x = torch.randn(batch, 3, dim, dim, dtype=torch.float32)
        with torch.no_grad():
            pt_out = model(x).cpu().numpy()
        ort_out = sess.run(None, {input_name: x.numpy()})[0]
        err = float(np.max(np.abs(pt_out - ort_out)))
        max_err = max(max_err, err)
        if err > tol:
            print(f"WARNING: parity max_abs_err={err:.6f} > tol={tol} for batch={batch}")
    return max_err


def export_one(key: str, out_dir: Path, opset: int, fp16: bool) -> None:
    cfg = SPECS[key]
    hf_repo = cfg["hf_repo"]
    dim = cfg["input_size"]
    onnx_path = out_dir / cfg["filename"]
    manifest_path = onnx_path.with_suffix(".json")
    print(f"\n=== Exporting {key} ({hf_repo}, {cfg['license']}) ===")

    # Snapshot HF config.json / README.md for license/provenance audit trail.
    audit_dir = out_dir / "licenses" / key
    audit_dir.mkdir(parents=True, exist_ok=True)
    for fname in ("config.json", "README.md"):
        try:
            src = Path(hf_hub_download(hf_repo, fname))
            (audit_dir / fname).write_bytes(src.read_bytes())
        except Exception as exc:
            print(f"  note: could not snapshot {fname}: {exc}")

    # Load model via timm HF hub integration.
    model = timm.create_model(f"hf_hub:{hf_repo}", pretrained=True).eval().float()

    dummy = torch.randn(1, 3, dim, dim, dtype=torch.float32)
    export_kwargs = dict(
        input_names=["input"],
        output_names=["logits"],
        dynamic_axes={"input": {0: "batch"}, "logits": {0: "batch"}},
        opset_version=opset,
        do_constant_folding=True,
    )
    try:
        torch.onnx.export(model, dummy, str(onnx_path), dynamo=False, **export_kwargs)
    except TypeError:
        torch.onnx.export(model, dummy, str(onnx_path), **export_kwargs)
    # Ensure self-contained single-file ONNX when under 2 GB (no external .onnx.data sidecar).
    external_data = onnx_path.with_name(onnx_path.name + ".data")
    if external_data.exists():
        loaded = onnx.load(str(onnx_path), load_external_data=True)
        tmp_single = onnx_path.with_suffix(".single.onnx")
        onnx.save(loaded, str(tmp_single), save_as_external_data=False)
        tmp_single.replace(onnx_path)
        external_data.unlink()

    onnx.checker.check_model(onnx.load(str(onnx_path)))
    max_err = verify_parity(model, onnx_path, dim)
    print(f"  FP32 exported -> {onnx_path} (parity max_abs_err={max_err:.6e})")

    if fp16:
        try:
            from onnxconverter_common import float16
            fp16_path = onnx_path.with_name(onnx_path.stem + "-fp16.onnx")
            model_fp16 = float16.convert_float_to_float16(
                onnx.load(str(onnx_path)),
                keep_io_types=True,
                op_block_list=["LayerNormalization", "Softmax", "Cast", "ReduceMean", "Pow", "Sqrt", "Div"],
            )
            onnx.save(model_fp16, str(fp16_path))
            fp16_err = verify_parity(model, fp16_path, dim, tol=1e-2)
            fp16_manifest = {
                "name": f"{key}-fp16",
                "input_size": dim,
                "layout": cfg["layout"],
                "normalize": cfg["normalize"],
                "resize_mode": cfg["resize_mode"],
                "labels": cfg["labels"],
                "apply_softmax": cfg["apply_softmax"],
                "sha256": sha256_file(fp16_path),
                "risk_weights": cfg["risk_weights"],
                "review_threshold": cfg["review_threshold"],
                "block_threshold": cfg["block_threshold"],
            }
            fp16_path.with_suffix(".json").write_text(json.dumps(fp16_manifest, indent=2) + "\n")
            print(f"  FP16 exported -> {fp16_path} (parity max_abs_err={fp16_err:.6e})")
        except ImportError:
            print("  note: install onnxconverter-common to generate --fp16 variant")
        except Exception as exc:
            print(f"  WARNING: FP16 conversion/verification failed ({exc}); skipping FP16 file.")
            if fp16_path.exists():
                fp16_path.unlink()

    digest = sha256_file(onnx_path)
    manifest = {
        "name": key,
        "input_size": dim,
        "layout": cfg["layout"],
        "normalize": cfg["normalize"],
        "resize_mode": cfg["resize_mode"],
        "labels": cfg["labels"],
        "apply_softmax": cfg["apply_softmax"],
        "sha256": digest,
        "risk_weights": cfg["risk_weights"],
        "review_threshold": cfg["review_threshold"],
        "block_threshold": cfg["block_threshold"],
    }
    manifest_path.write_text(json.dumps(manifest, indent=2) + "\n")
    print(f"  Manifest -> {manifest_path}")
    print(f"  SHA-256  -> {digest}")


def main() -> None:
    parser = argparse.ArgumentParser(description="Export Marqo/Freepik NSFW models to ONNX for nsfwrs.")
    parser.add_argument("--models", nargs="+", choices=list(SPECS.keys()), default=["marqo", "freepik"])
    parser.add_argument("--out-dir", type=Path, default=Path("model"))
    parser.add_argument("--opset", type=int, default=17)
    parser.add_argument("--fp16", action="store_true", help="Also write FP16 ONNX (requires onnxconverter-common)")
    args = parser.parse_args()

    args.out_dir.mkdir(parents=True, exist_ok=True)
    for key in args.models:
        export_one(key, args.out_dir, args.opset, args.fp16)


if __name__ == "__main__":
    main()
