# ADR 0003: CPU-First ONNX Model Stack and 512-Dim Embedding Schema

## Context

Legacy SeekU relied on `dlib` + `face_recognition` (2015 ResNet-34) and deprecated `mediapipe.solutions.face_mesh` with zero anti-spoofing, requiring hand-compiled Windows `.whl` binaries. FaceRecog runs CPU-first on commodity x86_64 hardware (baseline: AMD Ryzen 7 7730U, no NVIDIA GPU) via Rust's `ort` (`2.0.0-rc.15`, ONNX Runtime 1.31) and stores face embeddings in PostgreSQL `pgvector` (ADR 0002). Benchmarking and license review showed that high-accuracy InsightFace packs (`SCRFD`, `w600k_r50`, `w600k_mbf`) and `LVFace`/`EdgeFace` carry non-commercial weight restrictions, while lighter Apache-2.0 alternatives like `SFace` use 128-dim embeddings with lower accuracy on glasses and off-angle faces.

## Decision

Standardize FaceRecog's default CPU-first ONNX pipeline behind a `FaceRecognizer` trait on three permissively file-licensed models fetched at setup time via `facerecog models download` (never committed to Git):

1. **Detection + 5-point landmarks**: `YuNet 2023mar` (OpenCV Zoo, MIT, ~5.7 ms @ 640×640 on 4 CPU threads).
2. **Recognition embeddings**: `AuraFace glintr100` (`fal/AuraFace-v1`, Apache-2.0 file license, **512-dim**, ~122 ms on 4 CPU threads; `vector(512)` in `pgvector`, tagged with `model_version`).
3. **Passive RGB anti-spoofing**: `facenox/face-antispoof-onnx` 98.20 (Apache-2.0 file license, ~6.4 ms @ 128×128 on 4 CPU threads).

Track faces continuously with `YuNet` (~5.7 ms/frame) and invoke `AuraFace` + `facenox` once per face after the Kiosk guided-zone stability lock (~0.5–1s), yielding ~130 ms recognition latency on the baseline laptop CPU.

## Reason

This bundle avoids explicitly non-commercial InsightFace weights while delivering 512-dim accuracy (LFW 99.65%, CFP-FP 95.19%) and fixing `pgvector` at the industry-standard `vector(512)` schema so alternative 512-dim recognizers can swap in cleanly via the `FaceRecognizer` trait and re-embedding from stored photos. Because underlying training-dataset provenance is not fully disclosed for AuraFace, YuNet, or facenox (and CelebA-Spoof carries non-commercial dataset terms), FaceRecog will document each model's license and provenance caveats explicitly in `MODELS.md` and keep weights out of the repository.
