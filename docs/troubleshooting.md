# Troubleshooting

Diagnose `PdfError` variants, blocked assets, paper-size mismatches, font fallbacks, metadata precedence, and quota failures in `laravel-rust-pdf`.

## `PdfError` reference

| Variant | Trigger | Typical fix |
| --- | --- | --- |
| `PdfError::NoSourceLoaded` | Calling `render()`, `output()`, `save*()`, `download()`, or `stream()` before loading HTML, a file, or a view. | Call `load_html`, `load_html_bytes`, `load_file`, `load_view`, or `replace_*` first. |
| `PdfError::InvalidConfig(msg)` | Invalid orientation, media type, non-positive/NaN `dpi` or `font_height_ratio`, inverted/non-finite `PaperRect`, unknown `set_option` key, or unknown `add_info` key. | Validate inputs with `Pdf::try_with_config` and check `PDF_*` environment values. |
| `PdfError::InvalidFilename(msg)` | Empty filename, `.`, `..`, `/`, `\`, or any control character (`\r`, `\n`, `\0`) passed to `download`, `stream`, or `validate_filename`. | Sanitize user-derived names or omit `filename` (`None`) to use `document.pdf`. |
| `PdfError::UnsupportedEncoding(msg)` | Unrecognized charset label in `load_html_bytes`, or non-UTF-8 file in `load_file`. | Pass a standard encoding label (such as `"ISO-8859-1"` or `"UTF-8"`) or decode to UTF-8 first. |
| `PdfError::Unsupported(msg)` | Calling `set_encryption`, enabling `enable_php`, disabling `enable_html5_parser`, or setting a non-native `pdf_backend`. | Remove the unsupported option; see [Migrating from PHP](migrating-from-php.md). |
| `PdfError::ResourceDenied(msg)` | Top-level `load_file` outside `chroot` or empty `chroot`, disallowed URI scheme, or blocked remote URL. | Configure `PDF_CHROOT` / `PdfConfig::chroot`, or attach a custom `ResourceResolver` for remote URLs. |
| `PdfError::LimitExceeded(msg)` | HTML size, nesting depth, nodes, CSS rules, SVG nodes/dims/paths, image bytes, asset requests, pages, draw ops, table size, or output bytes exceeded `ResourceLimits`. | Reduce input size or raise the specific `ResourceLimits` field on `pdf.options_mut().limits`. |
| `PdfError::Io(err)` | Filesystem or Laravel storage disk write/read failure in `save`, `save_async`, or `save_to_disk`. | Check destination directory permissions and Laravel storage disk configuration. |
| `PdfError::Warnings(diags)` | One or more recoverable `Diagnostic` items were recorded while `show_warnings = true`. | Inspect each `Diagnostic` (`kind` and `message`), fix the missing asset/font, or disable `show_warnings`. |
| `PdfError::View(msg)` | Laravel view engine or custom `ViewRenderer` returned an error. | Check the view name, registered view namespace, and template variables. |
| `PdfError::Render(msg)` | Invalid base64 in a `data:` URI or an internal layout/PDF serialization failure. | Verify `data:` URI payloads and inspect the error message. |

## Common symptoms and fixes

### Local stylesheets, images, CSS backgrounds, or `load_file` fail with `ResourceDenied`

- **Cause:** `chroot` is empty by default (denying all local reads), the resolved path escapes `chroot` via `..` or a symlink, or the file sits in a sibling directory whose name shares a string prefix (for example `/srv/app-assets` when `chroot` is `/srv/app`).
- **Fix:** Add the canonical asset root directory to `PDF_CHROOT` or `PdfConfig::chroot` and set `set_base_path` (or `PDF_PUBLIC_PATH`) when HTML uses relative asset URLs. Keep symlinks pointing inside the same root, or use `MemoryResourceResolver` for static assets bundled in your binary.

### CSS `background-image` does not appear (or triggers `PdfError::Warnings`)

- **Cause:** Four common reasons:
  1. The URL was blocked by an empty `chroot`, a path outside `chroot`, or the offline built-in resolver (`https://...` without a custom `ResourceResolver`), or the image failed decoding. The engine keeps the fallback `background-color` and foreground content and records a `DiagnosticKind::Resource` diagnostic (which fails with `PdfError::Warnings` when `show_warnings = true`, including after upgrading from `0.1` to `0.2`).
  2. The declaration used unsupported syntax (multiple comma-separated layers, CSS gradients, `background-attachment`, `background-clip`, or `background-origin`), so the declaration was ignored.
  3. A tile-grid safety cap skipped the background silently (no diagnostic emitted): either a resolved tile dimension was `< 0.01 pt` (such as `0 0` or a tiny image scaled down), or the grid exceeded **4,096 tiles per box fragment** or **16,384 tiles across the document**.
  4. The element had zero width or height (for example an empty banner `<div>` without an explicit `height`).
- **Fix:** Inspect `pdf.diagnostics()` for `DiagnosticKind::Resource`; add local roots to `PDF_CHROOT` or bundle static art in `MemoryResourceResolver`; use a single `url(...)` layer; raise `background-size` or switch to `no-repeat` when tiling a tiny image across a large box; and set an explicit height on empty banner boxes.

### A `background` shorthand wipes out an earlier `background-image`, repeat, or size

- **Cause:** Following CSS rules, a valid `background` shorthand (for example `background: #ffffff;`) resets every omitted longhand property to its default (`background-image: none`, `background-repeat: repeat`, `background-position: 0% 0%`, `background-size: auto auto`).
- **Fix:** Place the `background` shorthand before longhand overrides, or set `background-color` when you only want to change the fallback color without clearing `background-image`.

### Page size switches from A4 to US Letter unexpectedly

- **Cause:** `laravel-rust-pdf-core`'s `Document::new()` defaults to US Letter (`612 × 792 pt`), whereas `laravel-rust-pdf`'s `Pdf::new()` defaults to A4 (`595.28 × 841.89 pt`). Calling `pdf.set_options(overrides, false)` also resets to core `EngineOptions::default()` (US Letter).
- **Fix:** Pass `merge_with_defaults = true` to `pdf.set_options(overrides, true)` to keep your `PdfConfig` defaults, or set `pdf.set_paper("a4", Orientation::Portrait)` / CSS `@page { size: A4; }` explicitly.

### Remote `https://` images fail even with `PDF_ENABLE_REMOTE=true`

- **Cause:** Two separate safeguards apply:
  1. The built-in `LocalResourceResolver` never performs outbound HTTP(S) network I/O.
  2. Even with a custom `ResourceResolver`, `validate_remote_url_with_addresses` rejects empty `allowed_remote_hosts`, non-80/443 ports, URL credentials, failed DNS lookups, and any private/loopback/link-local/special IP address (including `127.0.0.1` and `169.254.169.254`).
- **Fix:** Set `PDF_ALLOWED_REMOTE_HOSTS` to the exact public asset hostnames, implement `ResourceResolver` using `validate_remote_url_with_addresses`, and attach it with `pdf.set_resolver(...)`. See [Security and resource limits](security.md#remote-assets-and-ssrf-protection).

### Unicode characters are missing or fall back to Base 14 fonts

- **Cause:** Built-in PDF Base 14 fonts (`Helvetica`, `Times-Roman`, `Courier`) only cover WinAnsi (`cp1252`). Alternatively, a supplied `.ttf` font had a missing, truncated, or restricted OS/2 `fsType` table, causing the engine to refuse embedding and log a `DiagnosticKind::Font` warning.
- **Fix:** Register a permissive TrueType/OpenType font covering your character set via `pdf.register_font(FontRegistration::new(...))`, `PDF_FONT_DIRS`, or `@font-face`, and check `pdf.diagnostics()` for `DiagnosticKind::Font` or `DiagnosticKind::MissingGlyph`.

### `add_info("Title", ...)` is overwritten by the HTML `<title>` tag

- **Cause:** Matching PHP behavior, `render()` applies HTML `<title>` and `<meta name="author|description|keywords">` tags on top of metadata supplied before rendering.
- **Fix:** Call `pdf.render()?` first, then call `pdf.add_info("Title", "Override")?` before `pdf.output()?` (or omit `<title>` from the HTML template).

### `download()` or `stream()` returns `PdfError::InvalidFilename`

- **Cause:** The filename is empty, `.`, `..`, contains `/` or `\`, or contains control characters such as `\r`, `\n`, or `\0`. Unlike PHP, `laravel-rust-pdf` rejects control characters instead of percent-encoding them.
- **Fix:** Pass only a bare filename (no directory segments) with control characters stripped, or pass `None` to default to `"document.pdf"`.

### `output()` fails with `PdfError::Warnings` on a missing image or background

- **Cause:** `PDF_SHOW_WARNINGS=true` or `pdf.set_warnings(true)` escalates any recoverable diagnostic (such as a missing optional `<img>`, a blocked or corrupt CSS `background-image`, or a denied stylesheet) into `PdfError::Warnings`.
- **Fix:** Inspect the `Vec<Diagnostic>` inside `PdfError::Warnings(diags)` to see which resource or font failed, fix the underlying path/`chroot`/font, or keep `show_warnings = false` if partial fallback rendering is acceptable.

### Application boot fails with HTTP 500 after adding `PdfServiceProvider`

- **Cause:** `PdfServiceProvider::boot` validates `PdfConfig::to_engine_options()` eagerly. An invalid `PDF_PAPER_ORIENTATION` (must be `portrait` or `landscape`), invalid `PDF_MEDIA_TYPE` (`screen` or `print`), or non-positive `PDF_DPI` / `PDF_FONT_HEIGHT_RATIO` aborts boot.
- **Fix:** Check the boot error message and fix the offending `PDF_*` environment variable.

### `PdfError::LimitExceeded` on large reports or high-resolution images

- **Cause:** One of the conservative defaults in `ResourceLimits` was reached (for example `max_decoded_image_bytes = 64 MiB` across all images, `max_asset_requests = 128`, `max_draw_ops = 500,000`, or `max_output_bytes = 64 MiB`). Note that image memory is budgeted before decoding using `width * height * (native_bpp + 8)`.
- **Fix:** Downscale oversized images before embedding or raise only the specific field you need on `pdf.options_mut().limits` for trusted internal reports.

## Next steps

- Review chroot, remote-fetch, and resource limit defaults in [Security and limits](security.md).
- Compare DomPDF behavior and traps in [Migrating from PHP](migrating-from-php.md).
- Copy tested rendering workflows from the [Cookbook](cookbook.md).
