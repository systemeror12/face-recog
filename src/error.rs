//! Application error type mapped to JSON HTTP responses.
//!
//! Internal details are logged server-side and never sent to the client.

use axum::Json;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Serialize;

use crate::kiosks::takeover::{self, TakeoverRequired};
use crate::settings::compliance::{self, ComplianceGateBlocked};

/// Errors returned by HTTP handlers.
#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error("resource not found")]
    NotFound,
    #[error("authentication required")]
    Unauthorized,
    #[error("invalid credentials")]
    InvalidCredentials,
    /// Password or PIN re-authentication failed. Distinct from
    /// [`AppError::Unauthorized`], so clients keep the current session.
    #[error("re-authentication failed")]
    ReauthFailed,
    #[error("forbidden")]
    Forbidden,
    #[error("operator locked out for {retry_after_secs}s")]
    LockedOut { retry_after_secs: u64 },
    #[error("validation failed: {0}")]
    Validation(&'static str),
    /// The enforced DepEd DO 003 Compliance Gate blocked `Kiosk` activation.
    /// The body lists the incomplete items and links to the checklist.
    #[error(transparent)]
    ComplianceGate(#[from] ComplianceGateBlocked),
    /// The named `Kiosk` already has a live session and the activation did
    /// not confirm a takeover. The body names who holds it until when.
    #[error(transparent)]
    KioskTakeoverRequired(#[from] TakeoverRequired),
    /// The request conflicts with current state. The message is safe to show.
    #[error("conflict: {0}")]
    Conflict(&'static str),
    #[error("service unavailable")]
    Unavailable,
    #[error("database error: {0}")]
    Database(#[from] sqlx::Error),
    #[error("internal error: {0}")]
    Internal(#[from] anyhow::Error),
}

/// JSON error body: a stable machine-readable code plus a short message.
#[derive(Debug, Serialize)]
pub struct ErrorBody {
    pub error: &'static str,
    pub message: &'static str,
}

impl AppError {
    /// HTTP status for this error.
    pub fn status(&self) -> StatusCode {
        match self {
            Self::NotFound => StatusCode::NOT_FOUND,
            Self::Unauthorized | Self::InvalidCredentials | Self::ReauthFailed => {
                StatusCode::UNAUTHORIZED
            }
            Self::Forbidden => StatusCode::FORBIDDEN,
            Self::LockedOut { .. } => StatusCode::TOO_MANY_REQUESTS,
            Self::Validation(_) => StatusCode::UNPROCESSABLE_ENTITY,
            Self::ComplianceGate(_) | Self::KioskTakeoverRequired(_) | Self::Conflict(_) => {
                StatusCode::CONFLICT
            }
            Self::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
            Self::Database(_) | Self::Internal(_) => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }

    fn body(&self) -> ErrorBody {
        match self {
            Self::NotFound => ErrorBody {
                error: "not_found",
                message: "Resource not found.",
            },
            Self::Unauthorized => ErrorBody {
                error: "unauthorized",
                message: "Sign in to continue.",
            },
            Self::InvalidCredentials => ErrorBody {
                error: "invalid_credentials",
                message: "Invalid username or password.",
            },
            Self::ReauthFailed => ErrorBody {
                error: "reauth_failed",
                message: "Incorrect password or PIN.",
            },
            Self::Forbidden => ErrorBody {
                error: "forbidden",
                message: "You do not have permission to do that.",
            },
            Self::LockedOut { .. } => ErrorBody {
                error: "locked_out",
                message: "Too many failed sign-ins. Try again later.",
            },
            Self::Validation(message) => ErrorBody {
                error: "validation",
                message,
            },
            Self::ComplianceGate(_) => ErrorBody {
                error: compliance::GATE_BLOCKED_ERROR,
                message: compliance::GATE_BLOCKED_MESSAGE,
            },
            Self::KioskTakeoverRequired(_) => ErrorBody {
                error: takeover::TAKEOVER_REQUIRED_ERROR,
                message: takeover::TAKEOVER_REQUIRED_MESSAGE,
            },
            Self::Conflict(message) => ErrorBody {
                error: "conflict",
                message,
            },
            Self::Unavailable => ErrorBody {
                error: "unavailable",
                message: "Service temporarily unavailable.",
            },
            Self::Database(_) | Self::Internal(_) => ErrorBody {
                error: "internal",
                message: "Internal server error.",
            },
        }
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let status = self.status();
        if status.is_server_error() {
            tracing::error!(error = %self, "request failed");
        }
        let mut response = match &self {
            Self::ComplianceGate(blocked) => {
                (status, Json(blocked.response_body())).into_response()
            }
            Self::KioskTakeoverRequired(required) => {
                (status, Json(required.response_body())).into_response()
            }
            _ => (status, Json(self.body())).into_response(),
        };
        if let Self::LockedOut { retry_after_secs } = self {
            response
                .headers_mut()
                .insert(header::RETRY_AFTER, HeaderValue::from(retry_after_secs));
        }
        response
    }
}

/// Result alias for handlers.
pub type AppResult<T> = Result<T, AppError>;
