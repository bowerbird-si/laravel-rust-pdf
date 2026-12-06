//! Rust port of [`barryvdh/laravel-dompdf`](https://github.com/barryvdh/laravel-dompdf):
//! render HTML views and documents to PDF 1.7 in Laravel for Rust. Community package,
//! not affiliated with Laravel.
//!
//! This crate wraps the framework-free [`core`] (`laravel-rust-pdf-core`) engine with
//! Laravel for Rust service provider registration, typed configuration ([`PdfConfig`]),
//! view rendering ([`Pdf::load_view`]), storage disk saving ([`Pdf::save_async`]), and
//! safe HTTP download and inline stream responses ([`Pdf::download`], [`Pdf::stream`]).
//!
//! # Quick start
//!
//! ```
//! use laravel_rust_pdf::{Orientation, Pdf};
//!
//! let mut pdf = Pdf::load_html("<h1>Quarterly Report</h1><p>Summary paragraph.</p>");
//! pdf.set_paper("a4", Orientation::Portrait);
//! let bytes = pdf.output().expect("renders PDF");
//! assert!(bytes.starts_with(b"%PDF-1.7"));
//! ```
#![forbid(unsafe_code)]
#![deny(missing_docs)]

mod config;
mod pdf;

pub use config::{PdfConfig, PdfServiceProvider};
pub use laravel_rust_pdf_core as core;
pub use laravel_rust_pdf_core::{
    BaseContext, Diagnostic, DiagnosticKind, DispositionKind, Document, DocumentInfo, EngineOptions,
    FontRegistration, HttpContext, LocalResourceResolver, MediaType, MemoryResourceResolver, OptionValue,
    Orientation, OutputOptions, PaperRect, PaperSize, PdfError, RenderOutput, ResolvedResource,
    ResourceLimits, ResourceResolver, Result, content_disposition, named_paper_rect, validate_filename,
};
pub use pdf::{DEFAULT_FILENAME, Pdf, PdfFactory, ViewRenderer};

/// Returns the crate version string.
///
/// ```
/// assert!(!laravel_rust_pdf::version().is_empty());
/// ```
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}
