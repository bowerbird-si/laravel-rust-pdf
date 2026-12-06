# Threat model: laravel-rust-pdf

This document identifies the security boundaries, trust assumptions, threats, and
mitigations for `laravel-rust-pdf-core` and `laravel-rust-pdf`.

## Assets and trust boundaries

- **Untrusted or semi-trusted inputs:** HTML strings, inline and external CSS,
  SVG markup, raster image bytes (`PNG`, `JPEG`, `data:` URIs), TrueType fonts,
  and response filenames passed to `download()` / `stream()`.
- **Trusted application configuration:** `PdfConfig`, `EngineOptions::chroot`,
  `EngineOptions::allowed_remote_hosts`, `ResourceLimits`, and Laravel view
  template names. Templates must come from application code, never from untrusted
  user input.
- **Protected host resources:** Local filesystem outside `chroot`, internal
  network endpoints (loopback, RFC 1918 private networks, link-local / cloud
  metadata addresses), host CPU and RAM, and HTTP response headers.

## Threats and mitigations

### 1. Local file disclosure via `chroot` escape or symlink traversal

- **Threat:** Malicious `<img src>`, `<link rel="stylesheet">`, `@import`,
  `@font-face`, or `loadFile()` references using `..` segments, sibling directory
  prefix collisions (`/srv/app-secret` vs `/srv/app`), `file://` URIs, or
  symlinks pointing outside the configured root could read sensitive host files.
- **Mitigation:**
  - Local reads are denied completely when `options.chroot` is empty.
  - `verify_confined_path` resolves the candidate and every configured root via
    `std::fs::canonicalize` before deciding membership, compares normalized path
    components rather than string prefixes, and rejects directories and
    non-regular files.
  - Unsupported URI schemes (anything outside `data:`, `file:`, and explicitly
    permitted `http:`/`https:`) are rejected.
  - Output paths passed to `save()` remain separate from HTML resource resolution.

### 2. Server-Side Request Forgery (SSRF) via `enable_remote` (`isRemoteEnabled`)

- **Threat:** Turning on remote fetching could allow attacker-controlled HTML to
  probe loopback (`127.0.0.1`, `::1`), private RFC 1918/ULA ranges, CGNAT
  (`100.64.0.0/10`), or cloud metadata endpoints (`169.254.169.254`), or to leak
  ambient credentials over arbitrary ports.
- **Mitigation:**
  - `enable_remote` defaults to `false`; modifying `HttpContext` (`setHttpContext`)
    never enables remote loading.
  - Remote loading requires both `enable_remote == true` AND a non-empty
    `allowed_remote_hosts` exact-host allowlist.
  - `validate_remote_url` restricts schemes to `http`/`https`, ports to `80`/`443`,
    rejects embedded URL credentials, and rejects literal or DNS-resolved non-public
    IPv4/IPv6 addresses (loopback, private, link-local, CGNAT, multicast, reserved).
  - Redirects default to `0` (`HttpContext::max_redirects`) and the default
    `LocalResourceResolver` performs no outbound network I/O.

### 3. Denial of Service via decompression bombs, deep nesting, or infinite pagination

- **Threat:** Crafted HTML, deeply nested DOM/SVG trees, large `data:` URIs,
  compressed PNG decompression bombs, recursive `@import` loops, or oversized
  unbreakable blocks could exhaust memory, stack space, or CPU time.
- **Mitigation:**
  - Explicit budgets in `ResourceLimits` (16 MiB HTML, 128 DOM nesting levels,
    10,000 pages, 8 MiB per compressed asset, 64 MiB aggregate decoded RGBA image
    memory, 128 asset requests per document) are enforced *before* allocating or
    decoding and return `PdfError::LimitExceeded`.
  - Image dimensions are inspected from headers and charged to aggregate decoded
    memory before pixel decoding begins.
  - `@import` loading deduplicates visited URLs and counts against the request budget.
  - `break-inside: avoid` and repeating table headers check fresh-page fit before
    advancing pages so oversized blocks fragment instead of looping.
  - Both crates enforce `#![forbid(unsafe_code)]`, eliminating memory-safety bugs
    in first-party code.

### 4. HTTP header injection via `Content-Disposition` filenames

- **Threat:** Unvalidated filenames containing CR/LF (`\r`, `\n`), NUL, path
  separators (`/`, `\`), or unescaped quotes could split HTTP headers or write
  outside intended client download folders.
- **Mitigation:**
  - `validate_filename` rejects empty strings, `.`, `..`, `/`, `\`, and all ASCII
    control characters (`char::is_control`), returning `PdfError::InvalidFilename`.
  - `content_disposition` builds a transliterated ASCII fallback (stripping `%`
    and escaping `"` and `\`) and appends an RFC 8187 percent-encoded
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
