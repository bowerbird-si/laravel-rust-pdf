//! Framework-free pure-Rust HTML5 and CSS to PDF 1.7 engine.
//!
//! This crate implements the core document lifecycle, HTML5 parsing, CSS 2.1 and
//! CSS Paged Media Level 3 layout, SVG 1.1 subset vector rendering, PNG/JPEG image
//! embedding, TrueType Unicode font embedding, chroot-confined resource resolution,
//! and ISO 32000-1 PDF 1.7 serialization for `laravel-rust-pdf`.
//!
//! It has no dependency on Laravel, HTTP frameworks, or external browser binaries.
//! Community package, not affiliated with Laravel.
//!
//! ```
//! use laravel_rust_pdf_core::{Document, Orientation};
//!
//! let mut doc = Document::new();
//! doc.load_html("<h1>Quarterly Report</h1><p>Summary text.</p>")
//!     .set_paper("a4", Orientation::Portrait);
//! let pdf_bytes = doc.output().expect("renders PDF");
//! assert!(pdf_bytes.starts_with(b"%PDF-1.7"));
//! ```
#![forbid(unsafe_code)]
#![deny(missing_docs)]

mod css;
mod document;
mod error;
mod filename;
mod fonts;
mod html;
mod images;
mod layout;
mod options;
mod paper;
mod pdf;
mod resource;
mod svg;

pub use document::{Document, RenderOutput};
pub use error::{Diagnostic, DiagnosticKind, PdfError, Result};
pub use filename::{DispositionKind, content_disposition, validate_filename};
pub use options::{
    BaseContext, DocumentInfo, EngineOptions, FontRegistration, HttpContext, MediaType, OptionValue,
    OutputOptions, ResourceLimits,
};
pub use paper::{Orientation, PaperRect, PaperSize, named_paper_rect};
pub use resource::{
    LocalResourceResolver, MemoryResourceResolver, ResolvedResource, ResourceResolver, decode_data_uri,
    is_public_ip, read_confined_file, validate_remote_url, validate_remote_url_with_addresses,
    verify_confined_path,
};
