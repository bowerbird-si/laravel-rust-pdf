# laravel-rust-pdf

Rust port of [`barryvdh/laravel-dompdf`](https://github.com/barryvdh/laravel-dompdf) that renders HTML5 and CSS documents to ISO 32000-1 PDF 1.7 in pure Rust for Laravel for Rust. Community package, not affiliated with Laravel.

| If you want to… | Read |
| --- | --- |
| Install the package and render your first PDF | [Getting started](getting-started.md) |
| Find the Rust equivalent of a PHP call | [Migrating from PHP](migrating-from-php.md) |

## Crates

- `laravel-rust-pdf` provides Laravel service provider registration, typed configuration (`PdfConfig`), view rendering, storage disk saving, and HTTP download/stream responses.
- `laravel-rust-pdf-core` provides the framework-free HTML5/CSS/SVG/image to PDF 1.7 engine (`Document`, `EngineOptions`, `ResourceResolver`).
