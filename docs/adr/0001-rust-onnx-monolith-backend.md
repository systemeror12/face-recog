# ADR 0001: Rust Monolith Backend with ONNX Runtime

## Context

Legacy SeekU ran on Python 3.10 with `dlib`, `face_recognition`, `mediapipe.solutions`, Tkinter, and `pyodbc`, requiring hand-compiled Windows `.whl` binaries and PyInstaller packaging. The modernized FaceRecog system is a self-hosted web application targeting CPU-first commodity hardware (Linux/Windows/macOS) with fixed inference over three ONNX models (face detection, face recognition, and passive anti-spoofing) plus web APIs, WebSockets, and report exports.

## Decision

Build the backend as a single Rust (`axum` + `ort` + `sqlx`) service that handles HTTP/WebSocket APIs, ONNX inference, database access, and report generation (Typst for PDF, `rust_xlsxwriter` for Excel, `csv` for CSV), serving the built React/TypeScript SPA in production.

## Reason

Because the ML workload is pure ONNX inference rather than exploratory model training, `ort` binds to the same C++ ONNX Runtime engine as Python without the GIL, virtual environments, or heavy Python computer-vision transitive dependencies (`opencv`, `scikit-image`, `cython`). Compiling to a single binary eliminates legacy SeekU's deployment fragility and delivers low-latency, low-memory CPU performance; the main trade-off—implementing and golden-testing detector/alignment pre- and post-processing in Rust (~200–300 LOC)—is a contained one-time cost.
