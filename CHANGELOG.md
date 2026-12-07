# Changelog

All notable changes to this package. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow the package standards'
versioning rules: while the version is `0.x`, a minor release may break, a patch never does.

## [Unreleased]

### Added

- Paint CSS background images in PDF output with repeat, position, and size controls. Background URLs share the image resolver and resource limits with `<img>`.

## [0.1.0] - 2026-12-06

### Added

- Framework-free HTML and CSS rendering to PDF 1.7, with a Laravel adapter for views, storage and HTTP responses.
- Parser, drawing and output quotas, handle-confined resource reads and budgeted font and image loading.
- Deterministic PDF extraction tests for embedded Unicode fonts, styled callouts and heading bookmarks.
- implement independent pure-Rust HTML-to-PDF engine and Laravel adapter

### Fixed

- Resolve imports and font URLs relative to their stylesheets and preserve author stylesheet order.
- Report invalid adapter configuration and use safe ASCII response filenames.
- reject ::ffff:0:0/96 IPv4-mapped IPv6 and canonicalize memory stylesheet identity
- harden SVG/HTML/layout/CSS budgets, IP validation, memory path normalization and OS/2 fail-closed check
- enforce parser/render budgets, handle-confined chroot, stylesheet resolution and parity accuracy
