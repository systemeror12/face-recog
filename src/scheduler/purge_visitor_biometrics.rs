//! Daily retention purge of opt-in `Visitor` biometrics (NFR-005, NFR-006,
//! FR-5 D3).
//!
//! Deletes the face embeddings and enrollment photo files of every `Visitor`
//! whose `visitor_biometric_retention_days` (default 30) have passed since
//! the later of their last visit and their biometric enrollment. A `Visitor`
//! who enrolled and never came therefore expires too. The profile, `Consent
//! Records`, and `Attendance Records` stay, and no other `Person` is touched.
//!
//! The two dates come from:
//!
//! - Last visit: the latest check-in or check-out that was not voided.
//! - Enrollment: the newest embedding. A photo left without embeddings (after
//!   a consent withdrawal, for example) counts from the newest `Consent
//!   Record`, else from the profile's creation.
//!
//! One transaction does the whole run:
//!
//! 1. Take the purge's advisory lock, so concurrent runs go one at a time.
//! 2. Lock the `people` row of each expired `Visitor`, then check the expiry
//!    again. Check-in and enrollment need that row, so a `Visitor` who comes
//!    back meanwhile either keeps their biometrics or waits for the purge.
//! 3. Delete the photo files, then the rows that name them, and append the
//!    `Audit Log` summary, which holds only counts.
//!
//! Files go before the commit because the rows are the only record of where
//! they are. If the transaction then fails, the next run finds the files
//! already gone and finishes the job. If a file cannot be deleted, the path
//! that names it stays, so the next daily run tries that file again. All
//! other expired biometrics are still deleted.

use std::collections::BTreeMap;
use std::io;
use std::path::{Component, Path, PathBuf};

use chrono::{DateTime, TimeDelta, Utc};
use futures_util::FutureExt;
use futures_util::future::BoxFuture;
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

use super::runner::{Job, JobContext, JobError, RunTrigger, lock_run};
use crate::audit::{self, AuditActor, AuditEntry};
use crate::settings::kiosk_settings;

/// `Audit Log` action of a purge summary.
pub const AUDIT_ACTION: &str = "visitor.biometric_retention_purge";

/// Advisory lock key held for a whole purge (ASCII "FRVISPUR").
pub const PURGE_LOCK_KEY: i64 = 0x4652_5649_5350_5552;

/// The scheduled job. See the module docs.
#[derive(Debug, Clone)]
pub struct PurgeVisitorBiometrics {
    media_dir: PathBuf,
}

impl PurgeVisitorBiometrics {
    /// `media_dir` is the media volume that stored photo paths are relative
    /// to.
    pub fn new(media_dir: impl Into<PathBuf>) -> Self {
        Self {
            media_dir: media_dir.into(),
        }
    }
}

impl Job for PurgeVisitorBiometrics {
    fn name(&self) -> &'static str {
        "purge_visitor_biometrics"
    }

    fn run<'a>(&'a self, ctx: &'a JobContext) -> BoxFuture<'a, Result<(), JobError>> {
        async move {
            purge(&ctx.pool, &self.media_dir, ctx.now, ctx.trigger).await?;
            Ok(())
        }
        .boxed()
    }
}

/// What one run deleted.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Purged {
    pub embeddings: u64,
    /// Files removed from disk. A file that was already gone is not counted.
    pub photos: u64,
}

/// Matches a `Visitor` (`p`) who still has biometrics although their
/// retention window has passed. `$1` is the latest expired date.
macro_rules! expired_visitor_sql {
    () => {
        "p.person_type = 'visitor'
         AND (p.enrollment_photo_path IS NOT NULL
              OR EXISTS (SELECT 1 FROM face_embeddings fe WHERE fe.person_id = p.id))
         AND GREATEST(
                 (SELECT max(COALESCE(a.time_out, a.time_in)) FROM attendance_records a
                  WHERE a.person_id = p.id AND a.status <> 'voided'),
                 COALESCE(
                     (SELECT max(fe.created_at) FROM face_embeddings fe
                      WHERE fe.person_id = p.id),
                     (SELECT max(c.granted_at) FROM consent_records c
                      WHERE c.person_id = p.id),
                     p.created_at)
             ) <= $1"
    };
}

/// Purges every `Visitor` whose retention window has passed at `now` and
/// appends the `Audit Log` summary. On an error no row was changed, but
/// photo files may already be gone. The next run completes it.
pub async fn purge(
    pool: &PgPool,
    media_dir: &Path,
    now: DateTime<Utc>,
    trigger: RunTrigger,
) -> Result<Purged, JobError> {
    let mut tx = pool.begin().await?;
    lock_run(&mut tx, PURGE_LOCK_KEY).await?;
    let retention_days = kiosk_settings::load(&mut tx)
        .await?
        .settings
        .visitor_biometric_retention_days;
    let cutoff = now - TimeDelta::days(retention_days.into());

    let locked: Vec<Uuid> = sqlx::query_scalar(concat!(
        "SELECT p.id FROM people p WHERE ",
        expired_visitor_sql!(),
        " ORDER BY p.id FOR UPDATE OF p"
    ))
    .bind(cutoff)
    .fetch_all(&mut *tx)
    .await?;
    // A new statement sees visits and enrollments committed while the one
    // above waited for its locks.
    let expired: Vec<(Uuid, Vec<String>)> = sqlx::query_as(concat!(
        "SELECT p.id, array_remove(
                    p.enrollment_photo_path
                    || ARRAY(SELECT fe.source_photo_path FROM face_embeddings fe
                             WHERE fe.person_id = p.id),
                    NULL)
         FROM people p WHERE p.id = ANY($2) AND ",
        expired_visitor_sql!()
    ))
    .bind(cutoff)
    .bind(&locked)
    .fetch_all(&mut *tx)
    .await?;

    let mut visitors = Vec::with_capacity(expired.len());
    let mut photos = BTreeMap::new();
    for (person_id, paths) in expired {
        visitors.push(person_id);
        photos.extend(paths.into_iter().map(|path| (path, person_id)));
    }
    let media_dir = media_dir.to_owned();
    let photos = tokio::task::spawn_blocking(move || delete_photos(&media_dir, photos)).await?;

    sqlx::query(
        "UPDATE people SET enrollment_photo_path = NULL
         WHERE id = ANY($1) AND enrollment_photo_path <> ALL($2)",
    )
    .bind(&visitors)
    .bind(&photos.not_deleted)
    .execute(&mut *tx)
    .await?;
    let embeddings = sqlx::query(
        "DELETE FROM face_embeddings
         WHERE person_id = ANY($1)
           AND (source_photo_path IS NULL OR source_photo_path <> ALL($2))",
    )
    .bind(&visitors)
    .bind(&photos.not_deleted)
    .execute(&mut *tx)
    .await?
    .rows_affected();

    let purged = Purged {
        embeddings,
        photos: photos.deleted,
    };
    audit::append(
        &mut tx,
        &AuditEntry::new(
            AuditActor::System,
            AUDIT_ACTION,
            "face_embedding",
            trigger.audit_reason(),
        )
        .after(json!({
            "embeddings_deleted": purged.embeddings,
            "photos_deleted": purged.photos,
        })),
    )
    .await?;
    tx.commit().await?;

    tracing::info!(
        ?trigger,
        retention_days,
        embeddings_deleted = purged.embeddings,
        photos_deleted = purged.photos,
        photos_not_deleted = photos.not_deleted.len(),
        "Visitor biometric retention purge finished"
    );
    Ok(purged)
}

/// The result of [`delete_photos`].
#[derive(Debug, Default)]
struct PhotoDeletion {
    /// Files removed from disk.
    deleted: u64,
    /// Stored paths whose file may still exist.
    not_deleted: Vec<String>,
}

/// Why a photo was not deleted. Holds no path, so it is safe to log.
#[derive(Debug, thiserror::Error)]
enum PhotoError {
    #[error("the stored path does not name a file inside the media directory")]
    UnsafePath,
    #[error(transparent)]
    Io(#[from] io::Error),
}

/// Deletes each stored path's file under `media_dir` and logs each failure
/// with its `Person` id.
fn delete_photos(media_dir: &Path, photos: BTreeMap<String, Uuid>) -> PhotoDeletion {
    let mut result = PhotoDeletion::default();
    for (path, person_id) in photos {
        match delete_photo(media_dir, Path::new(&path)) {
            Ok(true) => result.deleted += 1,
            Ok(false) => {}
            Err(err) => {
                tracing::error!(%person_id, %err, "could not delete an expired Visitor photo");
                result.not_deleted.push(path);
            }
        }
    }
    result
}

/// Deletes one photo. Returns `false` when it is already gone.
///
/// The path must be plain names below `media_dir`, with no `..` or absolute
/// part, and its folder must not lead outside through a symbolic link. A
/// missing `media_dir` is an error, because an unmounted volume does not mean
/// the photo is gone.
fn delete_photo(media_dir: &Path, path: &Path) -> Result<bool, PhotoError> {
    let plain = path
        .components()
        .all(|part| matches!(part, Component::Normal(_)));
    let (true, Some(folder), Some(file_name)) = (plain, path.parent(), path.file_name()) else {
        return Err(PhotoError::UnsafePath);
    };
    let media_dir = media_dir.canonicalize()?;
    let folder = match media_dir.join(folder).canonicalize() {
        Ok(folder) if folder.starts_with(&media_dir) => folder,
        Ok(_) => return Err(PhotoError::UnsafePath),
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(err) => return Err(err.into()),
    };
    match std::fs::remove_file(folder.join(file_name)) {
        Ok(()) => Ok(true),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(err.into()),
    }
}
