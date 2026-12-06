//! Typed errors and render diagnostics for the HTML-to-PDF engine.

use std::fmt;

/// Convenience result alias returning [`PdfError`].
pub type Result<T> = std::result::Result<T, PdfError>;

/// Category of a recoverable warning recorded during rendering.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum DiagnosticKind {
    /// An optional external or local resource (image, stylesheet, font) could not be loaded or was denied.
    Resource,
    /// A character had no glyph in the resolved font or fallback font.
    MissingGlyph,
    /// A CSS rule, SVG construct, or layout hint could not be applied as written.
    Layout,
    /// A font could not be embedded due to format or permission restrictions.
    Font,
}

/// A recoverable diagnostic produced while laying out or rendering a document.
///
/// When `show_warnings` (`setWarnings(true)` in PHP) is enabled, any recorded
/// diagnostics escalate to [`PdfError::Warnings`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Diagnostic {
    /// Category of the diagnostic.
    pub kind: DiagnosticKind,
    /// Human-readable description of the issue.
    pub message: String,
}

impl Diagnostic {
    /// Creates a new diagnostic entry.
    ///
    /// ```
    /// use laravel_rust_pdf_core::{Diagnostic, DiagnosticKind};
    ///
    /// let diag = Diagnostic::new(DiagnosticKind::Resource, "missing.png not found");
    /// assert_eq!(diag.kind, DiagnosticKind::Resource);
    /// ```
    pub fn new(kind: DiagnosticKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}: {}", self.kind, self.message)
    }
}

/// Errors returned by the HTML-to-PDF engine.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum PdfError {
    /// Rendering was requested before any HTML, file, or view was loaded.
    #[error("no HTML source has been loaded")]
    NoSourceLoaded,

    /// An invalid configuration, option name, option value, paper rectangle, or orientation was supplied.
    #[error("invalid configuration: {0}")]
    InvalidConfig(String),

    /// An invalid or unsafe filename was passed to `download` or `stream`.
    #[error("invalid filename: {0}")]
    InvalidFilename(String),

    /// The caller supplied an unsupported input character encoding.
    #[error("unsupported input encoding: {0}")]
    UnsupportedEncoding(String),

    /// A requested feature is intentionally unsupported in this release (for example `setEncryption`).
    #[error("unsupported feature: {0}")]
    Unsupported(String),

    /// Access to a local file or remote resource was blocked by chroot, scheme, or remote policy.
    #[error("resource access denied: {0}")]
    ResourceDenied(String),

    /// A configured resource quota (HTML size, nesting depth, pages, image bytes, or requests) was exceeded.
    #[error("resource limit exceeded: {0}")]
    LimitExceeded(String),

    /// A local file or storage I/O operation failed.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    /// Rendering succeeded with one or more warnings while `show_warnings` was enabled.
    #[error("rendering failed with {} warning(s)", .0.len())]
    Warnings(Vec<Diagnostic>),

    /// A view template failed to render.
    #[error("view rendering error: {0}")]
    View(String),

    /// An internal layout or PDF serialization error occurred.
    #[error("render error: {0}")]
    Render(String),
}
