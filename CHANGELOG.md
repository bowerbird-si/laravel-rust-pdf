# Changelog

All notable changes to this package. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow the package standards'
versioning rules: while the version is `0.x`, a minor release may break, a patch never does.

## [Unreleased]

## [0.6.1] - 2026-12-30

### Fixed

- limit XML namespace declarations

## [0.6.0] - 2026-12-27

Requires `laravel-rust` 0.7 (was 0.5).

### Changed

- **Breaking:** requires `laravel-rust` 0.7 (was 0.5).

### Migration from 0.5
Update your dependencies in `Cargo.toml`.
Before:

```toml
[dependencies]
laravel-rust = "0.5"
laravel-rust-pdf = "0.5"
```

After:

```toml
[dependencies]
laravel-rust = "0.7"
laravel-rust-pdf = "0.6"
```

If you use only `laravel-rust-pdf-core`, update it to `"0.6"`. The core crate remains independent of Laravel.

## [0.5.0] - 2026-12-23

Requires `laravel-rust` 0.5 (was 0.4).

### Changed

- **Breaking:** requires `laravel-rust` 0.5 (was 0.4).

### Added

- A Discord community badge, a "Questions and help" contact in the issue chooser and `SUPPORT.md`.

### Fixed

- The install commands and requirement lines in the README and the guides name the current versions.

### Migration from 0.4

Update your dependencies in `Cargo.toml`.

Before:

```toml
[dependencies]
laravel-rust = "0.4"
laravel-rust-pdf = "0.4"
```

After:

```toml
[dependencies]
laravel-rust = "0.5"
laravel-rust-pdf = "0.5"
```

If you use only `laravel-rust-pdf-core`, update it to `"0.5"`. The core crate remains independent of Laravel.

## [0.4.0] - 2026-12-17

Requires `laravel-rust` 0.4 (was 0.3).

### Changed

- **Breaking:** requires `laravel-rust` 0.4 (was 0.3).

### Migration from 0.3

Update your dependencies in `Cargo.toml`.

Before:

```toml
[dependencies]
laravel-rust = "0.3"
laravel-rust-pdf = "0.3"
```

After:

```toml
[dependencies]
laravel-rust = "0.4"
laravel-rust-pdf = "0.4"
```

If you use only `laravel-rust-pdf-core`, update it to `"0.4"`. The core crate remains independent of Laravel.

## [0.3.0] - 2026-12-11

Requires `laravel-rust` 0.3 (was 0.2).

### Changed

- **Breaking:** requires `laravel-rust` 0.3 (was 0.2).

### Fixed

- Update the locked `serde_json` version for RUSTSEC-2026-0649 and RUSTSEC-2026-0650.

### Migration from 0.2

Before:

```toml
[dependencies]
laravel-rust = "0.2"
laravel-rust-pdf = "0.2"
```

After:

```toml
[dependencies]
laravel-rust = "0.3"
laravel-rust-pdf = "0.3"
```

If you depend directly on the framework-free core, update `laravel-rust-pdf-core` to `0.3`.

## [0.2.0] - 2026-12-07

### Added

- Paint CSS `background-image: url(...)` and `background` shorthand URLs in PDF output with `background-repeat`, `background-position`, and `background-size` controls. Background URLs share the `<img>` `ResourceResolver`, allowlist, and resource budgets.

### Fixed

- Validate composed SVG transform matrices and `f32`-converted path operands before PDF emission so overflowing coordinates cannot emit non-finite PDF numbers.
- Paint block borders before foreground content across single-page and paginated blocks, and handle CSS escapes and bad-string newlines consistently across stylesheet and inline parsers.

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
