// SPDX-License-Identifier: GPL-2.0-or-later
use thiserror::Error;

/// Every fallible operation in `barq-core` returns this.
///
/// Variants map onto stable HTTP status codes in `barq-api`, so the split is by
/// *who is at fault* (caller vs. us) rather than by which module raised it.
#[derive(Debug, Error)]
pub enum BarqError {
    /// The caller asked for something impossible or malformed.
    #[error("invalid input: {0}")]
    InvalidInput(String),

    /// The data does not satisfy the chosen symbology's content rules.
    #[error("{symbology} cannot encode this data: {reason}")]
    Unencodable {
        symbology: &'static str,
        reason: String,
    },

    /// The requested combination of options is contradictory.
    #[error("unsupported option: {0}")]
    Unsupported(String),

    /// No barcode was found in the supplied image.
    #[error("no barcode found")]
    NotFound,

    /// An image could not be decoded from the supplied bytes.
    #[error("could not read image: {0}")]
    Image(#[from] image::ImageError),

    /// Rendering failed (SVG parse, rasteriser, PDF writer, ...).
    #[error("render failed: {0}")]
    Render(String),

    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, BarqError>;

impl BarqError {
    pub fn invalid(msg: impl Into<String>) -> Self {
        Self::InvalidInput(msg.into())
    }

    pub fn unsupported(msg: impl Into<String>) -> Self {
        Self::Unsupported(msg.into())
    }

    pub fn render(msg: impl Into<String>) -> Self {
        Self::Render(msg.into())
    }

    /// Stable machine-readable code, surfaced in JSON error bodies.
    pub fn code(&self) -> &'static str {
        match self {
            Self::InvalidInput(_) => "invalid_input",
            Self::Unencodable { .. } => "unencodable",
            Self::Unsupported(_) => "unsupported",
            Self::NotFound => "not_found",
            Self::Image(_) => "bad_image",
            Self::Render(_) => "render_failed",
            Self::Io(_) => "io_error",
        }
    }
}
