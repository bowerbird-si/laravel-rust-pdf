# Layout and styling

Configure paper geometry, CSS `@page` rules, fonts, images, CSS background images, inline SVG, metadata, and bookmarks in `laravel-rust-pdf`.

## Paper sizes and orientation

Set paper geometry per document with `set_paper` (for a named size or `PaperSize`) or `set_paper_rect` (for custom coordinates in PostScript points, where `72 pt = 1 in = 25.4 mm`):

```rust
use laravel_rust_pdf::{Orientation, Pdf};

let mut pdf = Pdf::load_html("<p>Wide table</p>");
pdf.set_paper("a4", Orientation::Landscape);
```

```rust
use laravel_rust_pdf::{Orientation, Pdf};

let mut pdf = Pdf::load_html("<p>Label</p>");
pdf.set_paper_rect([0.0, 0.0, 288.0, 432.0], Orientation::Portrait)?;
```

### Default paper difference between crates

- `laravel-rust-pdf` (`Pdf::new()`, `PdfConfig::default()`) defaults to **A4 portrait** (`595.28 × 841.89 pt`), matching the published `barryvdh/laravel-dompdf` configuration.
- `laravel-rust-pdf-core` (`Document::new()`, `EngineOptions::default()`) defaults to **US Letter portrait** (`612 × 792 pt`). Calling `set_options(..., false)` without merging application defaults also resets the paper size to US Letter.

### Supported named paper sizes

Paper names are matched case-insensitively. Use `named_paper_rect(name)` to inspect a portrait `PaperRect` before rendering; unrecognized names return `None` from `named_paper_rect` and fall back to **US Letter** (`612 × 792 pt`) during resolution.

| Series | Supported names |
| --- | --- |
| ISO 216 A | `4a0`, `2a0`, `a0` through `a10` (`a4` = `595.28 × 841.89 pt`) |
| ISO 216 B | `b0` through `b10` |
| ISO 269 C | `c0` through `c10` |
| ISO 217 RA / SRA | `ra0` through `ra4`, `sra0` through `sra4` |
| North American | `letter` (`8.5x11`: `612 × 792 pt`), `legal` (`8.5x14`: `612 × 1008 pt`), `ledger` (`1224 × 792 pt`), `tabloid` (`11x17`: `792 × 1224 pt`), `executive` (`521.86 × 756 pt`), `folio` (`612 × 936 pt`), `half-letter` and `statement` (`396 × 612 pt`) |
| Envelopes | `commercial #10 envelope` (`684 × 297 pt`), `catalog #10 1/2 envelope` (`648 × 864 pt`) |

### Orientation and custom rectangles

- `Orientation::Portrait` preserves the rectangle axes as defined, even for wide sizes such as `ledger`.
- `Orientation::Landscape` swaps width and height once about the retained lower-left origin `(x1, y1)`. For example, `[12.0, 24.0, 312.0, 424.0]` (width `300`, height `400`) rotates to `[12.0, 24.0, 412.0, 324.0]`.
- `PaperRect::new` and `set_paper_rect` reject non-finite (`NaN`, infinity), zero-width/height, or inverted (`x2 <= x1` or `y2 <= y1`) coordinates with `PdfError::InvalidConfig`.
- Paper precedence is: concrete CSS `@page { size: ... }` first, then explicit `set_paper` / `set_paper_rect`, then configuration defaults. `paper_size()` and `paper_orientation()` return the requested API settings; `effective_paper_rect()` returns the resolved API rectangle before CSS `@page` overrides; `RenderOutput::media_boxes` reports the final MediaBox per rendered page.

## CSS `@page`, margins, and running page numbers

Every page defaults to a `36 pt` (`0.5 in`) margin on all four edges unless overridden by `@page`. You can target all pages (`@page`), the first page (`@page :first`), or alternating pages (`@page :left` and `@page :right`, where 1-based odd pages match `:right` and even pages match `:left`).

As a CSS Paged Media extension, `laravel-rust-pdf` supports six page-margin boxes with string literals, `counter(page)`, and `counter(pages)`:

- `@top-left`, `@top-center`, `@top-right`
- `@bottom-left`, `@bottom-center`, `@bottom-right`

Each margin box accepts `content`, `font-size`, `font-family`, and `color`:

```css
@page {
  size: A4 portrait;
  margin: 56pt 42pt 56pt 42pt;

  @top-right {
    content: "Quarterly Summary";
    font-size: 9pt;
    color: #555555;
  }

  @bottom-center {
    content: "Page " counter(page) " of " counter(pages);
    font-size: 9pt;
    color: #555555;
  }
}

@page :first {
  margin-top: 72pt;
}
```

Page numbers start at `1`, `counter(pages)` resolves after full pagination, and margin boxes sit inside the page margin area without affecting body flow.

## HTML5 and CSS 2.1 rendering profile

The engine parses HTML with `html5ever` (HTML5 recovery rules; disabling HTML5 parsing is rejected with `PdfError::Unsupported`) and lays out paginated documents using CSS 2.1 block, inline, list, and table formatting:

- **Elements:** `h1`–`h6`, `p`, `div`, `span`, `strong`/`b`, `em`/`i`, `u`, `s`/`del`, `code`, `pre` (preserving newlines and indentation), `blockquote`, `hr`, `br`, `ul`/`ol`/`li` (including nested lists and ordered `start`), `table`/`thead`/`tbody`/`tr`/`th`/`td`/`colgroup`/`col`, `img`, `a`, and inline `svg`.
- **Selectors and cascade:** Type, class, ID, descendant, and child selectors, specificity, source order, inheritance, inline `style="..."`, `!important`, `@media` queries (evaluated against `default_media_type`, either `MediaType::Screen` or `MediaType::Print`), `<link rel="stylesheet">`, and `@import` (deduplicated in cascade order).
- **Box model and units:** `margin`, `padding`, `border`, `width`, `height`, colors, backgrounds, `font-family`, `font-size`, `font-weight`, `font-style`, `text-decoration`, `line-height`, `text-align`, `white-space`, `display: none`. Units include `pt`, `px` (converted using `72.0 / dpi`), `in`, `cm`, `mm`, relative font units, and percentages.
- **Tables:** Column widths, `border-collapse`, cell padding and borders, `colspan` and `rowspan` (capped by safety budgets), wrapped cell text, and repeating `<thead>` headers on continuation pages when the header and body content fit.
- **Pagination breaks:** `page-break-before: always` / `break-before: page`, `page-break-after: always` / `break-after: page`, and `page-break-inside: avoid` / `break-inside: avoid`. If a box marked `avoid` is taller than a full page, the engine fragments it rather than creating blank pages indefinitely.
- **Not supported:** Browser JavaScript, HTML forms, CSS Flexbox, CSS Grid, CSS animations/filters, and interactive widgets. `<script>`, `<noscript>`, and `<template>` elements are ignored.

## Typography and custom fonts

### Built-in Base 14 fallback fonts

Without custom fonts registered, the engine maps font families to standard ISO 32000-1 PDF Base 14 Type 1 fonts using WinAnsi (`cp1252`) encoding:

- Families matching `mono`, `courier`, `consolas`, or `menlo` -> `Courier` (plus Bold, Oblique, BoldOblique).
- Families matching `sans`, `helvetica`, `arial`, `inter`, or `system-ui` -> `Helvetica` (plus Bold, Oblique, BoldOblique).
- All other families (including the default `serif`) -> `Times-Roman` (plus Bold, Italic, BoldItalic).

Characters outside WinAnsi (for example `Č`, `Ł`, Cyrillic, Greek, or CJK) require a registered TrueType/OpenType font that covers those code points. Otherwise a `DiagnosticKind::MissingGlyph` diagnostic is recorded.

### Registering TrueType and OpenType fonts

Supply Unicode fonts in any of three ways:

1. **In-memory per document:** Call `pdf.register_font(FontRegistration::new("BrandSans", bytes).with_bold(true))` (or `with_italic(true)`).
2. **Font directories:** Set `PDF_FONT_DIRS` or `EngineOptions::font_dirs` so the engine scans configured directories (bounded by `max_font_dir_entries` and `max_font_dir_bytes`) for `.ttf` / `.otf` faces.
3. **CSS `@font-face`:** Load a font through the configured `ResourceResolver` (subject to the same `chroot` and size limits as images and stylesheets):

```css
@font-face {
  font-family: "BrandSans";
  src: url("fonts/brand-regular.ttf");
}
```

Eligible faces are embedded as PDF Type0 / CIDFontType2 fonts with `/ToUnicode` CMaps so Unicode text stays selectable and searchable. Font embedding fails closed on OS/2 permissions: faces with a missing, truncated, duplicate, or unsupported OS/2 table, or with restricted/bitmap-only `fsType` bits, are rejected with a `DiagnosticKind::Font` diagnostic rather than embedded.

`enable_font_subsetting` (`PDF_FONT_SUBSETTING`) is accepted for configuration compatibility; permitted TrueType fonts are currently embedded in full.

## Images, inline SVG, and links

- **Raster images:** PNG (8-bit and 16-bit, with alpha channels) and JPEG (RGB and grayscale) loaded from `data:` URIs, confined local paths inside `chroot`, or a custom `ResourceResolver`. Intrinsic aspect ratios are preserved unless both `width` and `height` are specified. Missing, denied, or corrupt optional images record a `DiagnosticKind::Resource` diagnostic and fall back to `alt` text or a placeholder.
- **Vector SVG:** Both `<img src="chart.svg">` and inline `<svg width="..." height="..." viewBox="...">` (an extension over PHP) render basic SVG 1.1 groups, paths, rectangles, circles, ellipses, lines, polylines, polygons, transforms, fills, and strokes using PDF vector primitives. `<script>`, `<foreignObject>`, DTD entities, animations, filters, and external references are ignored or rejected. Repeated placements of the same external SVG share one parsed command tree.
- **Links:** Internal `<a href="#section-id">` links emit PDF page destinations targeting the element's laid-out page and coordinates (unresolved fragments stay inert). External `http://`, `https://`, and email links emit PDF URI link annotations without fetching the target URL. `javascript:` links and `/Launch` actions are never emitted.

### Background images

Use one `url(...)` layer on a box. A banner can combine a local PNG, a fallback color, and a centered image:

```html
<div style="height: 80pt; background: #e8eff5 url(banner.png) no-repeat center / cover">
  Header
</div>
```

Set individual longhand properties when you want to override just one value. A valid `background` shorthand resets every omitted property to its default.

| Property | Supported values | Default |
| --- | --- | --- |
| `background-image` | `url(...)` (quoted or unquoted PNG, JPEG, SVG, or `data:` URI) or `none` | `none` |
| `background-color` | CSS color or `transparent` (painted behind the image as a fallback) | `transparent` |
| `background-repeat` | `repeat`, `repeat-x`, `repeat-y`, `no-repeat` | `repeat` |
| `background-position` | 1–2 keywords (`left`, `center`, `right`, `top`, `bottom`), lengths, or percentages (single value centers vertically; percentages apply to remaining space after sizing) | `0% 0%` |
| `background-size` | `cover`, `contain`, or 1–2 non-negative lengths, percentages, or `auto` (one explicit dimension preserves intrinsic aspect ratio) | `auto auto` |
| `background` | Shorthand combining color, image, repeat, position, and optional `/ size`; valid shorthand resets omitted properties to defaults | All defaults above |

- **Paint order and fragmentation:** Fallback `background-color` paints first, then the background image clipped to the box, then box borders, then foreground content on top (block borders paint before foreground content across both single-page and paginated blocks). Paginated blocks position backgrounds per fragment; inline backgrounds follow text-run boxes; sized empty blocks (including an empty sized `<body>`) still paint their background.
- **Shared resources and SVG clipping:** Repeated tiles and matching `<img>` references against the same base share one resolver call and one embedded PDF XObject (or parsed SVG command tree). SVG background tiles clip to both the outer box and each tile viewport, ignoring external `<image>` links inside the SVG.
- **Relative URLs:** Resolved against the winning stylesheet's base for linked or imported CSS, and against the document base for inline `<style>` or `style=""`.
- **Unsupported CSS:** Multiple comma-separated layers, CSS gradients (`linear-gradient(...)`, `radial-gradient(...)`), `background-attachment`, `background-clip`, and `background-origin` are not supported. Unsupported declarations are ignored without overriding earlier supported declarations.

PNG, JPEG, SVG, and `data:` URIs use the same resolver, cache, and resource budgets as `<img>`. See [CSS background-image and tile limits](security.md#css-background-image-and-tile-limits) for blocked assets, warning escalation, and tile-grid caps.

## PDF metadata and heading bookmarks

### Document Info dictionary

`DocumentInfo` supports six standard text fields (matched case-insensitively): `Title`, `Author`, `Subject`, `Keywords`, `Creator`, and `Producer` (defaults to `"laravel-rust-pdf"`). Unknown keys return `PdfError::InvalidConfig`.

During `render()`, HTML `<title>` and `<meta name="author|description|keywords">` tags populate `Title`, `Author`, `Subject`, and `Keywords`, overriding values set with `add_info` **before** `render()`. Calling `add_info` or `add_info_map` **after** `render()` overrides HTML-derived metadata for serialization without re-running layout:

```rust
use laravel_rust_pdf::Pdf;

let mut pdf = Pdf::load_html("<head><title>Draft</title></head><body><p>Body</p></body>");
pdf.render()?;
pdf.add_info("Title", "Final Release")?;
let bytes = pdf.output()?;
```

### Opt-in heading outlines (bookmarks)

Set `pdf.set_outline(true)` (or `PDF_ENABLE_OUTLINE=true`) to generate a nested PDF outline tree from nonempty `h1`–`h6` headings in document order. Each entry links to the heading's exact rendered page and coordinates, even when the heading has no `id` attribute.

## Output compression and render caching

`Document` and `Pdf` cache laid-out pages and serialized PDF bytes:

- Calling `output()` twice without changing inputs returns cached bytes without re-parsing or re-laying out the document.
- Calling `output_with_options(OutputOptions::with_compression(false))` serializes uncompressed PDF content streams (useful for inspecting raw PDF operators in tests) without re-running layout.
- Calling `render_output(OutputOptions::default())` returns `RenderOutput { bytes, page_count, media_boxes, diagnostics }`.
- Changing the HTML source, paper size, base context, resolver, fonts, outline flag, warnings flag, or any engine option automatically invalidates the cache.
