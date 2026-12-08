//! CPU-only post-lock `Kiosk` latency benchmark (`FR-29`, `NFR-008`,
//! ADR 0003).
//!
//! Run it in release mode after `cargo run -- models download`:
//!
//! ```text
//! cargo bench --locked --bench kiosk_latency
//! ```
//!
//! It needs PostgreSQL + `pgvector` at `TEST_DATABASE_URL` (or
//! `DATABASE_URL`), from the environment or `.env`, and the `facenox` and
//! `AuraFace` weights in `MODELS_DIR` (default `models/`). Each run:
//!
//! 1. Creates a throwaway database, applies every migration, and drops the
//!    database at the end, pass or fail.
//! 2. Builds one deterministic synthetic camera frame per scanned `Person`.
//!    It keeps only frames that the real `facenox` model scores at or above
//!    the default liveness threshold, and embeds each kept frame once with
//!    the real `AuraFace` model.
//! 3. Seeds 5,000 active, consented `Persons` (adult `Consent Records`)
//!    with one 512-d `pgvector` embedding each: the scanned `Persons` get
//!    their frame's `AuraFace` embedding, the rest get seeded random unit
//!    vectors. It seeds 4 active `Kiosks`, runs `ANALYZE`, and checks that
//!    the lookup plan uses `face_embeddings_embedding_hnsw_idx`.
//! 4. Runs one warm-up scan per `Kiosk`, then times
//!    [`ScanPipeline::process_locked_face`] for 30 scans per `Kiosk` across
//!    4 concurrent Tokio tasks, back to back with no pause between scans.
//!    Each timed call is the full post-lock path: crops, `facenox`,
//!    `AuraFace`, the HNSW lookup, the `Attendance Record` commit, the live
//!    update, and the Guard Undo token. Every scan uses a different
//!    `Person`, so none hits the 60-second cooldown.
//! 5. Prints p50, p95, p99, min, max, mean, and throughput, then fails
//!    unless p95 is at or under 500 ms and no transaction was dropped or
//!    failed.
//!
//! The frames are synthetic, so nothing here holds a real face (`NFR-003`).
//! `cargo test` and `cargo clippy --all-targets` only compile this file.
//! When run without `--bench` (for example by `cargo test --benches`) it
//! prints a note and exits without touching the database or the models.

use std::path::PathBuf;
use std::process::ExitCode;
use std::str::FromStr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, bail, ensure};
use facerecog::attendance::UndoTokenStore;
use facerecog::config::EnvSource;
use facerecog::kiosks::scan_ws::{ScanPipeline, ScanResult, ScanResultKind};
use facerecog::realtime::RealtimeBus;
use facerecog::recognition::bench_stats::{LatencyBudget, LatencySummary, millis};
use facerecog::recognition::{
    ARCFACE_TEMPLATE_112, AURAFACE_GLINTR100, BoundingBox, EMBEDDING_DIM, Embedding512,
    FACENOX_ANTISPOOF_98_20, FaceDetection, FaceRecognizer, Landmarks5, OnnxFaceRecognizer, Point2,
    RecognitionConfig, RgbFrame, VerificationInput, VerificationThresholds, Verifier,
    explain_top_matches,
};
use facerecog::scan_events::ScanEventLog;
use sqlx::postgres::{PgConnectOptions, PgPool, PgPoolOptions};
use sqlx::{AssertSqlSafe, Connection, PgConnection};
use uuid::Uuid;

/// Enrolled `Persons` in the HNSW index (`NFR-008`).
const ENROLLED_PERSONS: usize = 5_000;
/// Concurrent `Kiosks` (`NFR-008`).
const KIOSKS: usize = 4;
/// Untimed scans per `Kiosk` before timing starts.
const WARMUP_SCANS_PER_KIOSK: usize = 1;
/// Timed scans per `Kiosk`: 4 x 30 = 120 timed transactions.
const TIMED_SCANS_PER_KIOSK: usize = 30;
/// Most candidate frames to try before giving up on finding enough frames
/// that `facenox` scores as live.
const MAX_FRAME_CANDIDATES: u64 = 20_000;
/// A timed scan that takes longer than this counts as dropped.
const SCAN_TIMEOUT: Duration = Duration::from_secs(30);
/// Name of the HNSW index the lookup must use.
const HNSW_INDEX: &str = "face_embeddings_embedding_hnsw_idx";
/// Embeddings per bulk insert statement.
const INSERT_CHUNK: usize = 500;

const FRAME_WIDTH: u32 = 640;
const FRAME_HEIGHT: u32 = 480;

#[tokio::main(flavor = "multi_thread")]
async fn main() -> ExitCode {
    if !std::env::args().any(|arg| arg == "--bench") {
        println!(
            "kiosk_latency: skipped (not run by `cargo bench`). \
             Run `cargo bench --locked --bench kiosk_latency`."
        );
        return ExitCode::SUCCESS;
    }
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn,sqlx::query=error")),
        )
        .init();

    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("kiosk_latency: FAILED: {err:#}");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> anyhow::Result<()> {
    let env = EnvSource::load();
    let models_dir = models_dir(&env);
    for spec in [FACENOX_ANTISPOOF_98_20, AURAFACE_GLINTR100] {
        ensure!(
            spec.path_in(&models_dir).is_file(),
            "{} weights ({}) not found in MODELS_DIR ({}). \
             Run `cargo run -- models download` (or `facerecog models download`) first",
            spec.name,
            spec.file_name,
            models_dir.display()
        );
    }

    let db = BenchDb::create(&env).await?;
    let result = bench(&db.pool, &models_dir).await;
    db.drop().await?;
    result
}

fn models_dir(env: &EnvSource) -> PathBuf {
    let dir = PathBuf::from(env.get("MODELS_DIR").unwrap_or_else(|| "models".into()));
    if dir.is_absolute() {
        dir
    } else {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(dir)
    }
}

async fn bench(pool: &PgPool, models_dir: &std::path::Path) -> anyhow::Result<()> {
    print_host();

    let started = Instant::now();
    let dir = models_dir.to_path_buf();
    let recognizer: Arc<OnnxFaceRecognizer> = Arc::new(
        tokio::task::spawn_blocking(move || {
            OnnxFaceRecognizer::from_models_dir(&dir, RecognitionConfig::default())
        })
        .await?
        .context("loading facenox and AuraFace")?,
    );
    println!(
        "models: {} + {} on CPU, {} intra-op threads each, loaded in {:.1} s",
        recognizer.liveness_model_version(),
        recognizer.embedding_model_version(),
        RecognitionConfig::default().intra_threads,
        started.elapsed().as_secs_f64()
    );
    ensure!(
        recognizer.embedding_model_version() == AURAFACE_GLINTR100.model_version,
        "AuraFace model version mismatch"
    );

    let scans_needed = KIOSKS * (WARMUP_SCANS_PER_KIOSK + TIMED_SCANS_PER_KIOSK);
    let started = Instant::now();
    let faces = {
        let recognizer = Arc::clone(&recognizer);
        tokio::task::spawn_blocking(move || build_scan_faces(recognizer.as_ref(), scans_needed))
            .await??
    };
    println!(
        "frames: {} built, liveness-checked, and embedded in {:.1} s",
        faces.len(),
        started.elapsed().as_secs_f64()
    );

    let started = Instant::now();
    let kiosk_ids = seed(pool, &faces).await?;
    println!(
        "seeded: {ENROLLED_PERSONS} active consented Persons with one 512-d embedding each \
         and {KIOSKS} active Kiosks in {:.1} s",
        started.elapsed().as_secs_f64()
    );

    let plan = explain_top_matches(pool, &faces[0].embedding, 1).await?;
    ensure!(
        plan.iter().any(|line| line.contains(HNSW_INDEX)),
        "the lookup plan does not use {HNSW_INDEX}:\n{}",
        plan.join("\n")
    );
    println!("HNSW plan: uses {HNSW_INDEX}");
    for line in plan.iter().filter(|line| line.contains(HNSW_INDEX)) {
        println!("  {}", line.trim());
    }

    let verifier = Verifier::new(recognizer, ScanEventLog::new(pool.clone()));
    let pipeline = ScanPipeline::new(
        pool.clone(),
        RealtimeBus::new(),
        UndoTokenStore::new(),
        verifier,
    );

    // Each Kiosk owns its own slice of scanned Persons: the first
    // WARMUP_SCANS_PER_KIOSK are warm-up scans, the rest are timed.
    let faces = Arc::new(faces);
    let per_kiosk = WARMUP_SCANS_PER_KIOSK + TIMED_SCANS_PER_KIOSK;

    let warmup =
        futures_util::future::join_all(kiosk_ids.iter().enumerate().map(|(kiosk, &kiosk_id)| {
            let pipeline = pipeline.clone();
            let faces = Arc::clone(&faces);
            tokio::spawn(async move {
                let mut outcomes = Vec::new();
                for face in &faces[kiosk * per_kiosk..kiosk * per_kiosk + WARMUP_SCANS_PER_KIOSK] {
                    let result = pipeline
                        .process_locked_face(kiosk_id, &face.frame, &face.detection)
                        .await;
                    outcomes.push(check_result(&result, face));
                }
                outcomes
            })
        }))
        .await;
    for outcomes in warmup {
        for outcome in outcomes? {
            outcome.context("warm-up scan did not record a CheckedIn Attendance Record")?;
        }
    }
    println!("warm-up: {WARMUP_SCANS_PER_KIOSK} scan per Kiosk, all CheckedIn");

    let barrier = Arc::new(tokio::sync::Barrier::new(KIOSKS));
    let timed_started = Instant::now();
    let streams =
        futures_util::future::join_all(kiosk_ids.iter().enumerate().map(|(kiosk, &kiosk_id)| {
            let pipeline = pipeline.clone();
            let faces = Arc::clone(&faces);
            let barrier = Arc::clone(&barrier);
            tokio::spawn(async move {
                let first = kiosk * per_kiosk + WARMUP_SCANS_PER_KIOSK;
                barrier.wait().await;
                let mut stream = KioskStream::default();
                for face in &faces[first..first + TIMED_SCANS_PER_KIOSK] {
                    let started = Instant::now();
                    let result = tokio::time::timeout(
                        SCAN_TIMEOUT,
                        pipeline.process_locked_face(kiosk_id, &face.frame, &face.detection),
                    )
                    .await;
                    let elapsed = started.elapsed();
                    match result {
                        Err(_) => stream.dropped += 1,
                        Ok(result) => match check_result(&result, face) {
                            Ok(()) => stream.latencies.push(elapsed),
                            Err(err) => {
                                eprintln!("kiosk {}: {err:#}", kiosk + 1);
                                stream.failed += 1;
                            }
                        },
                    }
                }
                stream
            })
        }))
        .await;
    let wall = timed_started.elapsed();

    let mut latencies = Vec::new();
    let mut dropped = 0;
    let mut failed = 0;
    for (kiosk, stream) in streams.into_iter().enumerate() {
        match stream {
            Ok(stream) => {
                if let Some(summary) = LatencySummary::from_samples(&stream.latencies) {
                    println!("kiosk {}: {summary}", kiosk + 1);
                }
                latencies.extend(stream.latencies);
                dropped += stream.dropped;
                failed += stream.failed;
            }
            // A panicked stream loses every scan it had left.
            Err(err) => {
                eprintln!("kiosk {} task failed: {err}", kiosk + 1);
                dropped += TIMED_SCANS_PER_KIOSK;
            }
        }
    }

    // Every successful timed scan must have committed exactly one open
    // face check-in. Anything missing in the database counts as dropped.
    let committed: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM attendance_records
         WHERE status = 'open' AND check_in_method = 'face'",
    )
    .fetch_one(pool)
    .await?;
    let expected = (KIOSKS * WARMUP_SCANS_PER_KIOSK + latencies.len()) as i64;
    if committed < expected {
        dropped += usize::try_from(expected - committed).unwrap_or(usize::MAX);
    }
    ensure!(
        committed <= expected + (failed as i64),
        "found {committed} committed check-ins, expected {expected}"
    );

    let summary = LatencySummary::from_samples(&latencies)
        .context("no timed transaction completed successfully")?;
    let attempted = KIOSKS * TIMED_SCANS_PER_KIOSK;
    println!();
    println!("NFR-008 post-lock latency ({KIOSKS} concurrent Kiosks, {ENROLLED_PERSONS} Persons)");
    println!(
        "  transactions: {attempted} attempted, {} committed",
        summary.count
    );
    println!("  dropped: {dropped}, failed: {failed}");
    println!("  p50: {:.3} ms", millis(summary.p50));
    println!("  p95: {:.3} ms", millis(summary.p95));
    println!("  p99: {:.3} ms", millis(summary.p99));
    println!(
        "  min: {:.3} ms, mean: {:.3} ms, max: {:.3} ms",
        millis(summary.min),
        millis(summary.mean),
        millis(summary.max)
    );
    println!(
        "  throughput: {:.2} transactions/s over {:.2} s",
        summary.count as f64 / wall.as_secs_f64(),
        wall.as_secs_f64()
    );

    let budget = LatencyBudget::NFR_008;
    let violations = budget.check(&summary, dropped, failed);
    if violations.is_empty() {
        println!(
            "  verdict: PASS (p95 <= {:.0} ms, 0 dropped, 0 failed)",
            millis(budget.p95_limit)
        );
        Ok(())
    } else {
        let reasons: Vec<String> = violations.iter().map(ToString::to_string).collect();
        println!("  verdict: FAIL ({})", reasons.join("; "));
        bail!("NFR-008 budget missed: {}", reasons.join("; "))
    }
}

#[derive(Default)]
struct KioskStream {
    latencies: Vec<Duration>,
    dropped: usize,
    failed: usize,
}

/// Passes only a genuine `CheckedIn` for the expected `Person` with an Undo
/// token.
fn check_result(result: &ScanResult, face: &ScanFace) -> anyhow::Result<()> {
    ensure!(
        result.outcome == ScanResultKind::CheckedIn,
        "expected CheckedIn, got {:?}",
        result.outcome
    );
    let confirmation = result
        .confirmation
        .as_ref()
        .context("CheckedIn without a confirmation")?;
    ensure!(
        confirmation.full_name == face.full_name,
        "matched the wrong Person"
    );
    ensure!(
        confirmation.undo.is_some(),
        "no Guard Undo token was issued"
    );
    Ok(())
}

fn print_host() {
    let cpu = std::fs::read_to_string("/proc/cpuinfo")
        .ok()
        .and_then(|info| {
            info.lines()
                .find(|line| line.starts_with("model name"))
                .and_then(|line| line.split_once(':'))
                .map(|(_, name)| name.trim().to_owned())
        })
        .unwrap_or_else(|| "unknown CPU".to_owned());
    let threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(0);
    println!("host: {cpu}, {threads} hardware threads, CPU-only ONNX Runtime");
}

// ---------------------------------------------------------------------------
// Throwaway database
// ---------------------------------------------------------------------------

struct BenchDb {
    pool: PgPool,
    admin: PgConnectOptions,
    name: String,
}

impl BenchDb {
    async fn create(env: &EnvSource) -> anyhow::Result<Self> {
        let url = env
            .get("TEST_DATABASE_URL")
            .or_else(|| env.get("DATABASE_URL"))
            .context("set TEST_DATABASE_URL (or DATABASE_URL) to a PostgreSQL + pgvector server")?;
        let admin = PgConnectOptions::from_str(&url)
            .context("TEST_DATABASE_URL must be a valid PostgreSQL URL")?;
        let name = format!("facerecog_bench_{}", Uuid::new_v4().simple());

        let mut conn = PgConnection::connect_with(&admin)
            .await
            .context("connecting to the PostgreSQL server")?;
        // The name is a generated UUID, so interpolating it is injection-safe.
        sqlx::raw_sql(AssertSqlSafe(format!(r#"CREATE DATABASE "{name}""#)))
            .execute(&mut conn)
            .await
            .context("creating the throwaway benchmark database")?;
        conn.close().await.ok();

        let db_options = admin.clone().database(&name);
        let pool = PgPoolOptions::new()
            .max_connections(16)
            .connect_with(db_options)
            .await;
        let db = match pool {
            Ok(pool) => Self { pool, admin, name },
            Err(err) => {
                drop_database(&admin, &name).await.ok();
                return Err(err).context("connecting to the throwaway benchmark database");
            }
        };
        if let Err(err) = facerecog::db::migrate(&db.pool).await {
            db.drop().await.ok();
            return Err(err).context("applying migrations");
        }
        Ok(db)
    }

    async fn drop(self) -> anyhow::Result<()> {
        self.pool.close().await;
        drop_database(&self.admin, &self.name).await
    }
}

async fn drop_database(admin: &PgConnectOptions, name: &str) -> anyhow::Result<()> {
    let mut conn = PgConnection::connect_with(admin).await?;
    sqlx::raw_sql(AssertSqlSafe(format!(
        r#"DROP DATABASE IF EXISTS "{name}" WITH (FORCE)"#
    )))
    .execute(&mut conn)
    .await
    .context("dropping the throwaway benchmark database")?;
    conn.close().await.ok();
    Ok(())
}

// ---------------------------------------------------------------------------
// Seeding
// ---------------------------------------------------------------------------

/// Seeds every `Person`, `Consent Record`, and embedding, plus the
/// `Kiosks`. Returns the `Kiosk` IDs.
async fn seed(pool: &PgPool, faces: &[ScanFace]) -> anyhow::Result<Vec<Uuid>> {
    let mut rng = SplitMix64::new(0x5EED_F00D);
    let mut person_ids = Vec::with_capacity(ENROLLED_PERSONS);
    let mut given_names = Vec::with_capacity(ENROLLED_PERSONS);
    let mut family_names = Vec::with_capacity(ENROLLED_PERSONS);
    let mut vectors = Vec::with_capacity(ENROLLED_PERSONS);
    for index in 0..ENROLLED_PERSONS {
        person_ids.push(Uuid::new_v4());
        match faces.get(index) {
            Some(face) => {
                let (given, family) = face.full_name.split_once(' ').expect("two-part name");
                given_names.push(given.to_owned());
                family_names.push(family.to_owned());
                vectors.push(vector_text(face.embedding.vector.as_slice()));
            }
            None => {
                given_names.push("Enrolled".to_owned());
                family_names.push(format!("Person{index:05}"));
                vectors.push(vector_text(random_unit_vector(&mut rng).as_slice()));
            }
        }
    }

    let mut tx = pool.begin().await?;
    sqlx::query(
        "INSERT INTO people (id, person_type, academic_level, given_name, family_name)
         SELECT id, 'student', 'college', given, family
         FROM UNNEST($1::uuid[], $2::text[], $3::text[]) AS t(id, given, family)",
    )
    .bind(&person_ids)
    .bind(&given_names)
    .bind(&family_names)
    .execute(&mut *tx)
    .await
    .context("seeding Persons")?;

    // Adult Consent Records, one per Person (NFR-003).
    let consent_ids: Vec<Uuid> = person_ids.iter().map(|_| Uuid::new_v4()).collect();
    sqlx::query(
        "INSERT INTO consent_records (id, person_id, is_minor, privacy_notice_version)
         SELECT id, person_id, FALSE, 'bench'
         FROM UNNEST($1::uuid[], $2::uuid[]) AS t(id, person_id)",
    )
    .bind(&consent_ids)
    .bind(&person_ids)
    .execute(&mut *tx)
    .await
    .context("seeding Consent Records")?;

    for start in (0..ENROLLED_PERSONS).step_by(INSERT_CHUNK) {
        let end = (start + INSERT_CHUNK).min(ENROLLED_PERSONS);
        sqlx::query(
            "INSERT INTO face_embeddings (person_id, consent_record_id, embedding, model_version)
             SELECT person_id, consent_id, embedding::vector, $4
             FROM UNNEST($1::uuid[], $2::uuid[], $3::text[]) AS t(person_id, consent_id, embedding)",
        )
        .bind(&person_ids[start..end])
        .bind(&consent_ids[start..end])
        .bind(&vectors[start..end])
        .bind(AURAFACE_GLINTR100.model_version)
        .execute(&mut *tx)
        .await
        .context("seeding face embeddings")?;
    }

    let mut kiosk_ids = Vec::with_capacity(KIOSKS);
    for kiosk in 1..=KIOSKS {
        let id: Uuid = sqlx::query_scalar("INSERT INTO kiosks (name) VALUES ($1) RETURNING id")
            .bind(format!("Bench Kiosk {kiosk}"))
            .fetch_one(&mut *tx)
            .await
            .context("seeding Kiosks")?;
        kiosk_ids.push(id);
    }
    tx.commit().await?;

    sqlx::query("ANALYZE people, consent_records, face_embeddings, kiosks")
        .execute(pool)
        .await?;

    let (people, embeddings): (i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM people WHERE status = 'active'),
                (SELECT count(*) FROM face_embeddings fe
                 JOIN consent_records cr ON cr.id = fe.consent_record_id
                 WHERE cr.withdrawn_at IS NULL)",
    )
    .fetch_one(pool)
    .await?;
    ensure!(
        people == ENROLLED_PERSONS as i64 && embeddings == ENROLLED_PERSONS as i64,
        "seeded {people} active Persons and {embeddings} consented embeddings"
    );
    Ok(kiosk_ids)
}

/// `pgvector` text form. Rust prints each `f32` in its shortest
/// round-trip form, so the stored vector equals the embedding exactly.
fn vector_text(values: &[f32]) -> String {
    let parts: Vec<String> = values.iter().map(f32::to_string).collect();
    format!("[{}]", parts.join(","))
}

fn random_unit_vector(rng: &mut SplitMix64) -> Embedding512 {
    let raw: Vec<f32> = (0..EMBEDDING_DIM).map(|_| rng.gaussian() as f32).collect();
    Embedding512::from_model_output(&raw).expect("a random Gaussian vector normalizes")
}

// ---------------------------------------------------------------------------
// Synthetic scan frames
// ---------------------------------------------------------------------------

/// One scanned `Person`: a camera frame, its locked face, the `AuraFace`
/// embedding enrolled for it, and the name the confirmation must show.
struct ScanFace {
    frame: RgbFrame,
    detection: FaceDetection,
    embedding: facerecog::recognition::FaceEmbedding,
    full_name: String,
}

/// Builds `count` frames that the real `facenox` model scores as live under
/// the default threshold, and embeds each once with the real `AuraFace`.
fn build_scan_faces(
    recognizer: &OnnxFaceRecognizer,
    count: usize,
) -> anyhow::Result<Vec<ScanFace>> {
    let threshold = VerificationThresholds::default().liveness;
    let mut faces = Vec::with_capacity(count);
    let mut tried = 0;
    for seed in 0..MAX_FRAME_CANDIDATES {
        if faces.len() == count {
            break;
        }
        tried += 1;
        let (frame, detection) = synthetic_frame(seed);
        let input = VerificationInput::from_detection(Uuid::nil(), &frame, &detection)?;
        let liveness = recognizer.evaluate_liveness(&input.liveness_crop)?;
        if !liveness.is_live(threshold) {
            continue;
        }
        let embedding = recognizer.extract_embedding(&input.embedding_crop)?;
        faces.push(ScanFace {
            frame,
            detection,
            embedding,
            full_name: format!("Scanned Person{:05}", faces.len()),
        });
    }
    ensure!(
        faces.len() == count,
        "only {} of {tried} synthetic frames passed facenox at the {threshold} liveness \
         threshold; {count} are needed",
        faces.len()
    );
    println!(
        "frames: {count} of {tried} candidates passed facenox at the default {threshold} \
         liveness threshold"
    );
    Ok(faces)
}

/// A deterministic `640x480` synthetic frame with one face-like shape and
/// the 5 landmarks a stability lock would hand over. `seed` varies the
/// geometry, skin tone, hair, background, and texture.
fn synthetic_frame(seed: u64) -> (RgbFrame, FaceDetection) {
    let mut rng = SplitMix64::new(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xFACE);
    let mut jitter = |range: f32| (rng.unit() as f32 * 2.0 - 1.0) * range;

    let scale = 2.0 + jitter(0.25);
    let center = Point2::new(
        FRAME_WIDTH as f32 / 2.0 + jitter(30.0),
        FRAME_HEIGHT as f32 / 2.0 + jitter(20.0),
    );
    // ARCFACE_TEMPLATE_112 is centered near (56, 72) in its 112x112 crop.
    let mut points = ARCFACE_TEMPLATE_112.map(|p| {
        Point2::new(
            center.x + (p.x - 56.0) * scale,
            center.y + (p.y - 72.0) * scale,
        )
    });
    for point in &mut points {
        point.x += jitter(4.0);
        point.y += jitter(4.0);
    }
    let landmarks = Landmarks5 {
        right_eye: points[0],
        left_eye: points[1],
        nose_tip: points[2],
        right_mouth: points[3],
        left_mouth: points[4],
    };

    let face_rx = 48.0 * scale + jitter(6.0);
    let face_ry = 62.0 * scale + jitter(6.0);
    let skin = [
        170.0 + jitter(50.0),
        125.0 + jitter(35.0),
        100.0 + jitter(30.0),
    ];
    let hair = [
        40.0 + jitter(35.0),
        30.0 + jitter(25.0),
        25.0 + jitter(20.0),
    ];
    let background = [
        120.0 + jitter(80.0),
        120.0 + jitter(80.0),
        120.0 + jitter(80.0),
    ];
    let hairline = center.y - face_ry * (0.55 + jitter(0.15));
    let eye_r = 6.0 * scale / 2.0 + jitter(1.5);
    let mouth_y = (points[3].y + points[4].y) / 2.0;
    // Low-frequency texture waves so every frame embeds differently.
    let waves: Vec<(f32, f32, f32, f32)> = (0..6)
        .map(|_| {
            (
                0.01 + jitter(0.008).abs() * 4.0,
                0.01 + jitter(0.008).abs() * 4.0,
                jitter(std::f32::consts::PI),
                8.0 + jitter(6.0),
            )
        })
        .collect();

    let mut data = Vec::with_capacity((FRAME_WIDTH * FRAME_HEIGHT * 3) as usize);
    let mut noise = SplitMix64::new(seed ^ 0xA5A5_5A5A);
    for y in 0..FRAME_HEIGHT {
        for x in 0..FRAME_WIDTH {
            let (fx, fy) = (x as f32, y as f32);
            let dx = (fx - center.x) / face_rx;
            let dy = (fy - center.y) / face_ry;
            let inside = dx * dx + dy * dy;
            let mut rgb = if inside <= 1.0 {
                if fy < hairline {
                    hair
                } else {
                    // Soft shading toward the face edge.
                    let shade = 1.0 - 0.25 * inside;
                    skin.map(|c| c * shade)
                }
            } else if inside <= 1.35 && fy < center.y {
                hair
            } else {
                let fade = fy / FRAME_HEIGHT as f32;
                background.map(|c| c * (0.8 + 0.3 * fade))
            };

            if inside <= 1.0 && fy >= hairline {
                for eye in &points[..2] {
                    let d = ((fx - eye.x).powi(2) + (fy - eye.y).powi(2)).sqrt();
                    if d < eye_r {
                        rgb = [30.0, 25.0, 25.0];
                    } else if d < eye_r * 1.8 {
                        rgb = [235.0, 230.0, 225.0];
                    }
                }
                let nose = points[2];
                if (fx - nose.x).abs() < 4.0 * scale / 2.0 && fy > nose.y - 18.0 && fy < nose.y {
                    rgb = rgb.map(|c| c * 0.85);
                }
                if fx > points[3].x && fx < points[4].x && (fy - mouth_y).abs() < 2.5 * scale / 2.0
                {
                    rgb = [120.0, 45.0, 50.0];
                }
            }

            let wave: f32 = waves
                .iter()
                .map(|(kx, ky, phase, amp)| amp * (kx * fx + ky * fy + phase).sin())
                .sum();
            let grain = (noise.unit() as f32 - 0.5) * 10.0;
            data.extend(rgb.map(|c| (c + wave + grain).clamp(0.0, 255.0) as u8));
        }
    }

    let detection = FaceDetection {
        bbox: BoundingBox::new(
            center.x - face_rx,
            center.y - face_ry,
            face_rx * 2.0,
            face_ry * 2.0,
        ),
        score: 0.95,
        landmarks,
    };
    let frame = RgbFrame::from_raw(FRAME_WIDTH, FRAME_HEIGHT, data).expect("valid frame size");
    (frame, detection)
}

/// Small deterministic PRNG so runs repeat without a `rand` dependency.
struct SplitMix64(u64);

impl SplitMix64 {
    fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform in `[0, 1)`.
    fn unit(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }

    /// Standard normal, by Box-Muller.
    fn gaussian(&mut self) -> f64 {
        let u1 = self.unit().max(f64::MIN_POSITIVE);
        let u2 = self.unit();
        (-2.0 * u1.ln()).sqrt() * (2.0 * std::f64::consts::PI * u2).cos()
    }
}
