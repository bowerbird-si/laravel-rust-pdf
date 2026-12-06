# Laravel integration

Wire `PdfServiceProvider`, `PdfFactory`, Laravel views, RFC 8187 HTTP responses, storage disk saving, and async offloading in Laravel for Rust applications.

## Service provider and eager validation

Register `PdfServiceProvider` in your application bootstrap:

```rust
use laravel::Application;
use laravel_rust_pdf::PdfServiceProvider;

let _builder = Application::configure().with_providers(|providers| {
    providers.add(PdfServiceProvider);
});
```

During configuration discovery, `PdfServiceProvider` populates `PdfConfig` from `PDF_*` environment variables. During `boot`, it validates `PdfConfig::to_engine_options()` and aborts boot with HTTP 500 if any setting is invalid (for example an unrecognized orientation, unsupported media type, or non-positive `PDF_DPI` / `PDF_FONT_HEIGHT_RATIO`).

When constructing a `Pdf` manually from a `PdfConfig`, prefer `Pdf::try_with_config(config)` over `Pdf::with_config(config)` so invalid settings return `Err(PdfError::InvalidConfig(_))` immediately instead of deferring the error until `load_file`, `render`, or `output`.

## Document isolation with `PdfFactory`

Each rendered PDF holds mutable state (HTML source, paper overrides, base context, metadata, diagnostics, and cached bytes). Use `PdfFactory` to mint an independent `Pdf` per request while sharing one `PdfConfig`:

```rust
use laravel_rust_pdf::{Orientation, PdfConfig, PdfFactory};

let factory = PdfFactory::new(PdfConfig::default());

let mut wide = factory.make();
wide.set_paper("a4", Orientation::Landscape);

let next = factory.make();
assert_eq!(next.paper_orientation(), Orientation::Portrait);
```

Inside a booted Laravel application scope, construct a factory from the active application config with `PdfFactory::from_app()` (or mint one document directly with `Pdf::from_app()`).

Available factory constructors:

- `factory.make()` — empty `Pdf` using the factory's `PdfConfig`.
- `factory.load_html(html)` — UTF-8 HTML string.
- `factory.load_html_bytes(bytes, encoding)` — raw bytes decoded using an optional character encoding label (rejects unknown labels with `PdfError::UnsupportedEncoding`).
- `factory.load_file(path)` — local HTML file inside `chroot` (no `file://` prefix required) or permitted URL through a custom resolver.
- `factory.load_view(name, data)` — renders a registered Laravel view first.
- `factory.load_view_with_merge(name, data, merge_data)` — renders a view where keys in `data` override matching keys in `merge_data`.
- `factory.load_view_with_renderer(name, &data, &merge_data, &renderer)` — renders through a custom `ViewRenderer` without requiring a booted Laravel view registry.

## Rendering Laravel views

`load_view` and `load_view_with_merge` delegate to `laravel::view::view`, so they work with MiniJinja, `oxblade`, or any other view engine registered on your `Application`:

```rust
use laravel::view::ViewData;
use laravel_rust_pdf::PdfFactory;

let mut data = ViewData::new();
data.insert("name", "2026-0042");

let mut defaults = ViewData::new();
defaults.insert("name", "draft");
defaults.insert("suffix", "final");

let mut pdf = PdfFactory::from_app()
    .load_view_with_merge("billing::report", data, defaults)?;
let bytes = pdf.output()?;
```

View errors surface as `PdfError::View` before any PDF parsing or layout runs. Always pass trusted application template names to `load_view`; never compile user-supplied strings as view templates.

### Standalone or custom view engines

Implement `ViewRenderer` to render templates outside a booted Laravel app or bridge a custom template engine:

```rust
use laravel_rust_pdf::{PdfConfig, PdfFactory, Result, ViewRenderer};
use serde_json::{Map, Value};

struct PlainRenderer;

impl ViewRenderer for PlainRenderer {
    fn render_view(&self, name: &str, data: &Map<String, Value>) -> Result<String> {
        let heading = data.get("heading").and_then(Value::as_str).unwrap_or("Untitled");
        Ok(format!("<h1>{heading}</h1><p>Template: {name}</p>"))
    }
}
```

`load_view_with_renderer` and `replace_view_with_renderer` merge `merge_data` under `data` before calling `render_view`.

## HTTP responses: `download` and `stream`

Both response helpers render the PDF on demand and return HTTP `200 OK` with `Content-Type: application/pdf`. If you pass `None` for the filename, both use `DEFAULT_FILENAME` (`"document.pdf"`).

| Method | `Content-Disposition` | `Content-Length` | Typical use |
| --- | --- | --- | --- |
| `pdf.download(Some("invoice.pdf"))` | `attachment; ...` | Exact byte length | Prompt browser to save the PDF file. |
| `pdf.stream(Some("invoice.pdf"))` | `inline; ...` | Omitted | Display inline in the browser's PDF viewer. |

### Safe Unicode filenames (RFC 6266 and RFC 8187)

Both methods call `content_disposition` / `validate_filename`:

- Rejects empty names, `.`, `..`, `/`, `\`, and all control characters (`\r`, `\n`, `\0`, etc.) with `PdfError::InvalidFilename`.
- Transliterates Latin accents into an ASCII `filename=` fallback, strips `%`, quotes and escapes characters outside HTTP token syntax, and falls back to `"document.pdf"` if stripping collapses the fallback to empty, `.`, or `..`.
- Appends `filename*=utf-8''...` percent-encoded per RFC 8187 whenever the original name differs from the ASCII fallback (for example `"Résumé 2026.pdf"` becomes `attachment; filename="Resume 2026.pdf"; filename*=utf-8''R%C3%A9sum%C3%A9%202026.pdf`).

## Saving to local paths and Laravel storage disks

Three save helpers render on demand and return `&mut Self` for chaining:

- `pdf.save(path)` — synchronous write to a local filesystem path via `std::fs::write`.
- `pdf.save_async(path, disk).await` — writes to a Laravel storage disk or falls back to the local filesystem, following PHP's precedence:
  1. Explicit non-empty `disk` argument (for example `Some("s3")` or `Some("public")`).
  2. Configured default `PdfConfig::disk` (`PDF_DISK`).
  3. Local filesystem path when neither is set.
- `pdf.save_to_disk(&disk, path).await` — writes directly to an existing `laravel::storage::Disk` handle.

Storage or filesystem errors return `PdfError::Io`. Output destinations passed to `save*` are controlled by your application and are separate from `chroot` (which confines HTML input and asset reads).

## Offloading CPU-bound rendering in async handlers

HTML parsing, CSS layout, font parsing, and PDF stream compression are synchronous CPU-bound operations. Inside an async web handler or queue worker, render on a blocking pool thread when documents are large or request concurrency is high:

```rust
use laravel_rust_pdf::{Pdf, PdfConfig, Result};

async fn render_invoice_bytes(cfg: PdfConfig, html: String) -> Result<Vec<u8>> {
    tokio::task::spawn_blocking(move || {
        let mut pdf = Pdf::try_with_config(cfg)?;
        pdf.replace_html(html);
        pdf.output()
    })
    .await
    .map_err(|err| laravel_rust_pdf::PdfError::Render(err.to_string()))?
}
```

Render any Laravel view first (or pass already-rendered HTML into `spawn_blocking`), then build the HTTP response or call `save_to_disk` once the bytes are ready.

## Runtime option overrides (`set_option` and `set_options`)

You can mutate `EngineOptions` directly via `pdf.options_mut()`, or use PHP-compatible string-keyed setters:

- `pdf.set_option(key, value)` patches one option in place (accepting snake_case keys and documented camelCase aliases such as `"dpi"`, `"default_font"` / `"defaultFont"`, `"default_media_type"` / `"defaultMediaType"`, `"enable_remote"` / `"isRemoteEnabled"`, `"allowed_remote_hosts"` / `"allowedRemoteHosts"`, `"chroot"`, `"font_dir"`, `"enable_outline"`, `"show_warnings"`, `"compress"`).
- `pdf.set_options(overrides, true)` resets to the document's application defaults (`PdfConfig`) and applies `overrides`, discarding earlier per-document overrides.
- `pdf.set_options(overrides, false)` resets to core `EngineOptions::default()` (which uses **US Letter**, not A4) before applying `overrides`.

Unknown option keys return `PdfError::InvalidConfig`. Disabling HTML5 parsing, enabling `enable_php`, or choosing a custom `pdf_backend` other than `"native"` or `"cpdf"` returns `PdfError::Unsupported`.
