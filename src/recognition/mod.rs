//! On-premises face recognition (ADR 0003).
//!
//! This module currently holds the ONNX model manifest and the
//! `facerecog models download` downloader. Inference lands with `T11`
//! (`YuNet` detection) and `T12` (`AuraFace` embeddings, `facenox`
//! anti-spoofing), which locate their weights through [`ModelSpec::path_in`].

pub mod downloader;

pub use downloader::{
    AURAFACE_GLINTR100, DownloadError, DownloadOutcome, FACENOX_ANTISPOOF_98_20, MODEL_MANIFEST,
    ModelDownloader, ModelReport, ModelRole, ModelSpec, YUNET_2023MAR, sha256_file, verify_file,
};
