# Getting started

Install `laravel-rust-pdf`, register `PdfServiceProvider`, configure `PDF_*` settings, and render HTML or Laravel views into PDF 1.7 bytes and responses.

## Choose a crate

| Crate | Framework dependency | Default paper | Use when |
| --- | --- | --- | --- |
| `laravel-rust-pdf` | `laravel-rust` 0.2 | A4 portrait | Rendering views, saving to Laravel storage disks, or returning HTTP responses. |
| `laravel-rust-pdf-core` | none | Letter portrait | Generating PDFs from HTML in a CLI, worker, or non-Laravel service. |

Both crates enforce `#![forbid(unsafe_code)]`, produce standard ISO 32000-1 PDF 1.7 bytes in memory, and require no PHP runtime, headless browser, or native rendering library.

## Install

Add the Laravel adapter from crates.io:

```sh
cargo add laravel-rust-pdf
```

Or add it to `Cargo.toml`:

```toml
[dependencies]
laravel-rust-pdf = "0.2"
```

To use the framework-free engine alone:

```sh
cargo add laravel-rust-pdf-core
```

## Render your first PDF

The quickstart example below is compiled and run in CI as [`crates/laravel-rust-pdf/examples/quickstart.rs`](../crates/laravel-rust-pdf/examples/quickstart.rs):

```rust
use laravel_rust_pdf::{Orientation, Pdf};

fn main() -> Result<(), laravel_rust_pdf::PdfError> {
    let mut pdf = Pdf::load_html("<h1>Quarterly Report</h1><p>Summary paragraph.</p>");
    pdf.set_paper("a4", Orientation::Portrait)
        .add_info("Title", "Quarterly Report")?;

    let bytes = pdf.output()?;
    println!("rendered {} bytes of PDF 1.7", bytes.len());
    Ok(())
}
```

From the same `Pdf` instance, you can also return an attachment download or inline browser response:

```rust
use laravel_rust_pdf::{Orientation, Pdf};

let mut pdf = Pdf::load_html("<h1>Invoice</h1><p>Total: €42.00</p>");
pdf.set_paper("a4", Orientation::Portrait)
    .add_info("Title", "Invoice")?;

let download = pdf.download(Some("invoice.pdf"))?;
let inline = pdf.stream(Some("invoice.pdf"))?;
```

`download` sets `Content-Disposition: attachment; ...` and an exact `Content-Length` header. `stream` sets `Content-Disposition: inline; ...` without setting `Content-Length`. Both validate the filename and reject path separators and control characters.

## Register the service provider

In a Laravel for Rust application, register `PdfServiceProvider` during application configuration:

```rust
use laravel::Application;
use laravel_rust_pdf::PdfServiceProvider;

let _builder = Application::configure().with_providers(|providers| {
    providers.add(PdfServiceProvider);
});
```

`PdfServiceProvider` discovers `PdfConfig` from `PDF_*` environment variables and validates `PdfConfig::to_engine_options()` during `boot`. Invalid values (such as a non-positive `PDF_DPI` or an unknown orientation) fail application boot immediately rather than failing at request time.

Once booted, mint an independent document per request using `PdfFactory::from_app()` or `Pdf::from_app()`.

## Environment configuration

`PdfConfig` mirrors the published defaults of `barryvdh/laravel-dompdf` while keeping local filesystem access and remote fetching closed by default:

| Variable | Default | Effect |
| --- | --- | --- |
| `PDF_PAPER_SIZE` | `a4` | Default paper size when not set by `set_paper` or CSS `@page size`. |
| `PDF_PAPER_ORIENTATION` | `portrait` | Default orientation (`portrait` or `landscape`). |
| `PDF_DEFAULT_FONT` | `serif` | Default CSS font family. |
| `PDF_MEDIA_TYPE` | `screen` | CSS media type evaluated for `@media` rules (`screen` or `print`). |
| `PDF_DPI` | `96` | CSS pixel-to-point ratio (`72 / dpi`). Must be positive and finite. |
| `PDF_FONT_HEIGHT_RATIO` | `1.1` | Normal line-height multiplier. Must be positive and finite. |
| `PDF_SHOW_WARNINGS` | `false` | Escalate recoverable render diagnostics into `PdfError::Warnings`. |
| `PDF_CONVERT_ENTITIES` | `true` | Compatibility handling for named euro and pound entities in raw HTML and views. |
| `PDF_PUBLIC_PATH` | unset | Default base path for relative asset references when configured. |
| `PDF_DISK` | unset | Default Laravel storage disk name for `save_async(path, None)`. |
| `PDF_CHROOT` | empty | Path-list (`:` on Unix, `;` on Windows) of directory roots permitted for local file reads. Empty denies all local reads. |
| `PDF_FONT_DIRS` | empty | Path-list of directories scanned for `.ttf` / `.otf` fonts. |
| `PDF_FONT_SUBSETTING` | `false` | Accepted for config parity; permitted TrueType fonts are currently embedded in full. |
| `PDF_ENABLE_REMOTE` | `false` | Opt in to remote HTTP(S) URL validation. Requires `PDF_ALLOWED_REMOTE_HOSTS`. |
| `PDF_ALLOWED_REMOTE_HOSTS` | empty | Comma-separated exact hostnames permitted for remote URLs. |
| `PDF_ENABLE_OUTLINE` | `false` | Emit a heading-based PDF bookmark tree from `h1`–`h6`. |

## Security defaults at a glance

- **Local files:** Empty `chroot` denies every local read (`load_file`, `<link rel="stylesheet">`, `@import`, `<img src>`, CSS background URLs, and `@font-face`). Configure `PDF_CHROOT` or `PdfConfig::chroot` explicitly.
- **Remote HTTP(S):** The built-in `LocalResourceResolver` never opens network sockets. To fetch remote assets, implement `ResourceResolver` and validate every URL with `laravel_rust_pdf::core::validate_remote_url_with_addresses`.
- **Quotas:** `ResourceLimits` caps source HTML (16 MiB), DOM nesting depth (128), pages (10,000), single assets (8 MiB), aggregate decoded image memory (64 MiB), asset requests (128), and PDF output (64 MiB), returning `PdfError::LimitExceeded` before runaway allocation.

## Next steps

- Learn how paper sizes, `@page` margin boxes, fonts, CSS background images, inline SVG, and metadata work in [Layout and styling](layout-and-styling.md).
- Wire views, HTTP responses, storage disks, and async handlers in [Laravel integration](laravel.md).
- Review confinement, SSRF validation, and every quota field in [Security and resource limits](security.md).
- Copy complete, tested recipes from the [Cookbook](cookbook.md).
- Port an existing PHP integration with [Migrating from PHP](migrating-from-php.md).
