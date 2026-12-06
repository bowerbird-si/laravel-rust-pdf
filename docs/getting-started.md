# Getting started

This guide shows how to install `laravel-rust-pdf`, register `PdfServiceProvider`, configure security limits, and render HTML or Laravel views into PDF responses.

## Install

Add the crate to your `Cargo.toml`:

```toml
[dependencies]
laravel-rust-pdf = { git = "https://github.com/bowerbird-si/laravel-rust-pdf" }
```

If you want only the framework-free engine without Laravel, depend on `laravel-rust-pdf-core` instead.

## Register the service provider

Register `PdfServiceProvider` when configuring your Laravel for Rust application:

```rust
use laravel::Application;
use laravel_rust_pdf::PdfServiceProvider;

let _builder = Application::configure().with_providers(|providers| {
    providers.add(PdfServiceProvider);
});
```

## Render HTML to bytes or HTTP responses

```rust
use laravel_rust_pdf::{Orientation, Pdf};

let mut pdf = Pdf::load_html("<h1>Invoice</h1><p>Total: €42.00</p>");
pdf.set_paper("a4", Orientation::Portrait)
    .add_info("Title", "Invoice")?;

let bytes = pdf.output()?;
let download = pdf.download(Some("invoice.pdf"))?;
let inline = pdf.stream(Some("invoice.pdf"))?;
```

## Configuration

`PdfConfig` reads settings from environment variables with safe defaults matching `barryvdh/laravel-dompdf`:

| Variable | Default | Effect |
| --- | --- | --- |
| `PDF_PAPER_SIZE` | `a4` | Default paper size when not set by `set_paper` or `@page size`. |
| `PDF_PAPER_ORIENTATION` | `portrait` | Default orientation (`portrait` or `landscape`). |
| `PDF_DEFAULT_FONT` | `serif` | Default font family. |
| `PDF_MEDIA_TYPE` | `screen` | CSS media type (`screen` or `print`). |
| `PDF_DPI` | `96` | CSS pixel-to-point conversion (`72 / dpi`). |
| `PDF_FONT_HEIGHT_RATIO` | `1.1` | Normal line-height multiplier. |
| `PDF_SHOW_WARNINGS` | `false` | Escalate renderer diagnostics into an error. |
| `PDF_CONVERT_ENTITIES` | `true` | Compatibility handling for euro and pound entities. |
| `PDF_DISK` | unset | Default Laravel storage disk name for `save_async`. |
| `PDF_CHROOT` | empty | Colon-separated (Unix) directory roots for local file reads. Empty denies all local reads. |
| `PDF_FONT_DIRS` | empty | Directories scanned for TrueType (`.ttf`) fonts. |
| `PDF_ENABLE_REMOTE` | `false` | Opt in to remote HTTP(S) validation. Requires `PDF_ALLOWED_REMOTE_HOSTS`. |
| `PDF_ALLOWED_REMOTE_HOSTS` | empty | Comma-separated hostnames permitted for remote asset URLs. |
| `PDF_ENABLE_OUTLINE` | `false` | Emit heading-based PDF bookmarks from `h1`–`h6`. |

## Security defaults

Local file reads are denied until you configure `chroot` roots. Remote fetching is disabled by default and requires both `enable_remote = true` and a non-empty `allowed_remote_hosts` list, while blocking private, loopback, and link-local addresses. `ResourceLimits` bounds HTML size (16 MiB), DOM depth (128), page count (10,000), single asset size (8 MiB), decoded image memory (64 MiB), and asset requests (128).
