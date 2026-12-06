//! Rust port of barryvdh/laravel-dompdf: independent pure-Rust port of barryvdh/laravel-dompdf: render HTML views to PDF in Laravel for Rust. Community package, not affiliated with Laravel.
//!
//! Upstream: <https://github.com/barryvdh/laravel-dompdf>
//!
//! ```
//! assert_eq!(laravel_rust_pdf::version(), env!("CARGO_PKG_VERSION"));
//! ```
#![forbid(unsafe_code)]
#![deny(missing_docs)]

/// The version of this crate.
///
/// ```
/// assert!(!laravel_rust_pdf::version().is_empty());
/// ```
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[cfg(test)]
mod tests {
    #[test]
    fn version_is_set() {
        assert_eq!(super::version(), env!("CARGO_PKG_VERSION"));
    }
}
