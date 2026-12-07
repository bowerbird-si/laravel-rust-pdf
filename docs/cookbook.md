# Cookbook

Complete, tested recipes for invoices, bookmarked reports, CSS background banners, confined assets, SSRF-safe resolvers, views, and core usage.

Recipes 1–7 are compiled and asserted in [`cookbook.rs`](../crates/laravel-rust-pdf/tests/cookbook.rs); Recipe 8 mirrors the CSS background tests in [`background_images.rs`](../crates/laravel-rust-pdf/tests/background_images.rs) and [`security_and_extensions.rs`](../crates/laravel-rust-pdf/tests/security_and_extensions.rs).

## 1. Multi-page invoice with `@page` page numbers and metadata

**Goal:** Render an A4 invoice with running top-right headers, `Page X of Y` footer counters, a repeating table header, and a post-render PDF `Title` override.

**Setup:** Requires `laravel-rust-pdf = "0.2"`.

```rust
use laravel_rust_pdf::{Orientation, OutputOptions, Pdf, Result};

fn render_invoice() -> Result<Vec<u8>> {
    let html = r#"
        <!doctype html>
        <html>
          <head>
            <title>Invoice 2026-0042</title>
            <meta name="author" content="Billing Service">
            <style>
              @page {
                size: A4 portrait;
                margin: 56pt 42pt 56pt 42pt;
                @top-right {
                  content: "Invoice 2026-0042";
                  font-size: 9pt;
                  color: #555555;
                }
                @bottom-center {
                  content: "Page " counter(page) " of " counter(pages);
                  font-size: 9pt;
                  color: #555555;
                }
              }
              body { font-family: sans-serif; font-size: 10pt; }
              table { width: 100%; border-collapse: collapse; }
              th, td { border: 1pt solid #cccccc; padding: 6pt; text-align: left; }
              .page-break { page-break-before: always; }
            </style>
          </head>
          <body>
            <h1>Invoice 2026-0042</h1>
            <p>Total due: &euro;1,250.00</p>
            <table>
              <thead>
                <tr><th>Item</th><th>Qty</th><th>Amount</th></tr>
              </thead>
              <tbody>
                <tr><td>Hosting cluster</td><td>1</td><td>&euro;800.00</td></tr>
                <tr><td>Backup storage</td><td>3</td><td>&euro;450.00</td></tr>
              </tbody>
            </table>
            <div class="page-break">
              <h2>Payment Terms</h2>
              <p>Net 30 days from invoice date.</p>
            </div>
          </body>
        </html>
    "#;

    let mut pdf = Pdf::load_html(html);
    pdf.set_paper("a4", Orientation::Portrait)
        .add_info("Creator", "Billing Worker")?;

    let rendered = pdf.render_output(OutputOptions::default())?;
    assert_eq!(rendered.page_count, 2);
    assert!(rendered.diagnostics.is_empty());

    // Override HTML <title> after render without re-running layout.
    pdf.add_info("Title", "Invoice 2026-0042 (Final)")?;
    pdf.output()
}
```

**How it works and pitfalls:**
- `@bottom-center` and `@top-right` sit inside the `56 pt` top and bottom `@page` margins; give top/bottom margins enough space so margin text does not collide with body content.
- HTML `<title>` and `<meta>` tags override `add_info` calls made *before* `render()`. Call `add_info` *after* `render()` or `render_output()` when you want Rust code to override HTML metadata without triggering a second layout pass.

## 2. Report with heading bookmarks, inline SVG, and custom landscape paper

**Goal:** Build a compact landscape report with nested PDF viewer bookmarks from `<h1>` / `<h2>` headings and an inline `<svg>` bar chart.

**Setup:** Requires `laravel-rust-pdf = "0.2"`.

```rust
use laravel_rust_pdf::{Orientation, OutputOptions, Pdf, Result};

fn render_ops_report() -> Result<Vec<u8>> {
    let html = r##"
        <h1>Operations Overview</h1>
        <p>Quarterly uptime and throughput summary.</p>
        <svg width="160" height="40" viewBox="0 0 160 40">
          <rect x="0" y="0" width="160" height="40" fill="#eef6ff"/>
          <rect x="8" y="10" width="120" height="20" fill="#2563eb"/>
        </svg>
        <h2>Service Latency</h2>
        <p>Median response time stayed under 18 ms.</p>
        <h1 style="page-break-before: always">Appendix</h1>
        <p>Measurement methodology.</p>
    "##;

    let mut pdf = Pdf::load_html(html);
    pdf.set_paper_rect([0.0, 0.0, 420.0, 595.0], Orientation::Landscape)?
        .set_outline(true);

    let rendered = pdf.render_output(OutputOptions::default())?;
    assert_eq!(rendered.page_count, 2);
    assert_eq!(rendered.media_boxes[0].as_array(), [0.0, 0.0, 595.0, 420.0]);
    Ok(rendered.bytes)
}
```

**How it works and pitfalls:**
- `set_outline(true)` nests `<h2>` under the nearest preceding `<h1>` and records the exact rendered page and coordinates for each heading. Outlines are opt-in (`false` by default).
- `set_paper_rect` validates that coordinates are finite and strictly increasing (`x2 > x1`, `y2 > y1`), returning `PdfError::InvalidConfig` otherwise.

## 3. Confined local stylesheets, embedded fonts, in-memory assets, and strict warnings

**Goal:** Load an HTML file and its relative CSS inside an explicit `chroot`, register a TrueType font for Unicode glyphs (`ČŁ€`), bundle in-memory stylesheets via `MemoryResourceResolver`, and escalate missing assets to errors.

**Setup:** Requires `laravel-rust-pdf = "0.2"` and a valid TrueType font byte slice (`font_bytes: Vec<u8>`) whose OS/2 `fsType` permits embedding.

```rust
use std::path::Path;
use std::sync::Arc;
use laravel_rust_pdf::{
    DiagnosticKind, FontRegistration, MemoryResourceResolver, Pdf, PdfConfig, PdfError,
    PdfFactory, Result,
};

fn render_with_assets(assets_dir: &Path, font_bytes: Vec<u8>) -> Result<Vec<u8>> {
    // 1. Confined local file + relative stylesheet + embedded Unicode font.
    let mut cfg = PdfConfig::default();
    cfg.chroot = vec![assets_dir.to_path_buf()];

    let factory = PdfFactory::new(cfg);
    let html_path = assets_dir.join("report.html");
    let mut pdf = factory.load_file(html_path.to_str().expect("utf8 path"))?;
    pdf.register_font(FontRegistration::new("BrandSans", font_bytes));
    let bytes = pdf.output()?;
    assert!(pdf.diagnostics().is_empty());

    // 2. Optional asset diagnostics vs strict mode.
    let mut strict = Pdf::load_html("<p>Doc</p><img src='missing.png' alt='Logo'>");
    let _soft = strict.output()?;
    assert!(strict.diagnostics().iter().any(|d| d.kind == DiagnosticKind::Resource));

    strict.set_warnings(true);
    assert!(matches!(strict.output(), Err(PdfError::Warnings(_))));

    // 3. In-memory assets without touching disk.
    let mut mem = MemoryResourceResolver::new();
    mem.insert("theme.css", b"p { color: #0b5394; }".to_vec());
    let mut embedded = Pdf::load_html("<link rel='stylesheet' href='theme.css'><p>In memory</p>");
    embedded.set_resolver(Arc::new(mem));
    let _in_memory_pdf = embedded.output()?;

    Ok(bytes)
}
```

**How it works and pitfalls:**
- Without `cfg.chroot`, `load_file` and `<link rel="stylesheet">` both fail with `PdfError::ResourceDenied`.
- `load_file` automatically uses the loaded file's parent directory as the base path for relative references unless an explicit `set_base_path` or `PDF_PUBLIC_PATH` is set.
- `FontRegistration::new` embeds the font as PDF Type0 / CIDFontType2 with `/ToUnicode` so non-WinAnsi characters stay selectable and extractable.

## 4. SSRF-safe custom `ResourceResolver` and `ResourceLimits` budgets

**Goal:** Gate remote HTTP(S) references through `validate_remote_url_with_addresses` so private, loopback, and unlisted hosts are rejected, and enforce explicit page budgets with `ResourceLimits`.

**Setup:** Requires `laravel-rust-pdf = "0.2"`.

```rust
use std::sync::Arc;
use laravel_rust_pdf::core::validate_remote_url_with_addresses;
use laravel_rust_pdf::{
    BaseContext, EngineOptions, HttpContext, Pdf, PdfConfig, PdfError, ResolvedResource,
    ResourceResolver, Result,
};

struct PolicyCheckedResolver;

impl ResourceResolver for PolicyCheckedResolver {
    fn resolve(
        &self,
        reference: &str,
        base: &BaseContext,
        options: &EngineOptions,
    ) -> Result<ResolvedResource> {
        let (_url, _addrs) = validate_remote_url_with_addresses(reference, options)?;

        // In production: connect directly to one of `_addrs` while preserving `_url`'s host
        // for HTTP Host and TLS SNI, apply `base.http_context.timeout_secs`, enforce
        // `base.http_context.max_redirects` (revalidating each hop), and cap response bytes
        // at `options.limits.max_asset_bytes`.
        let _timeout = base.http_context.timeout_secs.unwrap_or(5);
        Err(PdfError::ResourceDenied(
            "replace with pinned HTTP client fetch".to_owned(),
        ))
    }
}

fn check_policy_and_limits() -> Result<()> {
    let mut cfg = PdfConfig::default();
    cfg.enable_remote = true;
    cfg.allowed_remote_hosts = vec!["127.0.0.1".to_owned(), "assets.example.invalid".to_owned()];

    let mut pdf = Pdf::try_with_config(cfg)?;
    pdf.set_http_context(HttpContext::with_timeout_secs(3))
        .set_resolver(Arc::new(PolicyCheckedResolver))
        .set_warnings(true)
        .replace_html("<img src='http://127.0.0.1/internal.png'>");

    // Loopback is blocked even if mistakenly added to allowed_remote_hosts.
    assert!(matches!(pdf.output(), Err(PdfError::Warnings(_))));

    let mut bounded = Pdf::load_html(
        "<p>Page 1</p><p style='page-break-before:always'>Page 2</p><p style='page-break-before:always'>Page 3</p>",
    );
    bounded.options_mut().limits.max_pages = 2;
    assert!(matches!(bounded.output(), Err(PdfError::LimitExceeded(_))));
    Ok(())
}
```

**How it works and pitfalls:**
- `validate_remote_url_with_addresses` checks `enable_remote`, the host allowlist, ports `80`/`443`, absence of URL credentials, DNS resolution, and `is_public_ip` in one fail-closed call.
- Image fetch failures inside `<img>` are recoverable optional asset errors (creating a `DiagnosticKind::Resource`), so enable `set_warnings(true)` if you want denied images to abort rendering. Quota violations (`PdfError::LimitExceeded`) always abort immediately.

## 5. Laravel views, HTTP responses, and storage disks

**Goal:** Boot a Laravel for Rust application with `PdfServiceProvider`, render a MiniJinja view with merge defaults, produce RFC 8187 `download` and `stream` responses, and save the PDF to a Laravel storage disk.

**Setup:** Requires `laravel-rust-pdf = "0.2"` and `laravel-rust = "0.2"` (with a view engine such as the `minijinja` feature or `oxblade`) and `PdfServiceProvider` registered on your `Application`.

```rust
use laravel::http::{Response, StatusCode};
use laravel::storage::Disk;
use laravel::view::ViewData;
use laravel_rust_pdf::{PdfError, PdfFactory, Result};

async fn export_invoice(disk: &Disk) -> Result<Response> {
    let mut data = ViewData::new();
    data.insert("name", "2026-0042");

    let mut defaults = ViewData::new();
    defaults.insert("name", "draft");
    defaults.insert("suffix", "final");

    let factory = PdfFactory::from_app();
    let mut pdf = factory.load_view_with_merge("billing::report", data, defaults)?;

    // Save to the default configured disk (PDF_DISK) or directly to a Disk handle.
    pdf.save_async("invoices/2026-0042.pdf", None).await?;
    pdf.save_to_disk(disk, "invoices/copy.pdf").await?;

    // Header injection attempts fail cleanly.
    assert!(matches!(
        pdf.download(Some("bad\r\nname.pdf")),
        Err(PdfError::InvalidFilename(_))
    ));

    // Attachment response with RFC 6266 + RFC 8187 UTF-8 filename and exact Content-Length.
    let response = pdf.download(Some("Résumé 2026.pdf"))?;
    assert_eq!(response.status(), StatusCode::OK);
    Ok(response)
}
```

**How it works and pitfalls:**
- `data` keys override matching keys in `defaults` (`merge_data`).
- `save_async`, `save_to_disk`, and `download` reuse the cached rendered bytes on the same `Pdf` instance so layout runs only once.
- For large documents under load, run rendering inside `tokio::task::spawn_blocking` (see [Laravel integration](laravel.md#offloading-cpu-bound-rendering-in-async-handlers)).

## 6. Custom `ViewRenderer` outside a booted Laravel app

**Goal:** Render named templates through your own `ViewRenderer` implementation in a CLI tool, worker, or test without booting a full `laravel::Application`.

**Setup:** Requires `laravel-rust-pdf = "0.2"` and `serde_json`.

```rust
use laravel_rust_pdf::{Orientation, PdfConfig, PdfFactory, Result, ViewRenderer};
use serde_json::{Map, Value, json};

struct SimpleTemplateRenderer;

impl ViewRenderer for SimpleTemplateRenderer {
    fn render_view(&self, name: &str, data: &Map<String, Value>) -> Result<String> {
        let heading = data.get("heading").and_then(Value::as_str).unwrap_or("Untitled");
        let status = data.get("status").and_then(Value::as_str).unwrap_or("draft");
        Ok(format!("<h1>{heading}</h1><p>Template: {name} ({status})</p>"))
    }
}

fn render_release_notes() -> Result<Vec<u8>> {
    let factory = PdfFactory::new(PdfConfig::default());

    let mut data = Map::new();
    data.insert("heading".to_owned(), json!("Release Notes"));
    let mut merge_data = Map::new();
    merge_data.insert("heading".to_owned(), json!("Fallback"));
    merge_data.insert("status".to_owned(), json!("published"));

    let mut first = factory.load_view_with_renderer(
        "notes.release",
        &data,
        &merge_data,
        &SimpleTemplateRenderer,
    )?;
    first.set_paper("a4", Orientation::Landscape);

    // Other documents from the same factory keep the factory defaults.
    let second = factory.make();
    assert_eq!(second.paper_orientation(), Orientation::Portrait);

    first.output()
}
```

**How it works and pitfalls:**
- `load_view_with_renderer` merges `merge_data` under `data` before calling `render_view`, matching Laravel's `loadView($view, $data, $mergeData)` precedence.
- Escape untrusted fields before interpolating them into HTML strings inside a custom `ViewRenderer`.

## 7. Standalone `laravel-rust-pdf-core` with legacy encoding and uncompressed output

**Goal:** Use `laravel-rust-pdf-core::Document` without `laravel-rust`, decode `ISO-8859-1` HTML bytes, set multiple Info fields at once, and produce uncompressed PDF streams for inspection.

**Setup:** Requires `laravel-rust-pdf-core = "0.2"` (or `laravel-rust-pdf = "0.2"`, which re-exports `Document`).

```rust
use std::collections::BTreeMap;
use laravel_rust_pdf_core::{Document, OptionValue, OutputOptions, PdfError, Result};

fn render_legacy_menu() -> Result<Vec<u8>> {
    // Document::new() defaults to US Letter (612 x 792 pt).
    let mut doc = Document::new();
    doc.load_html_bytes(b"<p>Caf\xe9 menu</p>", Some("ISO-8859-1"))?;

    let mut info = BTreeMap::new();
    info.insert("Title".to_owned(), "Menu".to_owned());
    info.insert("Subject".to_owned(), "Seasonal items".to_owned());
    doc.add_info_map(&info)?;

    let compressed = doc.output()?;
    let uncompressed = doc.output_with_options(OutputOptions::with_compression(false))?;
    assert!(compressed.windows(b"/FlateDecode".len()).any(|w| w == b"/FlateDecode"));
    assert!(!uncompressed.windows(b"/FlateDecode".len()).any(|w| w == b"/FlateDecode"));

    // Unsupported features fail explicitly rather than degrading silently.
    assert!(matches!(
        doc.set_encryption("user", Some("owner"), &["print"]),
        Err(PdfError::Unsupported(_))
    ));
    assert!(matches!(
        doc.set_option("enable_php", OptionValue::Bool(true)),
        Err(PdfError::Unsupported(_))
    ));

    Ok(compressed)
}
```

**How it works and pitfalls:**
- Unknown encoding labels passed to `load_html_bytes` return `PdfError::UnsupportedEncoding`.
- Remember that `Document::new()` defaults to US Letter (`612 × 792 pt`), whereas `Pdf::new()` defaults to A4 (`595.28 × 841.89 pt`). Call `doc.set_paper("a4", Orientation::Portrait)` if you want A4 in standalone core usage.

## 8. CSS background-image banner with confined assets and fallback

**Goal:** Paint a CSS `background` shorthand banner (`#e8eff5 url(banner.png) no-repeat center / cover`) from `MemoryResourceResolver`, and verify how blocked remote background URLs keep fallback color and foreground text while recording `DiagnosticKind::Resource`.

**Setup:** Requires `laravel-rust-pdf = "0.2"` and a valid PNG, JPEG, or SVG byte slice (`banner_png: Vec<u8>`).

```rust
use std::sync::Arc;
use laravel_rust_pdf::{DiagnosticKind, MemoryResourceResolver, Pdf, PdfError, Result};

fn render_banner(banner_png: Vec<u8>) -> Result<Vec<u8>> {
    // 1. Serve a bundled banner image from memory with no filesystem access.
    let mut assets = MemoryResourceResolver::new();
    assets.insert("banner.png", banner_png);

    let html = r#"
        <div style="height: 80pt; background: #e8eff5 url(banner.png) no-repeat center / cover">
          <h1>Quarterly Report</h1>
        </div>
    "#;

    let mut pdf = Pdf::load_html(html);
    pdf.set_resolver(Arc::new(assets));
    let bytes = pdf.output()?;
    assert!(bytes.starts_with(b"%PDF-1.7"));
    assert!(pdf.diagnostics().is_empty());

    // 2. A blocked remote background keeps its fallback color and text, and records a diagnostic.
    let mut blocked = Pdf::load_html(
        r#"<div style="height: 60pt; background: #e8eff5 url(https://example.invalid/banner.png) no-repeat">Fallback</div>"#,
    );
    let soft = blocked.output()?;
    assert!(soft.starts_with(b"%PDF-1.7"));
    assert!(blocked.diagnostics().iter().any(|d| d.kind == DiagnosticKind::Resource));

    blocked.set_warnings(true);
    assert!(matches!(blocked.output(), Err(PdfError::Warnings(_))));

    Ok(bytes)
}
```

**How it works and pitfalls:**
- `background: ...` resets any omitted longhand property to its default (`none`, transparent, `repeat`, `0% 0%`, `auto auto`). Put longhand overrides *after* a shorthand, or use `background-color` if you only want to change the fallback color.
- When both `<img src="banner.png">` and `background-image: url(banner.png)` share the same resolved URL and base context, the resolver runs once and one PDF XObject is shared between them.
- Repeating a tiny tile across a large box is skipped silently (without a diagnostic) if a tile dimension is `< 0.01 pt` or if the grid exceeds `4,096` tiles per box fragment or `16,384` tiles across the document. Use a larger `background-size` or `no-repeat`.
