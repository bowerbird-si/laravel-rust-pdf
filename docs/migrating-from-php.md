# Migrating from PHP

Map `barryvdh/laravel-dompdf` v3.1.2 methods, `config/dompdf.php` keys, and options to `laravel-rust-pdf`, and review every intentional difference.

## Side-by-side example

In PHP (`barryvdh/laravel-dompdf`):

```php
use Barryvdh\DomPDF\Facade\Pdf;

$pdf = Pdf::loadView('billing.invoice', ['id' => '2026-0042'], ['status' => 'final'])
    ->setPaper('a4', 'portrait')
    ->addInfo(['Title' => 'Invoice 2026-0042']);

$pdf->save('invoices/2026-0042.pdf', 'public');
return $pdf->download('invoice-2026-0042.pdf');
```

In Rust (`laravel-rust-pdf`):

```rust
use laravel::http::Response;
use laravel::view::ViewData;
use laravel_rust_pdf::{Orientation, PdfFactory, Result};

async fn download_invoice() -> Result<Response> {
    let mut data = ViewData::new();
    data.insert("id", "2026-0042");
    let mut merge_data = ViewData::new();
    merge_data.insert("status", "final");

    let mut pdf = PdfFactory::from_app()
        .load_view_with_merge("billing.invoice", data, merge_data)?;
    pdf.set_paper("a4", Orientation::Portrait)
        .add_info("Title", "Invoice 2026-0042")?;

    pdf.save_async("invoices/2026-0042.pdf", Some("public")).await?;
    pdf.download(Some("invoice-2026-0042.pdf"))
}
```

## API mapping

| PHP (`barryvdh/laravel-dompdf`) | Rust (`laravel-rust-pdf`) |
| --- | --- |
| `Pdf::loadHTML($html)` | `Pdf::load_html(html)` or `factory.load_html(html)` |
| `Pdf::loadHTML($bytes, $encoding)` | `Pdf::load_html_bytes(bytes, Some(encoding))` |
| `Pdf::loadFile($path)` | `PdfFactory::new(cfg).load_file(path)` or `Pdf::load_file(path)` |
| `Pdf::loadView($view, $data)` | `Pdf::load_view(name, data)` or `factory.load_view(name, data)` |
| `Pdf::loadView($view, $data, $mergeData)` | `Pdf::load_view_with_merge(name, data, merge_data)` |
| `app('dompdf.wrapper')` | `PdfFactory::from_app().make()` or `Pdf::from_app()` |
| `$pdf->setPaper('a4', 'landscape')` | `pdf.set_paper("a4", Orientation::Landscape)` |
| `$pdf->setPaper([0, 0, 300, 400])` | `pdf.set_paper_rect([0.0, 0.0, 300.0, 400.0], Orientation::Portrait)` |
| `$pdf->setOption('dpi', 120)` | `pdf.set_option("dpi", 120)` |
| `$pdf->setOptions($opts, $merge)` | `pdf.set_options(opts, merge)` |
| `$pdf->setBaseHost($host)` | `pdf.set_base_host(host)` |
| `$pdf->setBasePath($path)` | `pdf.set_base_path(path)` |
| `$pdf->setProtocol($proto)` | `pdf.set_protocol(proto)` |
| `$pdf->setHttpContext($ctx)` | `pdf.set_http_context(HttpContext::with_timeout_secs(secs))` |
| `$pdf->setWarnings(true)` | `pdf.set_warnings(true)` |
| `$pdf->addInfo(['Title' => '...'])` | `pdf.add_info("Title", "...")` or `pdf.add_info_map(&map)` |
| `$pdf->render()` | `pdf.render()` |
| `$pdf->output()` | `pdf.output()` |
| `$pdf->output(['compress' => 0])` | `pdf.output_with_options(OutputOptions::with_compression(false))` |
| `$pdf->save($path)` | `pdf.save(path)` |
| `$pdf->save($path, $disk)` | `pdf.save_async(path, Some(disk)).await` or `pdf.save_to_disk(&disk, path).await` |
| `$pdf->download('report.pdf')` | `pdf.download(Some("report.pdf"))` |
| `$pdf->stream('report.pdf')` | `pdf.stream(Some("report.pdf"))` |
| `$pdf->setEncryption(...)` | Returns `Err(PdfError::Unsupported(...))` in v0.1 |
| `$pdf->getDomPDF()` | Not provided; use typed `Pdf` / `Document` APIs directly |

## Configuration mapping (`config/dompdf.php` -> `PdfConfig`)

Instead of publishing `config/dompdf.php` or setting legacy `DOMPDF_*` defines, register `PdfServiceProvider` and configure `PDF_*` environment variables (or construct `PdfConfig` directly):

| `config/dompdf.php` key | `PdfConfig` field | Environment variable | Default |
| --- | --- | --- | --- |
| `show_warnings` | `show_warnings` | `PDF_SHOW_WARNINGS` | `false` |
| `public_path` | `public_path` | `PDF_PUBLIC_PATH` | unset |
| `convert_entities` | `convert_entities` | `PDF_CONVERT_ENTITIES` | `true` |
| `disk` | `disk` | `PDF_DISK` | unset |
| `options.default_paper_size` | `default_paper_size` | `PDF_PAPER_SIZE` | `"a4"` |
| `options.default_paper_orientation` | `default_paper_orientation` | `PDF_PAPER_ORIENTATION` | `"portrait"` |
| `options.default_font` | `default_font` | `PDF_DEFAULT_FONT` | `"serif"` |
| `options.default_media_type` | `default_media_type` | `PDF_MEDIA_TYPE` | `"screen"` |
| `options.dpi` | `dpi` | `PDF_DPI` | `96.0` |
| `options.font_height_ratio` | `font_height_ratio` | `PDF_FONT_HEIGHT_RATIO` | `1.1` |
| `options.enable_font_subsetting` | `enable_font_subsetting` | `PDF_FONT_SUBSETTING` | `false` |
| `options.enable_remote` | `enable_remote` | `PDF_ENABLE_REMOTE` | `false` |
| `options.allowed_remote_hosts` | `allowed_remote_hosts` | `PDF_ALLOWED_REMOTE_HOSTS` | empty |
| `options.chroot` | `chroot` | `PDF_CHROOT` | empty (denies all local reads) |
| `options.font_dir` | `font_dirs` | `PDF_FONT_DIRS` | empty |
| *(Rust extension)* | `enable_outline` | `PDF_ENABLE_OUTLINE` | `false` |

`options.temp_dir`, `options.font_cache`, and `options.log_output_file` are accepted by `set_option` for compatibility, but the Rust engine renders in memory and returns structured `Diagnostic` values rather than writing temp or log files.

## Intentional differences from PHP

Every diverged ability is also tracked in [`parity.toml`](../parity.toml) alongside the 119 PHP fixtures.

- **Encryption (`setEncryption`):** Deferred beyond v0.1. Calling `set_encryption` returns `Err(PdfError::Unsupported(_))` instead of returning an unencrypted PDF silently.
- **Embedded scripting (`enable_php`, `enable_javascript`):** Setting `enable_php` to `true` returns `PdfError::Unsupported`. `enable_javascript` is accepted as a boolean for config compatibility, but the serializer never emits PDF `/JavaScript` or `/Launch` actions.
- **Engine escape hatches and PDF/A:** `getDomPDF()`, PHP DOM/canvas/event callbacks, custom PHP `pdf_backend` classes, and PDF/A conformance mode are not exposed. The engine produces standard ISO 32000-1 PDF 1.7.
- **Background tiling:** Rust skips degenerate or oversized tile grids. Use a larger `background-size` or `no-repeat`, and see the [resource quotas](security.md#resource-quotas-resourcelimits).
- **Stricter local `chroot` default:** An empty `chroot` denies every local read (`load_file`, external CSS, images, and `@font-face`). Configure `PDF_CHROOT` explicitly; see [Security and resource limits](security.md#local-filesystem-confinement-chroot).
- **Offline built-in resolver for remote HTTP(S):** Enabling `enable_remote` does not make the built-in resolver open outbound connections. Supply a custom `ResourceResolver` backed by `validate_remote_url_with_addresses` with a non-empty `allowed_remote_hosts` list, pinned public socket addresses, and timeout/redirect/byte limits.
- **Filename control characters:** `download` and `stream` reject control characters such as `\r`, `\n`, and `\0` with `PdfError::InvalidFilename` rather than percent-encoding them.
- **Legacy defines:** `DOMPDF_*` compatibility dictionaries are not read. Use typed `PdfConfig` and `PDF_*` environment variables, and validate early with `Pdf::try_with_config` or `PdfServiceProvider`.
- **Font subsetting:** `enable_font_subsetting` is accepted without changing output; eligible TrueType fonts are embedded in full with `/ToUnicode` CMaps.
- **Plain local paths in `load_file`:** Unlike the pinned PHP wrapper when no protocol is set, `load_file` accepts plain confined local paths inside `chroot` without requiring a `file://` prefix.
- **Paper geometry improvements:** Both `statement` and `half-letter` resolve to `396 × 612 pt` (PHP falls back to Letter for `statement`), and non-zero-origin landscape rectangles rotate around their retained lower-left origin `(x1, y1)`.
- **Standards extensions:** Adds CSS `@page` margin boxes with `counter(page)` and `counter(pages)`, inline `<svg>` vector rendering, and opt-in heading-based PDF outlines (`set_outline(true)`). See [Layout and styling](layout-and-styling.md).

## Common migration traps

1. **`set_options(..., false)` switches A4 back to Letter:** Just like PHP, replacing options without `merge_with_defaults = true` resets defaults to the core engine's Letter paper size. Pass `true` to preserve `PdfConfig` defaults.
2. **Pre-render vs post-render `add_info`:** Calling `add_info("Title", ...)` before `render()` is overridden if the HTML contains `<title>`. Call `add_info` after `render()` to force an override.
3. **Relative assets require both `chroot` and base path:** Setting `set_base_path` (or `PDF_PUBLIC_PATH`) controls URL resolution only; it does not grant permission. Also include that directory in `PDF_CHROOT`.
4. **Blocking async workers:** PHP-FPM runs one request per process; in Tokio-based Laravel for Rust apps, wrap large PDF renders in `tokio::task::spawn_blocking` (see [Laravel integration](laravel.md#offloading-cpu-bound-rendering-in-async-handlers)).

## Next steps

- Review CSS Paged Media, `@page` margin boxes, and fonts in [Layout and styling](layout-and-styling.md).
- Configure `PdfServiceProvider`, storage disks, and HTTP responses in [Laravel integration](laravel.md).
- Copy tested recipes from the [Cookbook](cookbook.md) or diagnose errors in [Troubleshooting](troubleshooting.md).
