# ADR 0001: Independent pure-Rust HTML5/CSS to PDF 1.7 engine

## Status

Accepted (2026-12-06)

## Context

`barryvdh/laravel-dompdf` (MIT) wraps `dompdf/dompdf` (LGPL-2.1+), `dompdf/php-font-lib`
(LGPL-2.1+), and `dompdf/php-svg-lib` (LGPL-3.0+). Shipping a plain MIT Rust port requires
an independent implementation written solely from `design/SPEC.md`, public standards, and
observed conformance fixtures, with zero Chromium/WeasyPrint/wkhtmltopdf subprocesses and
zero C font or HTML libraries.

## Decision

1. Split the workspace into two MIT crates with `#![forbid(unsafe_code)]`:
   - `laravel-rust-pdf-core`: framework-free HTML5 parser (`html5ever` with a custom safe
     arena `TreeSink`), CSS 2.1 + CSS Paged Media Level 3 cascade, SVG 1.1 subset vector
     renderer (`roxmltree`), PNG/JPEG decoder (`image` with only `png` and `jpeg` features),
     TrueType font parser (`read-fonts`), pure-Rust Flate compression (`flate2` with
     `rust_backend`), and ISO 32000-1 PDF 1.7 writer (`pdf-writer`).
   - `laravel-rust-pdf`: Laravel for Rust `0.2` adapter providing `PdfConfig`,
     `PdfServiceProvider`, `Pdf`, `PdfFactory`, `ViewRenderer`, storage disk saving, and
     RFC 6266 / RFC 8187 HTTP responses.
2. Keep `setEncryption` explicitly returning `PdfError::Unsupported` in v0.1 rather than
   emitting unencrypted PDFs silently.
3. Enforce strict security boundaries by default: empty `chroot` denies local reads,
   `enable_remote` defaults to `false` and requires a non-empty host allowlist plus
   public IP validation, and `ResourceLimits` caps HTML size, nesting depth, page count,
   compressed asset size, aggregate decoded image memory, and asset request count.

## Consequences

- Every crate in the workspace remains plain MIT and passes `cargo deny check`.
- Zero external runtime binaries are required at deploy or test time.
- Browser-only layout features (JavaScript, forms, CSS flexbox/grid) and PDF/A or PDF
  encryption remain explicitly out of scope for v0.1 and are recorded in `parity.toml`.
