# Threat model: laravel-rust-pdf

This document identifies the security boundaries, trust assumptions, threats, and
mitigations for `laravel-rust-pdf-core` and `laravel-rust-pdf`.

## Assets and trust boundaries

- **Untrusted or semi-trusted inputs:** HTML strings, inline and external CSS,
  SVG markup, raster image bytes (`PNG`, `JPEG`, `data:` URIs), TrueType fonts,
  and response filenames passed to `download()` / `stream()`.
- **Trusted application configuration:** `PdfConfig`, `EngineOptions::chroot`,
  `EngineOptions::font_dirs`, `EngineOptions::allowed_remote_hosts`,
  `ResourceLimits`, and Laravel view template names. Templates must come from
  application code, never from untrusted user input.
- **Protected host resources:** Local filesystem outside `chroot` and
  `font_dirs`, internal network endpoints (loopback, RFC 1918 private networks,
  link-local / cloud metadata addresses), host CPU and RAM, and HTTP response
  headers.

## Threats and mitigations

### 1. Local file disclosure via `chroot` escape, symlink traversal, or TOCTOU races

- **Threat:** Malicious `<img src>`, CSS background URLs, `<link rel="stylesheet">`, `@import`,
  `@font-face`, or `loadFile()` references using `..` segments, sibling directory
  prefix collisions (`/srv/app-secret` vs `/srv/app`), `file://` URIs, symlinks
  pointing outside the configured root, special files (such as blocking FIFOs),
  or validate-then-open (TOCTOU) symlink swaps could read sensitive host files or
  hang a worker.
- **Mitigation:**
  - Local reads are denied completely when `options.chroot` is empty.
  - `read_confined_file` enforces chroot confinement using `cap-std` directory
    handles (`cap_std::fs::Dir::open_ambient_dir`) and handle-relative opens
    (`open_regular_file`), eliminating validate-then-open races and preventing
    symlink or `..` escapes outside the opened root handle.
  - On Unix, handle-relative opens pass `O_NONBLOCK` before checking
    `metadata.is_file()`, rejecting directories, FIFOs, sockets, and device nodes
    without blocking. `read_bounded_file` enforces `max_asset_bytes` on both
    file metadata length and actual bytes read (`Read::take(max_bytes + 1)`).
  - Stylesheets, `@import`, `@font-face`, and images all share this same
    chroot-confined resolution path. Configured `font_dirs` scanning likewise
    opens directories via `cap-std` handles and `open_regular_file`.
  - `verify_confined_path` is documented strictly as a path-query helper
    (canonicalizing and comparing normalized path components rather than string
    prefixes), never as authorization for a subsequent open.
  - Unsupported URI schemes (anything outside `data:`, `file:`, and explicitly
    permitted `http:`/`https:`) are rejected.
  - Output paths passed to `save()` remain separate from HTML resource resolution.

### 2. Server-Side Request Forgery (SSRF) via `enable_remote` (`isRemoteEnabled`)

- **Threat:** Turning on remote fetching could allow attacker-controlled HTML to
  probe loopback (`127.0.0.1`, `::1`), private RFC 1918/ULA ranges, CGNAT
  (`100.64.0.0/10`), or cloud metadata endpoints (`169.254.169.254`), to bypass
  checks via DNS rebinding, or to leak ambient credentials over arbitrary ports.
- **Mitigation:**
  - `enable_remote` defaults to `false`; modifying `HttpContext` (`setHttpContext`)
    never enables remote loading.
  - The built-in `LocalResourceResolver` (and `MemoryResourceResolver`) is
    **offline by default** and never opens outbound network connections; remote
    HTTP(S) fetching requires an application-supplied custom `ResourceResolver`.
  - `validate_remote_url` and `validate_remote_url_with_addresses` provide a
    fail-closed validator: they require both `enable_remote == true` AND a
    non-empty `allowed_remote_hosts` exact-host allowlist, restrict schemes to
    `http`/`https` and ports to `80`/`443`, reject embedded URL credentials,
    perform DNS resolution failing closed when resolution fails or yields no
    addresses, and reject any non-public IPv4/IPv6 address (loopback, private,
    link-local, CGNAT, multicast, reserved, and non-public IPv4-mapped IPv6).
  - Custom resolvers should connect directly to the checked `SocketAddr` returned
    by `validate_remote_url_with_addresses` (preserving the hostname for HTTP
    `Host` and TLS SNI) rather than resolving DNS a second time, revalidate every
    redirect, and enforce time and byte limits. Redirects default to `0`
    (`HttpContext::max_redirects`).

### 3. Denial of Service via decompression bombs, parser/layout amplification, or infinite pagination

- **Threat:** Crafted HTML, deeply nested DOM/CSS/SVG trees, giant table spans,
  large `data:` URIs, compressed 8-bit or 16-bit PNG decompression bombs,
  malformed SVG paths, repeated SVG placements, CSS tile grids, recursive `@import` loops,
  unbounded font-directory scans, oversized unbreakable blocks, or huge PDF
  streams could exhaust memory, stack space, or CPU time.
- **Mitigation:**
  - Explicit budgets in `ResourceLimits` are enforced *during construction* and
    *before* decoding or large allocations, returning `PdfError::LimitExceeded`:
    - **HTML parsing (`ArenaSink`):** 16 MiB input (`max_html_bytes`), 128 DOM
      nesting levels with a hard ceiling of 256 (`max_nesting_depth`), 100,000
      arena nodes (`max_html_nodes`), 128 attributes per element
      (`max_html_attributes`), and 16 MiB combined text and attribute payload
      (`max_html_payload_bytes`), enforced incrementally as `html5ever` builds
      the arena.
    - **CSS parsing:** 16 MiB aggregate CSS source (`max_css_bytes`), 10,000
      combined rules across inline, external, and imported sheets
      (`max_css_rules`), and 32 nested CSS blocks with a hard ceiling of 64
      (`max_css_depth`). `@import` loading deduplicates visited URLs in cascade
      order and counts against `max_asset_requests` (default 128).
    - **SVG parsing & vector sharing:** 8 MiB per SVG (`max_asset_bytes`),
      50,000 XML nodes enforced via `roxmltree::ParsingOptions::nodes_limit`
      (`max_svg_nodes`), nesting depth capped at `min(max_nesting_depth, 64)`,
      finite positive intrinsic/viewBox dimensions capped at `max_svg_dim`
      (default 100,000), `max_path_ops` (default 100,000) total path operations
      across all shapes, and close-path (`Z`/`z`) progress guarantees so
      malformed repeated path tokens cannot spin. Composed transforms, stroke
      widths, and path coordinates must remain finite at PDF operand precision.
      Repeated placements of an
      external SVG share one `Arc<ParsedSvg>` command tree instead of cloning
      vector paths per use.
    - **Tables:** Individual `colspan`, `rowspan`, and `<col span>` attributes
      are capped at 128, table columns at 1,024, and expanded table cell area at
      100,000.
    - **Raster image decoding (8-bit and 16-bit):** Compressed assets are capped
      at 8 MiB (`max_asset_bytes`). Image dimensions and native decoder color
      depth are inspected from headers before pixel decoding begins and charged
      as `width * height * (native_bytes_per_pixel + 8)` against the 64 MiB
      aggregate decoded memory budget (`max_decoded_image_bytes`), accounting
      for both native 16-bit buffers (such as `Rgba16` at 8 Bpp) and RGBA8 /
      split RGB+alpha conversion buffers.
    - **CSS background images:** The same cache and asset/decoded-image
      budgets handle `<img>` and backgrounds. Inline background URLs are cached
      by DOM node and declaration, so repeated table headers share their URL allocations.
      A background grid is skipped
      before emitting paint operations if a tile dimension is below 0.01 pt or
      the grid would exceed 4,096 tiles per box fragment or 16,384 document-wide.
      Each accepted tile shares its raster XObject or SVG command tree, counts
      toward the drawing limit, and is clipped to the box in the PDF stream.
      SVG artwork is also clipped to its own tile viewport.
    - **Pagination, drawing operations, and PDF output:** Documents are capped
      at 10,000 pages (`max_pages`), 500,000 drawing operations including each
      placed SVG's path operations (`max_draw_ops`), and 64 MiB
      (`max_output_bytes`) enforced across laid-out text, accumulating unencoded
      page content streams, Flate/uncompressed stream writes, and final
      serialized PDF bytes. `break-inside: avoid` and repeating table headers
      check fresh-page fit before advancing pages so oversized blocks fragment
      instead of looping.
  - **Bounded font-directory scanning and fail-closed OS/2 embedding checks:**
    - `FontDirectoryCache` bounds total inspected entries across `font_dirs`
      (`max_font_dir_entries`, default 128), per-font file size
      (`max_asset_bytes`), and aggregate directory font bytes
      (`max_font_dir_bytes`, default 32 MiB), caching only raw font bytes and
      never per-document glyph-use state.
    - `FontRegistry::register_raw` fails closed on OS/2 embedding validation:
      fonts with duplicate OS/2 table records, unsupported OS/2 versions (`> 5`),
      truncated or unreadable OS/2 tables, or restricted/bitmap-only `fsType`
      flags (`0x0002 | 0x0200`) are rejected with a font diagnostic rather than
      embedded.
  - Both crates enforce `#![forbid(unsafe_code)]`, eliminating memory-safety bugs
    in first-party code.

### 4. HTTP header injection and unsafe fallbacks via `Content-Disposition` filenames

- **Threat:** Unvalidated filenames containing CR/LF (`\r`, `\n`), NUL, path
  separators (`/`, `\`), or unescaped quotes could split HTTP headers or write
  outside intended client download folders. Non-ASCII or `%`-containing names
  such as `".💡"` or `"..%"` could also collapse to dot path components after
  ASCII stripping.
- **Mitigation:**
  - `validate_filename` rejects empty strings, `.`, `..`, `/`, `\`, and all ASCII
    control characters (`char::is_control`), returning `PdfError::InvalidFilename`.
  - `content_disposition` builds a transliterated ASCII fallback (NFD
    decomposition and ligature mapping, stripping `%` and escaping `"` and `\`),
    replaces any stripped/trimmed fallback that collapses to `""`, `"."`, or
    `".."` with `"document.pdf"`, and appends an RFC 8187 percent-encoded
    `filename*=utf-8''...` parameter whenever the original name differs.

### 5. Active content, XML External Entities (XXE), and script injection

- **Threat:** Embedded PHP, PDF JavaScript actions, PDF `/Launch` actions,
  `javascript:` links, or SVG DTD/entity expansion and `<script>` / `<foreignObject>`
  elements could execute code or disclose files.
- **Mitigation:**
  - `enable_php = true` is explicitly rejected with `PdfError::Unsupported`.
  - The PDF serializer never emits `/JavaScript`, `/Launch`, or `javascript:` URI
    actions; external link annotations permit only `http://`, `https://`, and
    `mailto:`.
  - HTML `<script>`, `<noscript>`, and `<template>` elements are ignored.
  - SVG parsing uses `roxmltree`, which rejects DTD entity expansion and external
    entities by design, and the SVG renderer skips `<script>`, `<foreignObject>`,
    and external references.

### 6. Unencrypted output presented as encrypted

- **Threat:** Silently ignoring `setEncryption` would return plaintext PDF bytes
  to callers expecting password protection.
- **Mitigation:** `set_encryption` always returns `Err(PdfError::Unsupported(...))`
  in v0.1 rather than silently producing an unencrypted PDF.

## Continuous fuzzing coverage

Four `libFuzzer` targets in `fuzz/` with committed synthetic seed corpora
exercise all untrusted parser, decoder, layout, and header-sanitization surfaces
under tight `ResourceLimits`:

- `html_to_pdf` — UTF-8/lossy HTML5 and raw byte encoding decoding
  (`load_html_bytes`), CSS layout, pagination, and PDF 1.7 serialization.
- `css_and_svg` — CSS 2.1, CSS Paged Media (`@page`, `@font-face`, `@import`),
  inline and wrapped `<svg>` vector path/shape rendering, and `data:` URI
  decoding, including background URL declarations and sizing.
- `paper_and_headers` — `Content-Disposition` filename validation and header
  injection invariants, paper names and finite custom `PaperRect` bounds, PDF
  Info metadata, security-sensitive `EngineOptions`, empty-chroot denial, and
  offline remote-URL rejection.
- `font_and_image` — Raw binary TrueType font parsing, OS/2 `fsType` and
  truncation checks, `@font-face` and caller font registration with Unicode PDF
  rendering, plus direct binary raster image decoding (8-bit/16-bit PNG and
  RGB/grayscale JPEG) and `data:image/{png,jpeg};base64,...` URI decoding under
  tight pixel and byte limits.
