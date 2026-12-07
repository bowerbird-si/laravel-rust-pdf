# Security and resource limits

Review trust boundaries, `chroot` confinement, SSRF-safe remote URL validation, `ResourceLimits` quotas, and fail-closed policies in `laravel-rust-pdf`.

## Trust boundaries

`laravel-rust-pdf` treats the following inputs as **untrusted or semi-trusted**:

- HTML strings and raw HTML byte streams
- Inline CSS, `<link rel="stylesheet">`, and `@import` rules
- Inline `<svg>` and external SVG, PNG, JPEG, and `data:` URI assets
- TrueType / OpenType font files
- Filenames passed to `download()` and `stream()`

The following values are **trusted application configuration** and must never be populated from untrusted user input:

- `PdfConfig` and `EngineOptions` (`chroot`, `font_dirs`, `allowed_remote_hosts`, `enable_remote`, `limits`)
- Laravel view template names passed to `load_view`
- Output paths and disk names passed to `save`, `save_async`, and `save_to_disk`

Both `laravel-rust-pdf-core` and `laravel-rust-pdf` enforce `#![forbid(unsafe_code)]`.

## Local filesystem confinement (`chroot`)

Local reads for `load_file`, `<link rel="stylesheet">`, `@import`, `<img src>`, CSS background URLs, and `@font-face` all share the same confined file reader:

- **Default deny:** When `options.chroot` is empty (the default), every local filesystem read fails with `PdfError::ResourceDenied`.
- **Handle-relative opens:** `read_confined_file` opens each configured root directory via `cap-std` directory handles and resolves relative paths under that handle, stopping `..` path traversal, symlink escapes pointing outside the root, sibling directory prefix collisions (`/srv/app-secret` vs `/srv/app`), and validate-then-open (TOCTOU) symlink races.
- **Regular files only:** On Unix, handle-relative opens pass `O_NONBLOCK` and check `metadata.is_file()` before reading, rejecting directories, FIFOs, sockets, and device nodes without blocking a worker thread.
- **Bounded reads:** Every local file read checks both file metadata length and actual bytes read against `limits.max_asset_bytes`.
- **No implicit vendor roots:** Unlike PHP setups that read bundled engine directories implicitly, the Rust renderer reads only paths inside your configured `chroot` or `font_dirs`.

`verify_confined_path` is a path-query helper only; never use it to authorize a separate `std::fs::read` call. Use `read_confined_file` when opening confined files directly.

For static application assets that do not need filesystem access at all, attach a `MemoryResourceResolver` via `pdf.set_resolver(Arc::new(resolver))`.

## Remote assets and SSRF protection

The built-in `LocalResourceResolver` and `MemoryResourceResolver` are **offline by default** and never open outbound HTTP(S) connections. Setting `enable_remote = true` or configuring `HttpContext` alone does not perform network requests; the built-in resolver validates the URL and then returns `PdfError::ResourceDenied("no remote HTTP fetcher configured ...")`.

To allow controlled remote asset fetching, implement `ResourceResolver` and validate every URL with `laravel_rust_pdf::core::validate_remote_url_with_addresses`:

```rust
use laravel_rust_pdf::core::validate_remote_url_with_addresses;
use laravel_rust_pdf::{
    BaseContext, EngineOptions, PdfError, ResolvedResource, ResourceResolver, Result,
};

struct AllowlistedHttpResolver;

impl ResourceResolver for AllowlistedHttpResolver {
    fn resolve(
        &self,
        reference: &str,
        base: &BaseContext,
        options: &EngineOptions,
    ) -> Result<ResolvedResource> {
        let (_url, _addrs) = validate_remote_url_with_addresses(reference, options)?;

        // Connect ONLY to a SocketAddr from `_addrs` while preserving `_url`'s hostname
        // for the HTTP Host header and TLS SNI. Do not let the HTTP client re-resolve DNS.
        // Respect `base.http_context.timeout_secs`, `base.http_context.max_redirects` (default 0),
        // revalidate every redirect target, and cap response bytes at `options.limits.max_asset_bytes`.
        let _timeout = base.http_context.timeout_secs.unwrap_or(5);
        Err(PdfError::ResourceDenied(
            "wire your HTTP client here".to_owned(),
        ))
    }
}
```

### What `validate_remote_url_with_addresses` enforces

1. `options.enable_remote` must be `true`.
2. `options.allowed_remote_hosts` must be non-empty, and the URL host must match an entry case-insensitively.
3. Only `http` and `https` schemes on ports `80` and `443` are accepted.
4. Embedded URL credentials (`user:pass@host`) are rejected.
5. DNS resolution fails closed when lookup fails or returns no addresses.
6. Every resolved IP must pass `laravel_rust_pdf::core::is_public_ip`, which rejects loopback (`127.0.0.0/8`, `::1`), RFC 1918 private networks (`10/8`, `172.16/12`, `192.168/16`), CGNAT (`100.64/10`), link-local / cloud metadata (`169.254/16`, `fe80::/10`), IPv6 ULA (`fc00::/7`), IPv4-mapped IPv6 (`::ffff:0:0/96`), multicast, documentation, benchmarking, and reserved ranges.

### What your custom resolver must still enforce

- **Pin the validated socket address:** Connect to a returned `SocketAddr` instead of letting an HTTP client perform a second DNS lookup (prevents DNS rebinding).
- **Disable or revalidate redirects:** `HttpContext::max_redirects` defaults to `0`. If you allow redirects, revalidate every `Location` URL through `validate_remote_url_with_addresses` before following it.
- **Bound time and body size:** Apply `base.http_context.timeout_secs` and stop reading once response bytes exceed `options.limits.max_asset_bytes`.
- **No ambient credentials:** Never attach session cookies, bearer tokens, or internal authorization headers to renderer fetches.

## Resource quotas (`ResourceLimits`)

`ResourceLimits` bounds CPU, memory, and parser amplification during construction and before pixel decoding. Any breach returns `PdfError::LimitExceeded` rather than truncating output silently.

| Field | Default | Enforced against |
| --- | --- | --- |
| `max_html_bytes` | `16 MiB` | Source HTML input length. |
| `max_nesting_depth` | `128` | DOM nesting depth (hard ceiling `256`; SVG XML depth capped at `min(max_nesting_depth, 64)`). |
| `max_html_nodes` | `100,000` | Total HTML arena nodes during `html5ever` construction. |
| `max_html_attributes` | `128` | Attributes per HTML element. |
| `max_html_payload_bytes` | `16 MiB` | Combined HTML text and attribute bytes. |
| `max_css_bytes` | `16 MiB` | Combined CSS source bytes across inline and external sheets. |
| `max_css_rules` | `10,000` | Combined CSS rules across all loaded sheets. |
| `max_css_depth` | `32` | Nested CSS blocks including nested `@media` rules (hard ceiling `64`). |
| `max_asset_requests` | `128` | External, local, `data:`, stylesheet `@import`, CSS background URL, and `@font-face` loads per document. |
| `max_asset_bytes` | `8 MiB` | Maximum raw bytes per compressed image, stylesheet, font, SVG, or `data:` URI. |
| `max_decoded_image_bytes` | `64 MiB` | Aggregate decoded image and RGBA/16-bit conversion memory, checked from image headers before pixel decoding. |
| `max_svg_nodes` | `50,000` | XML nodes in one SVG (`roxmltree` node cap). |
| `max_svg_dim` | `100,000` | Maximum SVG intrinsic width/height or `viewBox` dimension. |
| `max_path_ops` | `100,000` | Total path operations across shapes in one SVG. |
| `max_pages` | `10,000` | Output PDF page count. |
| `max_draw_ops` | `500,000` | Total drawing operations across the document, including each placed SVG's path ops. |
| `max_output_bytes` | `64 MiB` | Laid-out text bytes, aggregate unencoded page streams, and final serialized PDF bytes. |
| `max_font_dir_entries` | `128` | Total directory entries inspected across `font_dirs`. |
| `max_font_dir_bytes` | `32 MiB` | Aggregate bytes of loaded font files across `font_dirs`. |

Table layout also caps individual `colspan`, `rowspan`, and `<col span>` values at `128`, table columns at `1,024`, and expanded table cell area at `100,000`.

Tune quotas per document for untrusted inputs:

```rust
use laravel_rust_pdf::Pdf;

let mut pdf = Pdf::load_html("<p>User content</p>");
let limits = &mut pdf.options_mut().limits;
limits.max_pages = 25;
limits.max_asset_requests = 16;
limits.max_output_bytes = 8 * 1024 * 1024;
```

### CSS background-image and tile limits

CSS `background-image` and `background: url(...)` share the `ResourceResolver`, `chroot`, `enable_remote`, `allowed_remote_hosts`, asset cache, and image/SVG budgets (`max_asset_requests`, `max_asset_bytes`, `max_decoded_image_bytes`, `max_svg_nodes`, `max_svg_dim`, `max_path_ops`, `max_draw_ops`) with `<img>`. Inline background URLs are cached by DOM node and declaration so repeated `<thead>` headers share URL allocations. A missing, blocked, or corrupt background leaves the fallback `background-color` and foreground content intact and records a `DiagnosticKind::Resource` diagnostic (which fails with `PdfError::Warnings` when `show_warnings = true`). Exceeding a `ResourceLimits` quota fails immediately with `PdfError::LimitExceeded`.

To stop tile bombs, a background image is skipped before emitting paint operations (without recording a diagnostic, keeping `background-color` and foreground content intact) when either resolved tile dimension is below `0.01 pt` or when the full tile grid would exceed **4,096 tiles per box fragment** or **16,384 tiles across the document** (checked per grid before painting). Every painted tile still charges `max_draw_ops` (1 operation per raster tile; `2 + commands + path_ops` per SVG tile).

## Diagnostics and strict warning mode

Recoverable issues during rendering (missing or denied optional images/stylesheets, missing font glyphs, unreadable or restricted font OS/2 tables, unsupported CSS/SVG hints) are recorded as `Diagnostic` entries (`DiagnosticKind::Resource`, `DiagnosticKind::MissingGlyph`, `DiagnosticKind::Layout`, `DiagnosticKind::Font`).

- With `show_warnings = false` (default), rendering still produces a PDF and you can inspect `pdf.diagnostics()` afterward.
- With `pdf.set_warnings(true)` (or `PDF_SHOW_WARNINGS=true`), any recorded diagnostic fails `render()` / `output()` with `PdfError::Warnings(Vec<Diagnostic>)`.

## Active content, headers, and encryption

- **No embedded scripting:** `enable_php = true` returns `PdfError::Unsupported`. The PDF serializer never emits `/JavaScript` or `/Launch` actions, and external URI annotations permit only `http://`, `https://`, and email link schemes.
- **No XXE or SVG scripts:** SVG parsing uses `roxmltree` (rejecting DTD entity expansion and external entities) and ignores `<script>` and `<foreignObject>`.
- **Header-injection defense:** `download` and `stream` validate filenames via `validate_filename`, rejecting `\r`, `\n`, `\0`, `/`, `\`, empty names, `.`, and `..` with `PdfError::InvalidFilename`.
- **No silent plaintext fallback:** `set_encryption` returns `PdfError::Unsupported` rather than silently returning an unencrypted PDF.

## Reporting security issues

See [SECURITY.md](../SECURITY.md) for responsible vulnerability disclosure instructions and [design/threat-model.md](../design/threat-model.md) for the full threat model and continuous fuzzing targets.
