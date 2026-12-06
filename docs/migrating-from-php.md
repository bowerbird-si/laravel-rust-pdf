# Migrating from PHP

This page maps each `barryvdh/laravel-dompdf` method and configuration option to its Rust equivalent in `laravel-rust-pdf` and notes intentional differences.

## API mapping

| PHP (`barryvdh/laravel-dompdf`) | Rust (`laravel-rust-pdf`) |
| --- | --- |
| `Pdf::loadHTML($html)` | `Pdf::load_html(html)` |
| `Pdf::loadHTML($bytes, $encoding)` | `Pdf::load_html_bytes(bytes, Some(encoding))` |
| `Pdf::loadFile($path)` | `PdfFactory::new(cfg).load_file(path)` or `Pdf::load_file(path)` |
| `Pdf::loadView($view, $data)` | `Pdf::load_view(name, data)` |
| `Pdf::loadView($view, $data, $mergeData)` | `Pdf::load_view_with_merge(name, data, merge_data)` |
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
| `$pdf->output(['compress' => 0])` | `pdf.output_with_options(OutputOptions::with_compression(false))` |
| `$pdf->save($path)` | `pdf.save(path)` |
| `$pdf->save($path, $disk)` | `pdf.save_async(path, Some(disk)).await` or `pdf.save_to_disk(&disk, path).await` |
| `$pdf->download('report.pdf')` | `pdf.download(Some("report.pdf"))` |
| `$pdf->stream('report.pdf')` | `pdf.stream(Some("report.pdf"))` |
| `$pdf->setEncryption(...)` | Returns `Err(PdfError::Unsupported(...))` in v0.1 |

## Intentional differences from PHP

- **Local files without `file://`:** `load_file` accepts plain confined local paths inside `chroot` without requiring an explicit `file://` prefix.
- **Paper size `statement`:** Both `half-letter` and `statement` resolve to 396 × 612 pt (PHP falls back to Letter for `statement`). Non-zero-origin landscape rectangles rotate around the retained origin.
- **Filename control characters:** `download` and `stream` reject control characters such as CR/LF (`\r`, `\n`) and NUL with `PdfError::InvalidFilename`, rather than percent-encoding them.
- **Security defaults:** Empty `chroot` denies all local resource reads. The built-in resolver does not fetch HTTP(S). Apps that need it supply a custom `ResourceResolver`, validate each URL with `validate_remote_url_with_addresses`, connect only to checked public addresses, and enforce time, redirect and byte limits.
- **Configuration:** Legacy `DOMPDF_*` PHP defines are not read. Use `PdfConfig` or `PDF_*` environment settings. Use `Pdf::try_with_config` to validate configuration immediately.
- **Font subsetting:** `enable_font_subsetting` is accepted but has no effect. Permitted TrueType fonts are embedded in full.
- **Unsupported in v0.1:** `setEncryption` returns `PdfError::Unsupported`. Embedded PHP, PDF JavaScript, PDF/A mode, and `getDomPDF()` backend escape hatches are not provided.
- **Standards extensions:** Supports CSS `@page` margin boxes with `counter(page)` and `counter(pages)`, inline `<svg>` vector painting, and opt-in heading-based PDF outlines (`set_outline(true)`).
