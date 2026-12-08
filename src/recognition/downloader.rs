//! `facerecog models download`: fetches the ONNX model weights at setup time,
//! outside Git (ADR 0003, NFR-007).
//!
//! Each model in [`MODEL_MANIFEST`] is pinned to an immutable upstream URL
//! (a commit or release tag), its exact byte size, and its SHA-256. A download
//! streams into a hidden `.partial` temp file in the models directory, is
//! checked against both, and only then is renamed over the final file name.
//! A failed or rejected download deletes its temp file, so the final path only
//! ever holds verified weights. Re-runs hash existing files and skip the ones
//! that already match, so the command is idempotent.
//!
//! `T11` and `T12` load weights through [`ModelSpec::path_in`] and tag stored
//! embeddings with [`ModelSpec::model_version`]. See `MODELS.md` for each
//! model's license and training-data provenance caveats.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use sha2::{Digest, Sha256};

/// What a model does in the recognition pipeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ModelRole {
    /// Face detection with 5-point landmarks (`T11`).
    FaceDetection,
    /// 512-dim face embeddings stored as `vector(512)` (`T12`).
    FaceEmbedding,
    /// Passive RGB anti-spoofing (`T12`).
    AntiSpoofing,
}

/// One pinned ONNX model file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelSpec {
    /// Pipeline role.
    pub role: ModelRole,
    /// Human-readable name used in CLI output and `MODELS.md`.
    pub name: &'static str,
    /// Stable identifier recorded with embeddings and Scan Events. Change it
    /// whenever the weights change so old embeddings can be re-embedded.
    pub model_version: &'static str,
    /// File name inside the models directory.
    pub file_name: &'static str,
    /// Immutable upstream download URL.
    pub url: &'static str,
    /// Expected SHA-256 of the file, lowercase hex.
    pub sha256: &'static str,
    /// Expected file size in bytes.
    pub size_bytes: u64,
    /// SPDX identifier of the weight file license.
    pub license: &'static str,
}

impl ModelSpec {
    /// Path of this model's verified file inside `models_dir`.
    pub fn path_in(&self, models_dir: &Path) -> PathBuf {
        models_dir.join(self.file_name)
    }
}

/// `YuNet 2023mar` face detector from OpenCV Zoo (MIT).
pub const YUNET_2023MAR: ModelSpec = ModelSpec {
    role: ModelRole::FaceDetection,
    name: "YuNet 2023mar",
    model_version: "yunet-2023mar",
    file_name: "face_detection_yunet_2023mar.onnx",
    url: "https://media.githubusercontent.com/media/opencv/opencv_zoo/f12e12798e8314f7c074a6656816c048dcc95b7a/models/face_detection_yunet/face_detection_yunet_2023mar.onnx",
    sha256: "8f2383e4dd3cfbb4553ea8718107fc0423210dc964f9f4280604804ed2552fa4",
    size_bytes: 232_589,
    license: "MIT",
};

/// `AuraFace glintr100` 512-dim face recognizer from `fal/AuraFace-v1`
/// (Apache-2.0 file license).
pub const AURAFACE_GLINTR100: ModelSpec = ModelSpec {
    role: ModelRole::FaceEmbedding,
    name: "AuraFace glintr100",
    model_version: "auraface-v1-glintr100",
    file_name: "auraface_v1_glintr100.onnx",
    url: "https://huggingface.co/fal/AuraFace-v1/resolve/af6d057c9b0ec4071d4c49c80e3539258798b609/glintr100.onnx",
    sha256: "a7933ea5330113b01c9b60351d8f4c33003f145d8470ac5f0e52ee2effe25c60",
    size_bytes: 260_694_151,
    license: "Apache-2.0",
};

/// `facenox/face-antispoof-onnx` 98.20 MiniFASNetV2-SE anti-spoofing
/// classifier, FP32 release build (Apache-2.0 file license).
pub const FACENOX_ANTISPOOF_98_20: ModelSpec = ModelSpec {
    role: ModelRole::AntiSpoofing,
    name: "facenox face-antispoof 98.20",
    model_version: "facenox-antispoof-98.20",
    file_name: "facenox_antispoof_98_20.onnx",
    url: "https://github.com/facenox/face-antispoof-onnx/releases/download/v1.0.0/best_model.onnx",
    sha256: "af2381b88f38769222ed93379e12444e2a50814575de1c46170de570c55a42b6",
    size_bytes: 1_912_594,
    license: "Apache-2.0",
};

/// Every model `facerecog models download` fetches, in pipeline order.
pub const MODEL_MANIFEST: [ModelSpec; 3] =
    [YUNET_2023MAR, AURAFACE_GLINTR100, FACENOX_ANTISPOOF_98_20];

const PARTIAL_SUFFIX: &str = ".partial";
const READ_BUFFER_BYTES: usize = 64 * 1024;

/// What happened to one model during a download run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DownloadOutcome {
    /// The file was already present and verified; nothing was fetched.
    AlreadyVerified,
    /// The file was missing and has been fetched and verified.
    Downloaded,
    /// A file failed verification and was replaced by a verified download.
    Replaced,
}

/// Result for one model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelReport {
    pub spec: ModelSpec,
    pub path: PathBuf,
    pub outcome: DownloadOutcome,
}

/// Download or verification failure. The final model path is never left
/// holding unverified bytes, and the temp file is removed.
#[derive(Debug, thiserror::Error)]
pub enum DownloadError {
    #[error("{path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("{model}: request to {url} failed: {source}")]
    Http {
        model: &'static str,
        url: &'static str,
        #[source]
        source: Box<ureq::Error>,
    },
    #[error("{model}: download interrupted: {source}")]
    Transfer {
        model: &'static str,
        #[source]
        source: io::Error,
    },
    #[error("{model}: expected {expected} bytes, received {actual}")]
    SizeMismatch {
        model: &'static str,
        expected: u64,
        actual: u64,
    },
    #[error("{model}: SHA-256 mismatch, expected {expected}, got {actual}")]
    ChecksumMismatch {
        model: &'static str,
        expected: &'static str,
        actual: String,
    },
}

fn io_err(path: &Path) -> impl FnOnce(io::Error) -> DownloadError + '_ {
    move |source| DownloadError::Io {
        path: path.to_path_buf(),
        source,
    }
}

/// Fetches and verifies model files over HTTPS.
#[derive(Debug, Clone)]
pub struct ModelDownloader {
    agent: ureq::Agent,
}

impl Default for ModelDownloader {
    fn default() -> Self {
        Self::new()
    }
}

impl ModelDownloader {
    /// Builds a downloader that honors `HTTP_PROXY` / `HTTPS_PROXY` and
    /// trusts the bundled Mozilla root certificates.
    pub fn new() -> Self {
        let agent = ureq::Agent::config_builder()
            .user_agent(concat!("facerecog/", env!("CARGO_PKG_VERSION")))
            .timeout_resolve(Some(Duration::from_secs(30)))
            .timeout_connect(Some(Duration::from_secs(30)))
            .timeout_recv_response(Some(Duration::from_secs(60)))
            .timeout_per_read(Some(Duration::from_secs(60)))
            .build()
            .into();
        Self { agent }
    }

    /// Ensures every model in `manifest` is present and verified in
    /// `models_dir`, stopping at the first failure. `progress` receives each
    /// model and its running byte count while it downloads.
    pub fn download_all(
        &self,
        models_dir: &Path,
        manifest: &[ModelSpec],
        progress: &mut dyn FnMut(&ModelSpec, u64),
    ) -> Result<Vec<ModelReport>, DownloadError> {
        fs::create_dir_all(models_dir).map_err(io_err(models_dir))?;
        manifest
            .iter()
            .map(|spec| self.ensure_model(models_dir, spec, progress))
            .collect()
    }

    /// Ensures one model is present and verified in `models_dir`.
    pub fn ensure_model(
        &self,
        models_dir: &Path,
        spec: &ModelSpec,
        progress: &mut dyn FnMut(&ModelSpec, u64),
    ) -> Result<ModelReport, DownloadError> {
        remove_stale_partials(models_dir, spec)?;

        let path = spec.path_in(models_dir);
        let existed = match verify_file(&path, spec) {
            Ok(true) => {
                return Ok(ModelReport {
                    spec: *spec,
                    path,
                    outcome: DownloadOutcome::AlreadyVerified,
                });
            }
            Ok(false) => true,
            Err(err) if err.kind() == io::ErrorKind::NotFound => false,
            Err(err) => return Err(io_err(&path)(err)),
        };

        self.fetch_verified(models_dir, spec, &path, progress)?;

        Ok(ModelReport {
            spec: *spec,
            path,
            outcome: if existed {
                DownloadOutcome::Replaced
            } else {
                DownloadOutcome::Downloaded
            },
        })
    }

    fn fetch_verified(
        &self,
        models_dir: &Path,
        spec: &ModelSpec,
        path: &Path,
        progress: &mut dyn FnMut(&ModelSpec, u64),
    ) -> Result<(), DownloadError> {
        // Dropping `partial` on any early return deletes the temp file.
        let mut partial = tempfile::Builder::new()
            .prefix(&partial_prefix(spec))
            .suffix(PARTIAL_SUFFIX)
            .tempfile_in(models_dir)
            .map_err(io_err(models_dir))?;

        let http_err = |source| DownloadError::Http {
            model: spec.name,
            url: spec.url,
            source: Box::new(source),
        };
        let mut response = self.agent.get(spec.url).call().map_err(http_err)?;

        if let Some(declared) = response.body().content_length()
            && declared != spec.size_bytes
        {
            return Err(DownloadError::SizeMismatch {
                model: spec.name,
                expected: spec.size_bytes,
                actual: declared,
            });
        }

        // Allow one byte past the expected size so oversize bodies are
        // detected without reading them in full.
        let mut body = response
            .body_mut()
            .with_config()
            .limit(spec.size_bytes.saturating_add(1))
            .reader();

        let mut hasher = Sha256::new();
        let mut received: u64 = 0;
        let mut buf = vec![0u8; READ_BUFFER_BYTES];
        loop {
            let n = match body.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(source) => {
                    return Err(DownloadError::Transfer {
                        model: spec.name,
                        source,
                    });
                }
            };
            received += n as u64;
            if received > spec.size_bytes {
                return Err(DownloadError::SizeMismatch {
                    model: spec.name,
                    expected: spec.size_bytes,
                    actual: received,
                });
            }
            hasher.update(&buf[..n]);
            partial
                .write_all(&buf[..n])
                .map_err(io_err(partial.path()))?;
            progress(spec, received);
        }

        if received != spec.size_bytes {
            return Err(DownloadError::SizeMismatch {
                model: spec.name,
                expected: spec.size_bytes,
                actual: received,
            });
        }
        let actual = to_hex(&hasher.finalize());
        if actual != spec.sha256 {
            return Err(DownloadError::ChecksumMismatch {
                model: spec.name,
                expected: spec.sha256,
                actual,
            });
        }

        partial.flush().map_err(io_err(partial.path()))?;
        partial
            .as_file()
            .sync_all()
            .map_err(io_err(partial.path()))?;
        make_world_readable(partial.as_file()).map_err(io_err(partial.path()))?;
        partial
            .persist(path)
            .map_err(|err| io_err(path)(err.error))?;
        sync_dir(models_dir);
        Ok(())
    }
}

/// Returns whether `path` holds exactly the bytes `spec` pins (size, then
/// SHA-256). Errors with `NotFound` when the file is missing.
pub fn verify_file(path: &Path, spec: &ModelSpec) -> io::Result<bool> {
    let metadata = fs::metadata(path)?;
    if !metadata.is_file() || metadata.len() != spec.size_bytes {
        return Ok(false);
    }
    Ok(sha256_file(path)? == spec.sha256)
}

/// SHA-256 of a file as lowercase hex.
pub fn sha256_file(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; READ_BUFFER_BYTES];
    loop {
        match file.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => hasher.update(&buf[..n]),
            Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
            Err(err) => return Err(err),
        }
    }
    Ok(to_hex(&hasher.finalize()))
}

fn to_hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut out, b| {
            let _ = write!(out, "{b:02x}");
            out
        })
}

fn partial_prefix(spec: &ModelSpec) -> String {
    format!(".{}.", spec.file_name)
}

/// Deletes temp files left by an earlier run that was killed before its
/// cleanup ran (for example by SIGKILL or a power loss).
fn remove_stale_partials(models_dir: &Path, spec: &ModelSpec) -> Result<(), DownloadError> {
    let entries = match fs::read_dir(models_dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(io_err(models_dir)(err)),
    };
    let prefix = partial_prefix(spec);
    for entry in entries {
        let entry = entry.map_err(io_err(models_dir))?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if name.starts_with(&prefix) && name.ends_with(PARTIAL_SUFFIX) {
            let path = entry.path();
            match fs::remove_file(&path) {
                Ok(()) => {}
                Err(err) if err.kind() == io::ErrorKind::NotFound => {}
                Err(err) => return Err(io_err(&path)(err)),
            }
        }
    }
    Ok(())
}

/// Temp files start as owner-only. Model weights are not secret, and the
/// server may run as a different user than the one who downloaded them.
#[cfg(unix)]
fn make_world_readable(file: &File) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    file.set_permissions(fs::Permissions::from_mode(0o644))
}

#[cfg(not(unix))]
fn make_world_readable(_file: &File) -> io::Result<()> {
    Ok(())
}

/// Best-effort directory fsync so the rename survives a power loss.
fn sync_dir(dir: &Path) {
    #[cfg(unix)]
    if let Ok(handle) = File::open(dir) {
        let _ = handle.sync_all();
    }
    #[cfg(not(unix))]
    let _ = dir;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::io::BufRead;
    use std::net::{TcpListener, TcpStream};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    /// How the mock server answers one path.
    #[derive(Clone)]
    enum Route {
        Ok(Vec<u8>),
        /// Declares `declared` bytes but sends only `body`, then closes.
        Truncated {
            declared: usize,
            body: Vec<u8>,
        },
        Status(u16),
    }

    /// Minimal local HTTP/1.1 server. It runs on a detached thread for the
    /// life of the test process and counts every request it answers.
    struct MockServer {
        base: String,
        routes: Arc<Mutex<HashMap<String, Route>>>,
        hits: Arc<AtomicUsize>,
    }

    impl MockServer {
        fn start() -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let base = format!("http://{}", listener.local_addr().unwrap());
            let routes: Arc<Mutex<HashMap<String, Route>>> = Arc::default();
            let hits = Arc::new(AtomicUsize::new(0));
            let (thread_routes, thread_hits) = (routes.clone(), hits.clone());
            std::thread::spawn(move || {
                for stream in listener.incoming() {
                    let Ok(stream) = stream else { continue };
                    thread_hits.fetch_add(1, Ordering::SeqCst);
                    let _ = serve_one(stream, &thread_routes);
                }
            });
            Self { base, routes, hits }
        }

        fn route(&self, path: &str, route: Route) {
            self.routes.lock().unwrap().insert(path.to_owned(), route);
        }

        fn hits(&self) -> usize {
            self.hits.load(Ordering::SeqCst)
        }

        fn url(&self, path: &str) -> &'static str {
            format!("{}{path}", self.base).leak()
        }
    }

    fn serve_one(mut stream: TcpStream, routes: &Mutex<HashMap<String, Route>>) -> io::Result<()> {
        let mut reader = io::BufReader::new(stream.try_clone()?);
        let mut request_line = String::new();
        reader.read_line(&mut request_line)?;
        loop {
            let mut header = String::new();
            if reader.read_line(&mut header)? == 0 || header == "\r\n" {
                break;
            }
        }
        let path = request_line
            .split_whitespace()
            .nth(1)
            .unwrap_or("/")
            .to_owned();
        let route = routes
            .lock()
            .unwrap()
            .get(&path)
            .cloned()
            .unwrap_or(Route::Status(404));
        let (status, declared, body) = match route {
            Route::Ok(body) => (200, body.len(), body),
            Route::Truncated { declared, body } => (200, declared, body),
            Route::Status(code) => (code, 0, Vec::new()),
        };
        write!(
            stream,
            "HTTP/1.1 {status} X\r\nContent-Type: application/octet-stream\r\n\
             Content-Length: {declared}\r\nConnection: close\r\n\r\n"
        )?;
        stream.write_all(&body)?;
        stream.flush()
    }

    fn sha256_hex(bytes: &[u8]) -> &'static str {
        to_hex(&Sha256::digest(bytes)).leak()
    }

    fn fixture_bytes(len: usize, seed: u8) -> Vec<u8> {
        (0..len)
            .map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed))
            .collect()
    }

    fn spec(file_name: &'static str, url: &'static str, body: &[u8]) -> ModelSpec {
        ModelSpec {
            role: ModelRole::FaceDetection,
            name: "fixture model",
            model_version: "fixture-1",
            file_name,
            url,
            sha256: sha256_hex(body),
            size_bytes: body.len() as u64,
            license: "MIT",
        }
    }

    fn no_progress() -> impl FnMut(&ModelSpec, u64) {
        |_, _| {}
    }

    /// Names in `dir`, sorted, so tests can assert nothing else was left.
    fn dir_entries(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn nfr_007_download_places_verified_file_and_leaves_no_partials() {
        let server = MockServer::start();
        let body = fixture_bytes(200_000, 7);
        server.route("/a.onnx", Route::Ok(body.clone()));
        let spec = spec("a.onnx", server.url("/a.onnx"), &body);
        let dir = tempfile::tempdir().unwrap();
        let models_dir = dir.path().join("models");

        let mut last_progress = 0;
        let reports = ModelDownloader::new()
            .download_all(&models_dir, &[spec], &mut |_, received| {
                last_progress = received;
            })
            .unwrap();

        assert_eq!(reports.len(), 1);
        assert_eq!(reports[0].outcome, DownloadOutcome::Downloaded);
        assert_eq!(reports[0].path, models_dir.join("a.onnx"));
        assert_eq!(fs::read(models_dir.join("a.onnx")).unwrap(), body);
        assert_eq!(last_progress, body.len() as u64);
        assert_eq!(dir_entries(&models_dir), vec!["a.onnx"]);
    }

    #[test]
    fn nfr_007_checksum_mismatch_is_rejected_and_partial_removed() {
        let server = MockServer::start();
        let expected = fixture_bytes(4096, 1);
        let tampered = fixture_bytes(4096, 2);
        server.route("/m.onnx", Route::Ok(tampered));
        let spec = spec("m.onnx", server.url("/m.onnx"), &expected);
        let dir = tempfile::tempdir().unwrap();

        let err = ModelDownloader::new()
            .download_all(dir.path(), &[spec], &mut no_progress())
            .unwrap_err();

        assert!(
            matches!(err, DownloadError::ChecksumMismatch { expected, .. } if expected == spec.sha256),
            "unexpected error: {err}"
        );
        assert!(dir_entries(dir.path()).is_empty());
    }

    #[test]
    fn nfr_007_checksum_mismatch_keeps_existing_file_untouched_until_verified() {
        let server = MockServer::start();
        let expected = fixture_bytes(1024, 3);
        server.route("/k.onnx", Route::Ok(fixture_bytes(1024, 4)));
        let spec = spec("k.onnx", server.url("/k.onnx"), &expected);
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("k.onnx"), b"stale").unwrap();

        let err = ModelDownloader::new()
            .download_all(dir.path(), &[spec], &mut no_progress())
            .unwrap_err();

        assert!(matches!(err, DownloadError::ChecksumMismatch { .. }));
        assert_eq!(fs::read(dir.path().join("k.onnx")).unwrap(), b"stale");
        assert_eq!(dir_entries(dir.path()), vec!["k.onnx"]);
    }

    #[test]
    fn nfr_007_rerun_skips_verified_files_without_network_requests() {
        let server = MockServer::start();
        let first = fixture_bytes(10_000, 5);
        let second = fixture_bytes(20_000, 6);
        server.route("/one.onnx", Route::Ok(first.clone()));
        server.route("/two.onnx", Route::Ok(second.clone()));
        let manifest = [
            spec("one.onnx", server.url("/one.onnx"), &first),
            spec("two.onnx", server.url("/two.onnx"), &second),
        ];
        let dir = tempfile::tempdir().unwrap();
        let downloader = ModelDownloader::new();

        let initial = downloader
            .download_all(dir.path(), &manifest, &mut no_progress())
            .unwrap();
        assert!(
            initial
                .iter()
                .all(|r| r.outcome == DownloadOutcome::Downloaded)
        );
        let hits_after_first_run = server.hits();
        assert_eq!(hits_after_first_run, 2);

        let rerun = downloader
            .download_all(dir.path(), &manifest, &mut no_progress())
            .unwrap();
        assert!(
            rerun
                .iter()
                .all(|r| r.outcome == DownloadOutcome::AlreadyVerified)
        );
        assert_eq!(server.hits(), hits_after_first_run);
        assert_eq!(fs::read(dir.path().join("one.onnx")).unwrap(), first);
        assert_eq!(fs::read(dir.path().join("two.onnx")).unwrap(), second);
    }

    #[test]
    fn nfr_007_corrupt_existing_file_is_replaced_by_verified_download() {
        let server = MockServer::start();
        let body = fixture_bytes(8192, 9);
        server.route("/c.onnx", Route::Ok(body.clone()));
        let spec = spec("c.onnx", server.url("/c.onnx"), &body);
        let dir = tempfile::tempdir().unwrap();
        let mut corrupt = body.clone();
        corrupt[100] ^= 0xff;
        fs::write(dir.path().join("c.onnx"), &corrupt).unwrap();

        let reports = ModelDownloader::new()
            .download_all(dir.path(), &[spec], &mut no_progress())
            .unwrap();

        assert_eq!(reports[0].outcome, DownloadOutcome::Replaced);
        assert_eq!(fs::read(dir.path().join("c.onnx")).unwrap(), body);
        assert_eq!(dir_entries(dir.path()), vec!["c.onnx"]);
    }

    #[test]
    fn nfr_007_interrupted_download_cleans_up_partial() {
        let server = MockServer::start();
        let body = fixture_bytes(50_000, 10);
        server.route(
            "/t.onnx",
            Route::Truncated {
                declared: body.len(),
                body: body[..10_000].to_vec(),
            },
        );
        let spec = spec("t.onnx", server.url("/t.onnx"), &body);
        let dir = tempfile::tempdir().unwrap();

        let err = ModelDownloader::new()
            .download_all(dir.path(), &[spec], &mut no_progress())
            .unwrap_err();

        assert!(
            matches!(
                err,
                DownloadError::Transfer { .. } | DownloadError::SizeMismatch { .. }
            ),
            "unexpected error: {err}"
        );
        assert!(dir_entries(dir.path()).is_empty());
    }

    #[test]
    fn nfr_007_size_mismatch_and_http_errors_leave_no_file() {
        let server = MockServer::start();
        let expected = fixture_bytes(2048, 11);
        server.route("/big.onnx", Route::Ok(fixture_bytes(4096, 11)));
        server.route("/gone.onnx", Route::Status(404));
        let oversize = spec("big.onnx", server.url("/big.onnx"), &expected);
        let missing = spec("gone.onnx", server.url("/gone.onnx"), &expected);
        let dir = tempfile::tempdir().unwrap();
        let downloader = ModelDownloader::new();

        let err = downloader
            .download_all(dir.path(), &[oversize], &mut no_progress())
            .unwrap_err();
        assert!(
            matches!(
                err,
                DownloadError::SizeMismatch {
                    expected: 2048,
                    actual: 4096,
                    ..
                }
            ),
            "unexpected error: {err}"
        );

        let err = downloader
            .download_all(dir.path(), &[missing], &mut no_progress())
            .unwrap_err();
        assert!(
            matches!(err, DownloadError::Http { .. }),
            "unexpected error: {err}"
        );
        assert!(dir_entries(dir.path()).is_empty());
    }

    #[test]
    fn nfr_007_stale_partials_from_killed_runs_are_removed() {
        let server = MockServer::start();
        let body = fixture_bytes(1000, 12);
        server.route("/s.onnx", Route::Ok(body.clone()));
        let spec = spec("s.onnx", server.url("/s.onnx"), &body);
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(".s.onnx.abc123.partial"), b"half").unwrap();
        fs::write(dir.path().join("unrelated.txt"), b"keep").unwrap();

        ModelDownloader::new()
            .download_all(dir.path(), &[spec], &mut no_progress())
            .unwrap();

        assert_eq!(dir_entries(dir.path()), vec!["s.onnx", "unrelated.txt"]);
    }

    #[test]
    fn nfr_007_verify_file_checks_size_and_checksum() {
        let body = fixture_bytes(512, 13);
        let spec = spec("v.onnx", "http://192.0.2.1/v.onnx", &body);
        let dir = tempfile::tempdir().unwrap();
        let path = spec.path_in(dir.path());

        assert_eq!(
            verify_file(&path, &spec).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
        fs::write(&path, &body).unwrap();
        assert!(verify_file(&path, &spec).unwrap());
        assert_eq!(sha256_file(&path).unwrap(), spec.sha256);
        let mut flipped = body.clone();
        flipped[0] ^= 1;
        fs::write(&path, &flipped).unwrap();
        assert!(!verify_file(&path, &spec).unwrap());
    }

    #[test]
    fn nfr_007_manifest_pins_https_onnx_files_with_checksums() {
        let mut file_names = std::collections::HashSet::new();
        let mut versions = std::collections::HashSet::new();
        for spec in MODEL_MANIFEST {
            assert!(spec.url.starts_with("https://"), "{}", spec.name);
            assert!(spec.file_name.ends_with(".onnx"), "{}", spec.name);
            assert!(!spec.file_name.contains(['/', '\\']), "{}", spec.name);
            assert_eq!(spec.sha256.len(), 64, "{}", spec.name);
            assert!(
                spec.sha256
                    .chars()
                    .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c)),
                "{}",
                spec.name
            );
            assert!(spec.size_bytes > 0, "{}", spec.name);
            assert!(file_names.insert(spec.file_name), "{}", spec.name);
            assert!(versions.insert(spec.model_version), "{}", spec.name);
        }
        let roles: Vec<ModelRole> = MODEL_MANIFEST.iter().map(|s| s.role).collect();
        assert_eq!(
            roles,
            vec![
                ModelRole::FaceDetection,
                ModelRole::FaceEmbedding,
                ModelRole::AntiSpoofing
            ]
        );
    }
}
