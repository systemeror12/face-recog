# ONNX models

FaceRecog runs three ONNX models on the CPU (`ADR 0003`). Their weights are never committed to Git (`NFR-007`). `.gitignore` excludes `/models/`, `*.onnx`, and `*.onnx.data`. Fetch them at setup time:

```sh
facerecog models download                    # into MODELS_DIR, else ./models
facerecog models download --models-dir /srv/facerecog/models
cargo run -- models download                 # from a source checkout
```

The command needs no database, so it runs before PostgreSQL is up. For each model it:

- downloads from a pinned upstream URL (a commit hash or a release tag),
- streams into a hidden `.partial` temp file in the models directory,
- checks the exact byte size and SHA-256 listed below,
- renames the verified temp file over the final file name.

A failed, interrupted, or mismatched download deletes its temp file, and the final file name only ever holds verified bytes. Re-running the command hashes the files already present and skips the ones that match, so it is safe to repeat. A file that fails verification is replaced by a fresh verified download. The downloader honors `HTTPS_PROXY` and trusts bundled Mozilla root certificates, so it also works inside the slim runtime image.

The manifest lives in `src/recognition/downloader.rs` (`MODEL_MANIFEST`). Recognition code loads weights through `ModelSpec::path_in` and tags stored embeddings with `ModelSpec::model_version`.

## Summary

| Model | File in `MODELS_DIR` | Weight license | `model_version` |
| --- | --- | --- | --- |
| YuNet 2023mar | `face_detection_yunet_2023mar.onnx` | MIT | `yunet-2023mar` |
| AuraFace glintr100 | `auraface_v1_glintr100.onnx` | Apache-2.0 | `auraface-v1-glintr100` |
| facenox face-antispoof 98.20 | `facenox_antispoof_98_20.onnx` | Apache-2.0 | `facenox-antispoof-98.20` |

## YuNet 2023mar (face detection)

- Role: face detection with 5-point landmarks, run on every Kiosk frame.
- Upstream: [`opencv/opencv_zoo`](https://github.com/opencv/opencv_zoo/tree/main/models/face_detection_yunet), file `face_detection_yunet_2023mar.onnx`, pinned to commit `f12e12798e8314f7c074a6656816c048dcc95b7a` ("update yunet to v2").
- URL: `https://media.githubusercontent.com/media/opencv/opencv_zoo/f12e12798e8314f7c074a6656816c048dcc95b7a/models/face_detection_yunet/face_detection_yunet_2023mar.onnx`
- Size: 232,589 bytes.
- SHA-256: `8f2383e4dd3cfbb4553ea8718107fc0423210dc964f9f4280604804ed2552fa4`
- File license: MIT (the `LICENSE` file next to the model in OpenCV Zoo).
- Notes: this build has a fixed input shape. OpenCV Zoo also ships a 2026may build with dynamic input dimensions, which FaceRecog does not use.

Provenance caveats:

- Upstream trains YuNet with [`libfacedetection.train`](https://github.com/ShiqiYu/libfacedetection.train) on WIDER FACE.
- The WIDER FACE site lists its license as Creative Commons BY-NC-ND. The MIT license covers the weight file, not the training images.
- FaceRecog relies on the MIT file license and does not redistribute WIDER FACE data. Schools with stricter procurement rules should review this before deployment.

## AuraFace glintr100 (face embeddings)

- Role: 512-dim face embeddings stored as `vector(512)` in PostgreSQL `pgvector`, run once per face after the Kiosk stability lock.
- Upstream: [`fal/AuraFace-v1`](https://huggingface.co/fal/AuraFace-v1) on Hugging Face, file `glintr100.onnx`, pinned to revision `af6d057c9b0ec4071d4c49c80e3539258798b609`. FaceRecog saves it as `auraface_v1_glintr100.onnx`.
- URL: `https://huggingface.co/fal/AuraFace-v1/resolve/af6d057c9b0ec4071d4c49c80e3539258798b609/glintr100.onnx`
- Size: 260,694,151 bytes.
- SHA-256: `a7933ea5330113b01c9b60351d8f4c33003f145d8470ac5f0e52ee2effe25c60`
- File license: Apache-2.0 (model card and `LICENSE.md` at the pinned revision).
- Reported accuracy (model card): LFW 0.99650, CFP-FP 0.95186, AgeDB 0.96100.

Provenance caveats:

- The model card says AuraFace was trained on "a commercial dataset comprising face images from various sources". The dataset is not named or published, so its consent basis and demographics cannot be audited.
- The model card warns that accuracy may vary by ethnicity and that coverage of all ethnicities may be limited. Check match quality on the school's own population before relying on it.
- The same Hugging Face repository also hosts `scrfd_10g_bnkps.onnx`, `1k3d68.onnx`, `2d106det.onnx`, and `genderage.onnx`. FaceRecog does not download them, since their InsightFace origin carries non-commercial weight terms (`ADR 0003`).

## facenox face-antispoof 98.20 (anti-spoofing)

- Role: passive RGB anti-spoofing (real or spoof), run once per face after the Kiosk stability lock.
- Upstream: [`facenox/face-antispoof-onnx`](https://github.com/facenox/face-antispoof-onnx), release `v1.0.0` ("MiniFASNet V2 SE (98.20% Acc)"), asset `best_model.onnx` (FP32). FaceRecog saves it as `facenox_antispoof_98_20.onnx`.
- URL: `https://github.com/facenox/face-antispoof-onnx/releases/download/v1.0.0/best_model.onnx`
- Size: 1,912,594 bytes.
- SHA-256: `af2381b88f38769222ed93379e12444e2a50814575de1c46170de570c55a42b6` (matches the digest GitHub publishes for the release asset).
- File license: Apache-2.0 (repository `LICENSE`).
- Input: 128x128 RGB face crop. Upstream expects the detector box expanded 1.5x and squared before resizing (see its `docs/LIMITATIONS.md`).
- Notes: upstream also ships an INT8 `best_model_quantized.onnx` with the same reported accuracy. FaceRecog pins the FP32 build.

Provenance caveats:

- Upstream reports its accuracy on CelebA-Spoof, and its data preparation script reads CelebA-Spoof bounding-box files, so the weights derive from CelebA-Spoof.
- The CelebA-Spoof dataset agreement limits the dataset to non-commercial research and forbids commercial use of "derived data". The Apache-2.0 license covers the weight file, but this dataset term is the largest open question in the model stack (`ADR 0003`).
- Upstream notes the model is not trained on 3D masks or prosthetics, and that low light, backlight, motion blur, and off-angle faces reduce accuracy.

## Changing a model

1. Update the `ModelSpec` constant in `src/recognition/downloader.rs` with the new pinned URL, size, and SHA-256.
2. Give it a new `model_version`. Existing embeddings keep the old tag, so they can be found and re-embedded.
3. Update this file, including the license and provenance caveats.
4. Run `facerecog models download` and confirm it reports the new file as verified.
