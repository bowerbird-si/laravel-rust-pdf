# laravel-rust-pdf

Render HTML5, CSS Paged Media, and SVG into PDF 1.7 in Laravel for Rust, matching `barryvdh/laravel-dompdf` v3.1.2 across 119 PHP fixtures.

`laravel-rust-pdf-core` is an independent pure-Rust MIT renderer with no Laravel or browser dependency. `laravel-rust-pdf` wraps it with service provider registration, typed configuration, view rendering, storage disk saving, and HTTP download and stream responses.

Community package, not affiliated with Laravel.

## Start here

| If you want to… | Read |
| --- | --- |
| Install the crate, register `PdfServiceProvider`, and render your first PDF | [Getting started](getting-started.md) |

## Guides

| If you want to… | Read |
| --- | --- |
| Configure paper sizes, `@page` margins, fonts, CSS background images, SVG, metadata, and bookmarks | [Layout and styling](layout-and-styling.md) |
| Render Laravel views, return HTTP responses, and save to storage disks | [Laravel integration](laravel.md) |
| Configure `chroot`, SSRF-safe resolvers, `ResourceLimits`, and background tile caps | [Security and resource limits](security.md) |

## Recipes and troubleshooting

| If you want to… | Read |
| --- | --- |
| Follow complete, tested patterns for invoices, background banners, reports, and custom resolvers | [Cookbook](cookbook.md) |
| Diagnose `PdfError` variants, missing assets, skipped backgrounds, font fallbacks, and paper defaults | [Troubleshooting](troubleshooting.md) |

## Migration

| If you want to… | Read |
| --- | --- |
| Map `barryvdh/laravel-dompdf` to Rust, review PHP differences, or upgrade an earlier release | [Migrating from PHP](migrating-from-php.md) |

## Crates and design documents

- `laravel-rust-pdf` provides `PdfServiceProvider`, `PdfConfig`, `PdfFactory`, `Pdf`, `ViewRenderer`, storage disk saving, and HTTP responses, and re-exports the core types (with lower-level helpers under `laravel_rust_pdf::core`).
- `laravel-rust-pdf-core` provides the framework-free HTML5/CSS/SVG/image to PDF 1.7 engine (`Document`, `EngineOptions`, `ResourceLimits`, `ResourceResolver`).
- Detailed specification, threat analysis, and parity tracking live in [design/SPEC.md](../design/SPEC.md), [design/threat-model.md](../design/threat-model.md), [parity.toml](../parity.toml), and [SECURITY.md](../SECURITY.md).
