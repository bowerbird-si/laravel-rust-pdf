# HTML to PDF for Laravel for Rust

## 1. Scope and evidence

This is the Session 2 contract for an independent implementation of the published behaviour of
`barryvdh/laravel-dompdf` v3.1.2. The first release targets paginated application reports and wiki
exports: headings, paragraphs, callouts, code, images, lists, and multi-page tables. Compatibility
means matching observed document and HTTP behaviour, not matching compressed bytes, object order,
font metrics, exact line wrapping, or every browser feature. A fixture records what happened in PHP,
not necessarily what the Rust port should do.

Read this specification, the synthetic cases and generated JSON, the upstream's published user
documentation, and the public standards. Do not read the upstream source or tests, or any of the PHP
oracle's installed dependencies. Do not copy upstream renderer logic, fonts, or lookup data. Use
[HTML5](https://www.w3.org/TR/2014/REC-html5-20141028/), [CSS 2.1](https://www.w3.org/TR/CSS21/),
[CSS Paged Media Level 3](https://www.w3.org/TR/css-page-3/),
[CSS Fragmentation Level 3](https://www.w3.org/TR/css-break-3/),
[SVG 1.1](https://www.w3.org/TR/SVG11/), and
[ISO 32000-1 (PDF 1.7)](https://pdfa.org/resource/iso-32000-1/). Paper sizes use ISO 216
for A and B, historical ISO 269 for C, and ISO 217 for RA and SRA. Use
[RFC 6266](https://www.rfc-editor.org/rfc/rfc6266) and
[RFC 8187](https://www.rfc-editor.org/rfc/rfc8187) for response filenames.

## 2. Workspace and document lifecycle

- `crates/core` publishes `laravel-rust-pdf-core`. It owns document options, parsing, layout,
  pagination, fonts, PDF writing, metadata, and policy-checked resource resolution. It accepts a
  string or byte source with an explicit base and a resource provider. It yields PDF bytes and
  structured diagnostics, or a typed error. It does not depend on Laravel, Blade, HTTP responses,
  or an application filesystem. There is no PHP subprocess or native rendering dependency.
- `crates/laravel-rust-pdf` publishes `laravel-rust-pdf`. It depends on the core and owns Laravel
  registration, configuration, file and disk I/O, view rendering, the HTTP response, and supplying
  the resolver. The framework-free crate remains independently usable. The adapter exposes the
  recognisable PHP abilities with Rust names and normal typed inputs and errors.

Resolving the facade or starting a document creates an independent document every time. Configuration
and provided services can be shared, but content, base overrides, warnings and render state cannot.
PHP binds the options, the engine and the wrapper separately, and allows publishing its config file
(except on Lumen). Rust uses native service registration and documented app defaults, not PHP
container keys or a vendor-publish command.

Load operations replace the source. Explicit `render` lays out the source and generates the document.
`output`, `save`, `download` and `stream` render on demand. A caller can reuse the output without
re-parsing. Set paper, resource policy, options and metadata before rendering. In Rust, a changed
input or render-affecting option invalidates cached output. Do not carry layout or resources from a
previous source. No source loaded is a typed error. Empty but loaded HTML produces a valid blank
page. I/O, view rendering, configuration, resource-policy violations on the top-level source, and
quota failures are distinguishable errors. Use a typed warning list for recoverable resource and
layout problems. With warnings enabled, such warnings turn a render into a failure, as in PHP.
With warnings disabled they do not prevent output. Warnings are scoped to one render.

## 3. Loading, resolution and options

- `loadHTML` accepts HTML text and PHP also accepts an optional input encoding. Rust's text path
  accepts UTF-8. If offering byte input with an encoding, decode explicitly before parsing and
  reject unsupported encodings. With `convert_entities` enabled, PHP substitutes its named euro
  and pound entities in raw HTML and view output. This is not a request to HTML-escape the whole
  document. Normal entities and numeric references decode under HTML5. The corresponding pound
  and euro glyphs must extract in either mode.
- `loadFile` reads a local HTML file, or HTTP(S) HTML only with effective remote permission. Local
  `.html` and `.htm` are accepted in PHP. Use the resolved location as the base for relative
  resources unless an explicit base is supplied. In the pinned PHP combination a fresh Laravel
  wrapper's configured public base path leaves the protocol unset and a plain file load fails.
  The explicit `file://` protocol succeeds. Rust intentionally accepts a plain confined local path.
  Missing, non-readable, disallowed, and unsupported sources produce an error.
- `loadView` renders a trusted Laravel view by name first. Named data overrides the same key
  in merge data. Supply the HTML result to the same loader as raw HTML. Report a view error before
  attempting to render a PDF. Do not compile a template obtained from untrusted input.
- `setBaseHost`, `setBasePath` and `setProtocol` specify the host, path and scheme for resolving
  relative references, not permissions. Provide getters or a typed base value. The default local
  asset base is the canonical app public directory. Resolve references relative to the document
  or stylesheet that owns them, following HTML URL rules for an explicit base URL. Explicit URLs
  still go through policy checks. `setHttpContext` in PHP accepts a stream context or an options
  map. The native equivalent takes a typed remote-fetch context, such as a timeout, without exposing
  PHP stream resources, insecure TLS settings, ambient credentials, or unrestricted transport.
  Changing the HTTP context alone must never enable remote loading.
- `setOption` merges named overrides into current options. `setOptions` replaces them using engine
  defaults unless the optional merge flag is true, in which case app-configured options form the
  base and caller keys win. PHP replacement without merge resets the default paper from the
  Laravel A4 default to the engine's Letter default. Do not merge prior per-document overrides.
  Accept the documented snake-case option keys or native typed equivalents. PHP also understands
  option aliases, including `isRemoteEnabled` and `enable_remote` for the same boolean. A Rust
  unknown or unsupported option is an explicit error or documented unsupported config value,
  never a silent security downgrade.

### Published configuration

These are the wrapper's published defaults. PHP accepts the legacy `dompdf.defines` dictionary
instead of the options dictionary when nonempty, normalising the old `DOMPDF_` keys. The Rust
configuration has typed settings instead of that compatibility dictionary.

| Public key | PHP default and effect |
| --- | --- |
| `show_warnings` | `false`. Set per document with `setWarnings`. |
| `public_path` | Null. Use the canonical app `public` directory. PHP fails to resolve the service if this directory cannot be resolved. |
| `convert_entities` | `true`. Raw HTML and view output compatibility, as above. |
| `disk` | Not published. When explicitly configured, it is the storage default for `save`. |
| `options.font_dir`, `options.font_cache` | App storage `fonts` directory. Font registration and metrics cache. |
| `options.temp_dir` | System temp directory. The Rust core needs no on-disk PDF scratch file. |
| `options.chroot` | Canonical app root. A configured root or root list limits local reads. |
| `options.allowed_protocols` | Data, file, HTTP and HTTPS listed. HTTP(S) additionally needs remote opt-in. The Rust port does not expose arbitrary protocol handlers. |
| `options.artifactPathValidation` | Null in the published file. Engine-level path-validation hooks are not a Rust compatibility API. |
| `options.log_output_file` | Null. The Rust port returns diagnostics instead of writing a log artifact. |
| `options.enable_font_subsetting` | `false` in the wrapper. Keep this default where full embedding is permitted, and never embed against font permissions. |
| `options.pdf_backend` | `CPDF` in PHP. Rust has one native PDF backend and does not load PHP backends. |
| `options.default_media_type` | `screen`. Evaluate matching media rules and allow setting `print`. |
| `options.default_paper_size`, `options.default_paper_orientation` | `a4`, `portrait`. |
| `options.default_font` | `serif`. |
| `options.dpi` | 96. A CSS pixel occupies 0.75 pt by default. Physical units do not change with this option. |
| `options.enable_php`, `options.enable_javascript` | `false`, `true` in PHP. The Rust renderer never executes embedded PHP and never emits PDF JavaScript. |
| `options.enable_remote`, `options.allowed_remote_hosts` | `false`, null. Null means no explicit PHP host restriction when remote loading is enabled. Rust requires a nonempty allowlist for its HTTP fetcher. |
| `options.font_height_ratio` | 1.1 in PHP. A compatibility hint for normal line height, not an instruction to copy font metrics. |
| `options.enable_html5_parser` | `true`. Rust always uses HTML5 parsing. |

No arbitrary backend, embedded scripting, runtime engine introspection, or aliases for historical
PHP spellings in v0.1. PHP exposes `getDomPDF` and forwards public engine calls. Besides paper,
base, HTTP context and option setters/getters, these include replacing/reading the parsed DOM,
layout tree, stylesheet, canvas and font metrics, passing callbacks at render events, controlling
initial PDF viewer display, querying quirks mode, loading a DOM directly, and emitting the parsed
HTML. Those are observable PHP escape hatches, not part of the v0.1 Rust API. PHP also has legacy
caching and deprecated aliases, and can request PDF/A mode. Rust is ordinary PDF 1.7 only and
does not claim PDF/A conformance.

## 4. Page and document configuration

`setPaper` accepts a case-insensitive name or a rectangle in points and an orientation. The named
rectangle starts at the origin. In `portrait`, preserve the supplied axes, even when the size is
naturally wide (Ledger). In `landscape`, swap width and height once. For a custom rectangle
`[x1, y1, x2, y2]`, width and height are the differences between upper and lower coordinates,
and the lower coordinates are the retained origin. Reject non-finite, zero or inverted dimensions
and unsupported orientation values. PHP swaps the two upper coordinates for a non-zero-origin
landscape rectangle. Rust rotates the dimensions about the retained origin instead. Named sizes
unknown to PHP fall back to Letter. Hook the port's supported names to the same fallback, except
for the explicit Statement alias below. A CSS `@page size` that supplies a concrete size overrides
the API dimensions and their orientation. Without a CSS size, use explicit API paper first, then
the config defaults. Paper getters distinguish requested settings from effective page geometry.

### Standard paper in PostScript points

The following numbers were calculated from millimetres using 72 points per inch and 25.4 mm
per inch, rounded to 0.01 pt for display. This is a standards reference, not a copied engine table.
The fixture is the authority for measured PHP MediaBoxes where legacy rounding differs.

| Index | A width × height | B width × height | C width × height |
| --- | ---: | ---: | ---: |
| 0 | 2383.94 × 3370.39 | 2834.65 × 4008.19 | 2599.37 × 3676.54 |
| 1 | 1683.78 × 2383.94 | 2004.09 × 2834.65 | 1836.85 × 2599.37 |
| 2 | 1190.55 × 1683.78 | 1417.32 × 2004.09 | 1298.27 × 1836.85 |
| 3 | 841.89 × 1190.55 | 1000.63 × 1417.32 | 918.43 × 1298.27 |
| 4 | 595.28 × 841.89 | 708.66 × 1000.63 | 649.13 × 918.43 |
| 5 | 419.53 × 595.28 | 498.90 × 708.66 | 459.21 × 649.13 |
| 6 | 297.64 × 419.53 | 354.33 × 498.90 | 323.15 × 459.21 |
| 7 | 209.76 × 297.64 | 249.45 × 354.33 | 229.61 × 323.15 |
| 8 | 147.40 × 209.76 | 175.75 × 249.45 | 161.57 × 229.61 |
| 9 | 104.88 × 147.40 | 124.72 × 175.75 | 113.39 × 161.57 |
| 10 | 73.70 × 104.88 | 87.87 × 124.72 | 79.37 × 113.39 |

| North American name | Width × height in pt |
| --- | ---: |
| Letter (`8.5x11`) | 612 × 792 |
| Legal (`8.5x14`) | 612 × 1008 |
| Ledger | 1224 × 792 |
| Tabloid (`11x17`) | 792 × 1224 |
| Executive (observed PHP compatibility size) | 521.86 × 756 |
| Folio | 612 × 936 |
| Statement (`half-letter`) | 396 × 612 |

PHP only recognises the `half-letter` spelling for the last size. Rust intentionally also accepts
`statement`. The paper fixtures additionally probe `4a0`, `2a0`, `ra0`–`ra4`, `sra0`–`sra4`,
`commercial #10 envelope` and `catalog #10 1/2 envelope`. Use the standard inch or millimetre
measurements and measured MediaBoxes for compatibility with those names.

`addInfo` accepts text fields Title, Author, Subject, Keywords, Creator and Producer. A subsequent
explicit value for the same field replaces the previous one. On render, the first HTML title and
the HTML author, keywords and description metadata supply Title, Author, Keywords and Subject
respectively. These HTML values take precedence over calls made before render in PHP. An explicit
update after render can override them for serialization. Preserve UTF-8 field text through the
standard PDF string encoding. The Rust producer identifies this renderer unless the caller overrides it. No
caller secrets, job IDs or paths are inserted automatically. Do not compare automatically generated
timestamps, IDs or absent/default metadata to PHP. Byte output is PDF 1.7 with content streams
compressed by default; disabling compression changes packaging, not what the document says.

`setEncryption` in PHP renders first and can apply a user password, an optional owner password and
permissions with the default PHP backend. Other PHP backends can reject it. **Planned divergence**:
not available in v0.1. A request to encrypt must return unsupported, never return an unencrypted
document as though encryption succeeded.

## 5. Output and Laravel responses

`output` returns the complete PDF as bytes, not base64 or text. `save` writes those bytes to a
local path or the application's storage adapter. An explicit nonempty disk wins, then the
configured disk, then the local filesystem. A disk path is relative to that disk. The port reports
I/O failures explicitly. This output path is supplied by the app, not by HTML resources.

`download` returns status 200, `Content-Type: application/pdf`, attachment disposition, and a
Content-Length equal to the exact body length. `stream` returns status 200 with the same PDF body
and content type, inline disposition, and no explicitly set Content-Length from the adapter. Both
default to `document.pdf`. The browser still decides whether it can display a PDF.

Generate a safe ASCII filename parameter and add the RFC 8187 UTF-8 parameter if the strings
differ. The wrapper transliterates accents for the fallback, removes percent signs from it, leaves
a bare token where legal, and quotes and escapes it when needed. Percent-encode UTF-8 bytes for the
extended parameter, including a literal percent sign. Match observed header semantics, not
inconsequential header-name casing. Reject slash and backslash. Reject control characters (including
CR, LF and NUL) and names that are empty or dot path components in the port. PHP can instead encode
control characters in the extended parameter. Do not use untrusted text as a full header or
filesystem path.

## 6. Rendering profile

### Flow, cascade and pagination

Use HTML5 parsing, including well-defined recovery for incomplete markup. Discard scripts,
active content, and unsupported tags without discarding ordinary descendants. Do not attempt
browser JavaScript, forms, flexbox, grid, or interactive layout. Start with independent user-agent
defaults for readable block and inline layout. Support type, class, ID, descendant and child
selectors, specificity, source order, inheritance, inline declarations, `!important`, and
applicable media rules. Ignore unknown or invalid CSS declarations. Stylesheets loaded as assets
are subject to the same policy as any other resource.

Support the CSS 2.1 content, padding, border and margin areas, block and inline flow, width, height,
vertical spacing, colors, backgrounds, font family, size, weight, style, text decoration, line
height, alignment and white-space. Layout units include points, CSS pixels, inches, centimetres,
millimetres, relative font units and percentages resolved against the relevant containing box.
Respect `display:none` and ordinary HTML whitespace collapsing, including line wrapping and explicit
line breaks.

Render `h1`–`h6`, paragraphs, bold and italic text, underline, strikethrough, monospace
`code`, preformatted blocks, spans, blockquotes, horizontal rules, and ordinary divisions with
CSS for styled callouts. Preserve newlines and indentation in `pre`. Render ordered and unordered
lists with indentation and appropriate markers, including ordered starts and nested lists. Render
table column widths, intrinsic cell width, table headers, bodies, rows, header and body cells,
cell padding, borders, border collapse, row and column spans, and repeated header rows on each
page with continuation rows. Cells wrap text inside their columns. Keep normal rows together.
Repeat the header only when there is room for the header and content. For a row too tall for one
page, permit progress by fragmenting content or return an explicit layout error. Never loop while
trying a different page.

Paginate along flowing content. Measure the available page area inside `@page` margins. Support
`size`, uniform/per-edge margins and page-side/first-page margin overrides. Forced
`page-break-before` and `page-break-after` start content on the next page. Treat the modern
`break-before: page` and `break-after: page` as equivalent. Honour `break-inside: avoid` and
`page-break-inside: avoid` when the whole box can fit on a fresh page. For an oversized box,
resume fragmentation rather than producing empty pages indefinitely. Adjacent forced breaks at
the same boundary do not require two blank pages. The `@page` page-margin content with
`counter(page)` and `counter(pages)` is a port extension: numbers start at one, the total is known
after pagination, and margin content does not participate in body layout. The PHP oracle does not
render the page-counter example.

### Text, images, links and navigation

Handle UTF-8 and Unicode-to-glyph mapping. Embed eligible caller-supplied TrueType or OpenType
fonts, select variant faces for weight/style, and provide Unicode maps so text stays selectable
and extractable. Use standards-based PDF Base 14 Type1 fallbacks (serif, sans serif and monospace
families) for text in their encodings. Do not invent a glyph when a character is absent. Choose a
licensed or caller-supplied Unicode fallback when available and otherwise expose a missing-glyph
warning. Do not bundle PHP dependencies' font files or metrics. Exact typography, complex-script
shaping, and font lookup beyond the supplied/registered faces are not implied by the UTF-8 sample.

Load PNG and JPEG, permitted data URIs, and local confined assets. Honour dimensions, alpha when
present, and intrinsic aspect ratio unless both dimensions are explicit. An unsupported, denied,
or undecodable optional asset adds a diagnostic and uses the available alternative text or a
placeholder. Basic SVG includes viewport/viewBox, groups, paths, simple shapes, transforms, fills
and strokes, for an SVG image or an inline SVG element. No script, entities, external references,
foreign objects, animation, or filter effects. Inline SVG is an extension where PHP does not
paint a bare inline element. Prefer PDF vector primitives for basic vector shapes.

Internal HTML fragment links target the element's page and position using PDF destinations. An
unresolved fragment remains inert. An allowed external URI is a link annotation, never a request
made by the renderer. Do not emit launch actions or script URLs. Annotate wrapped links on each
painted line. Create PDF outline entries from nonempty headings in document order, nested by heading
level beneath the nearest preceding higher-level heading. Use the heading's final page position,
including when it lacks an explicit anchor. This outline is an opt-in port extension and does not
claim PHP parity.

## 7. Resource boundaries

Local reads are restricted to configured directory roots. Match the root by path components,
then resolve the remaining path under a directory handle so traversal and symlinks cannot escape
during the open. Verify regular-file type and size from the opened handle. Paths outside the roots, directories used as files, and unsupported schemes fail.
Content cannot expand the allowlist. Use the same policy for HTML, CSS and imports, images and
fonts, and keep output paths separate. Do not consult bundled vendor paths as implicit extra roots
in Rust. Empty roots deny all local reads.

The built-in resolver never fetches HTTP(S). A custom resolver may fetch only when the app enables
it and provides a nonempty list of allowed hosts. Validate scheme, host, port and resolved public
addresses, then bind connections to the checked addresses. Reapply restrictions to each allowed
redirect and disable redirects by default. DNS resolution failure denies the URL. Local, private, loopback and link-local
addresses are not remote asset destinations. Bound fetch duration, hops and byte count. Browser
link emission is not resource fetching. Data URIs do not need remote permission, but must pass
the same type and size limits as other embedded assets. Never run content, load local files through
a different scheme, or give renderers application authentication context.

Expose typed limits with conservative defaults: 16 MiB source HTML, 128 nested elements, 10,000
pages, 8 MiB per compressed image or fetched asset, 64 MiB total decoded image memory, and 128
asset requests per document. Cap HTML arena nodes, attributes per element and their combined payload.
Bound total CSS rules, nested blocks and imports. Bound SVG input, XML nodes and depth, dimensions
and path operations. Limit spans to 128, table columns to 1,024 and table cells to 100,000. Limit drawing
operations and enforce separate 64 MiB ceilings for aggregate raw page streams and final PDF bytes.
Enforce budgets during construction or before decoding, as appropriate. A quota error is
explicit and never returns a truncated PDF as success.

## 8. Conformance contract

`conformance/cases/<group>.json` has a `cases` array. Each case has a globally unique string
`id`, a parity matrix `ability`, `op`, and an `input` object. Operations are grouped by scope:

| Operations | Input beyond the common document fields | Observed result |
| --- | --- | --- |
| `config`, `fresh` | None | Published config and actual remote flag, or instance independence and orientation. |
| `base`, `options` | Base fields and timeout, or option changes | Effective base/settings or effective DPI, font and paper defaults. |
| `render`, `load_file`, `load_view` | HTML, or view template/data/merge data | PDF facts. The file case opts into local protocol explicitly. |
| `load_file_default_protocol`, `denied_file`, `denied_remote` | Standard synthetic input | `allowed` boolean. The latter cases exercise confinement/permission, not a real network fetch. |
| `save` | Local, explicit disk or default disk | `chainable` boolean and facts from the saved file. |
| `warnings` | `show` boolean and HTML | `warning_error`; PDF facts on success. |
| `download`, `stream` | Optional `filename` | Response facts and PDF facts, or `rejected` for a rejected filename. |

Common document fields include HTML, a `paper` name or rectangle, optional `orientation`,
`options`, `replace_options`, `merge_defaults`, `info`, `assets` (synthetic named base64 inputs),
and output options. Probe fields ask the reader for a specific observation, not for changes to
the rendered document.

`conformance/fixtures/manifest.json` contains `format_version` (currently 1), generator, PHP
version, exact installed packages, group filenames and the case count. Each group fixture
contains `group` and `cases`. Cases repeat the input record and add a `php` object.
A `php.pdf` object has header validity, PDF version, page count, and `media_boxes_pt` in page
order. A box is four numbers in PDF lower-left and upper-right order, rounded for inspection.
If requested, `info` contains the six named fields, with null for absence.
`text_pages` maps each text probe to the one-based pages containing it in extracted text
with whitespace runs reduced to one space. An empty array records absence.
`first_position_pt` contains the left and top of the selected word in a top-down page coordinate
system. `image_count` counts raster images as seen by the PDF reader, not SVG primitives.
`annotation_urls` lists URI annotations, not internal destinations. `rgb_present` tests whether
the requested RGB colour occurs on the first rendered page, and `embedded_font_with_unicode`
reports whether a font is embedded with an explicit Unicode map.
`response` contains status, content type, disposition and either null for absent length
or a length-to-body agreement boolean. Path-like defaults are labelled with synthetic
`<app>`, `<storage>` and `<system-temp>` placeholders.

Compare MediaBoxes within 0.02 pt for standards-based sizes and use the explicit legacy
measurements where needed. Compare text by probes and page index for documented page breaks
and repeated headers. For a margin probe, test the left inset and expected line area, allowing
font ascender differences instead of requiring an identical glyph box. A text probe does not
prove font embedding, painted images, styling, internal annotations, or bookmarks. Add
Rust-side PDF reader and layout tests for those, and tests for the port-only security limits
and extensions. Preserve surprising PHP results as reference facts and test port differences
explicitly. Do not mark a matrix row covered while it has only an oracle fixture and no Rust
assertion. Review and record intended divergences when implemented.

## Provenance / Session Log

| Date | Role | Work |
| --- | --- | --- |
| 2026-12-06 | Session 1, Spec Writer | Observed `barryvdh/laravel-dompdf v3.1.2` (`ee3b72b19ccdf57d0243116ecb2b90261344dedc`), `dompdf/dompdf v3.1.6`, `dompdf/php-font-lib 1.0.2` and `dompdf/php-svg-lib 1.0.2` in the pinned oracle environment. Wrote the prose contract and synthetic fixtures, not the Rust renderer. Composer locks all dependency revisions. |
| 2026-12-06 | Session 2, Implementer | Implemented `laravel-rust-pdf-core` and `laravel-rust-pdf` in pure Rust exclusively from `design/SPEC.md`, `parity.toml`, `conformance/cases/`, `conformance/fixtures/`, and public standards (ISO 32000-1 PDF 1.7, W3C HTML5, CSS 2.1, CSS Paged Media Level 3, SVG 1.1, ISO 216/269/217, RFC 6266, RFC 8187), without reading or inspecting upstream PHP source, upstream tests, or `conformance/php/` vendor packages. Verified all 110 conformance fixtures plus security and extension tests. |
| 2026-12-06 | Session 2, Codex implementation follow-up | Addressed the security, parity and provenance audit without reading, downloading or running any upstream PHP source or tests, LGPL dependency code, vendor packages or oracle image. The public width references are Adobe’s [Core 14 AFMs](https://www.adobe.com/devnet/font/pdfs/Core14_AFMs.zip) and [Adobe Technical Note #5004, Adobe Font Metrics File Format Specification v4.1](https://adobe-type-tools.github.io/font-tech-notes/pdfs/5004.AFM_Spec.pdf). ISO 32000-1:2008 §9.6.2.2 identifies the standard 14 fonts. The Unicode test font is generated by Rust test code. |
