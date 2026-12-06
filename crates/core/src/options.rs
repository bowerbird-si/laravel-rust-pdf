//! Engine configuration, document metadata, base URL context, and resource quotas.

use std::collections::BTreeMap;
use std::path::PathBuf;

use crate::error::{PdfError, Result};
use crate::paper::{Orientation, PaperSize};

/// CSS media type evaluated for `@media` rules (`options.default_media_type` in PHP).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum MediaType {
    /// CSS `screen` media type (the published PHP default).
    #[default]
    Screen,
    /// CSS `print` media type.
    Print,
}

impl MediaType {
    /// Parses `"screen"` or `"print"` case-insensitively.
    ///
    /// ```
    /// use laravel_rust_pdf_core::MediaType;
    ///
    /// assert_eq!(MediaType::parse("print").ok(), Some(MediaType::Print));
    /// assert!(MediaType::parse("braille").is_err());
    /// ```
    pub fn parse(value: &str) -> Result<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "screen" => Ok(Self::Screen),
            "print" => Ok(Self::Print),
            other => Err(PdfError::InvalidConfig(format!(
                "unsupported media type {other:?}; expected \"screen\" or \"print\""
            ))),
        }
    }

    /// Returns the lowercase CSS media type name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Screen => "screen",
            Self::Print => "print",
        }
    }
}

/// Resource budgets enforced during parsing, image decoding, and pagination.
///
/// Defaults match Section 7 of `design/SPEC.md`:
/// - 16 MiB source HTML
/// - 128 nested HTML elements
/// - 10,000 pages
/// - 8 MiB per compressed image or fetched asset
/// - 64 MiB total decoded image memory
/// - 128 asset requests per document
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ResourceLimits {
    /// Maximum HTML input length in bytes. Default: 16 MiB.
    pub max_html_bytes: usize,
    /// Maximum DOM element nesting depth (hard ceiling: 256). Default: 128.
    pub max_nesting_depth: usize,
    /// Maximum number of output PDF pages. Default: 10,000.
    pub max_pages: usize,
    /// Maximum compressed size of any single asset in bytes. Default: 8 MiB.
    pub max_asset_bytes: usize,
    /// Maximum aggregate decoded image and conversion memory across the document. Default: 64 MiB.
    pub max_decoded_image_bytes: usize,
    /// Maximum number of external/local/data asset loads per document. Default: 128.
    pub max_asset_requests: usize,
    /// HTML arena nodes, including parser-created nodes.
    pub max_html_nodes: usize,
    /// Attributes on an individual HTML element.
    pub max_html_attributes: usize,
    /// Combined bytes of HTML text and attribute names and values.
    pub max_html_payload_bytes: usize,
    /// Combined CSS source bytes across inline and external sheets.
    pub max_css_bytes: usize,
    /// Combined CSS rules across inline and external sheets.
    pub max_css_rules: usize,
    /// Nested CSS blocks, including nested media queries.
    pub max_css_depth: usize,
    /// XML nodes in one SVG.
    pub max_svg_nodes: u32,
    /// Maximum SVG intrinsic dimension in points or viewBox units.
    pub max_svg_dim: u32,
    /// Path operations in one SVG, across all shapes.
    pub max_path_ops: usize,
    /// Drawing operations in a document, including each placed SVG path operation.
    pub max_draw_ops: usize,
    /// Maximum laid-out text bytes, aggregate raw page stream bytes, and final PDF bytes.
    pub max_output_bytes: usize,
    /// Maximum total directory entries inspected across configured font directories.
    pub max_font_dir_entries: usize,
    /// Maximum aggregate bytes of configured directory fonts.
    pub max_font_dir_bytes: usize,
}

impl Default for ResourceLimits {
    fn default() -> Self {
        Self {
            max_html_bytes: 16 * 1024 * 1024,
            max_nesting_depth: 128,
            max_pages: 10_000,
            max_asset_bytes: 8 * 1024 * 1024,
            max_decoded_image_bytes: 64 * 1024 * 1024,
            max_asset_requests: 128,
            max_html_nodes: 100_000,
            max_html_attributes: 128,
            max_html_payload_bytes: 16 * 1024 * 1024,
            max_css_bytes: 16 * 1024 * 1024,
            max_css_rules: 10_000,
            max_css_depth: 32,
            max_svg_nodes: 50_000,
            max_svg_dim: 100_000,
            max_path_ops: 100_000,
            max_draw_ops: 500_000,
            max_output_bytes: 64 * 1024 * 1024,
            max_font_dir_entries: 128,
            max_font_dir_bytes: 32 * 1024 * 1024,
        }
    }
}

/// Typed HTTP client settings for permitted remote asset fetches.
///
/// Corresponds to `Pdf::setHttpContext` in PHP, restricted to safe transport settings.
/// Changing this context never enables remote fetching on its own.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct HttpContext {
    /// Optional request timeout in seconds.
    pub timeout_secs: Option<u64>,
    /// Maximum HTTP redirects allowed (0 disables redirects, the default).
    pub max_redirects: u8,
}

impl HttpContext {
    /// Creates an HTTP context with a timeout in seconds and redirects disabled.
    ///
    /// ```
    /// use laravel_rust_pdf_core::HttpContext;
    ///
    /// let ctx = HttpContext::with_timeout_secs(2);
    /// assert_eq!(ctx.timeout_secs, Some(2));
    /// assert_eq!(ctx.max_redirects, 0);
    /// ```
    pub const fn with_timeout_secs(timeout_secs: u64) -> Self {
        Self {
            timeout_secs: Some(timeout_secs),
            max_redirects: 0,
        }
    }
}

/// Base URL and filesystem path context used to resolve relative references.
///
/// Corresponds to `setBaseHost`, `setBasePath`, `setProtocol`, and `setHttpContext` in PHP.
/// Setting these fields controls reference resolution only, never security permissions.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct BaseContext {
    /// URL scheme prefix (for example `"https://"` or `"file://"`).
    pub protocol: Option<String>,
    /// Base hostname (for example `"example.invalid"`).
    pub host: Option<String>,
    /// Base path or local directory for resolving relative references.
    pub path: Option<String>,
    /// Typed HTTP fetch settings (never enables remote fetching).
    pub http_context: HttpContext,
}

/// Caller-supplied TrueType or OpenType font face to register with the renderer.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct FontRegistration {
    /// CSS font family name (matched case-insensitively).
    pub family: String,
    /// True if this face is bold (`font-weight >= 600`).
    pub bold: bool,
    /// True if this face is italic or oblique.
    pub italic: bool,
    /// Raw TrueType or OpenType font bytes.
    pub data: Vec<u8>,
}

impl FontRegistration {
    /// Registers a regular font face for `family`.
    ///
    /// ```
    /// use laravel_rust_pdf_core::FontRegistration;
    ///
    /// let reg = FontRegistration::new("Example Sans", Vec::new());
    /// assert_eq!(reg.family, "Example Sans");
    /// assert!(!reg.bold && !reg.italic);
    /// ```
    pub fn new(family: impl Into<String>, data: Vec<u8>) -> Self {
        Self {
            family: family.into(),
            bold: false,
            italic: false,
            data,
        }
    }

    /// Marks this font face as bold or regular.
    #[must_use]
    pub const fn with_bold(mut self, bold: bool) -> Self {
        self.bold = bold;
        self
    }

    /// Marks this font face as italic/oblique or normal.
    #[must_use]
    pub const fn with_italic(mut self, italic: bool) -> Self {
        self.italic = italic;
        self
    }
}

/// Dynamic option value used by string-keyed `set_option` / `set_options` helpers.
///
/// Corresponds to PHP's associative array passed to `Pdf::setOption` and `Pdf::setOptions`.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum OptionValue {
    /// Boolean flag value.
    Bool(bool),
    /// Signed integer value.
    Int(i64),
    /// Floating-point value.
    Float(f64),
    /// Text value.
    String(String),
    /// List of text values (for example `chroot` roots or `allowed_remote_hosts`).
    StringList(Vec<String>),
}

impl From<bool> for OptionValue {
    fn from(v: bool) -> Self {
        Self::Bool(v)
    }
}

impl From<i64> for OptionValue {
    fn from(v: i64) -> Self {
        Self::Int(v)
    }
}

impl From<u32> for OptionValue {
    fn from(v: u32) -> Self {
        Self::Int(i64::from(v))
    }
}

impl From<f64> for OptionValue {
    fn from(v: f64) -> Self {
        Self::Float(v)
    }
}

impl From<&str> for OptionValue {
    fn from(v: &str) -> Self {
        Self::String(v.to_owned())
    }
}

impl From<String> for OptionValue {
    fn from(v: String) -> Self {
        Self::String(v)
    }
}

impl From<Vec<String>> for OptionValue {
    fn from(v: Vec<String>) -> Self {
        Self::StringList(v)
    }
}

/// Renderer options controlling layout, typography, media rules, and security boundaries.
///
/// `EngineOptions::default()` mirrors the engine defaults (Letter paper, 96 DPI,
/// `serif`, `screen`, remote fetching disabled). The Laravel adapter applies its own
/// application defaults (A4 paper, app chroot) on top.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct EngineOptions {
    /// Pixels per inch used to convert CSS `px` to PostScript points (`72 / dpi`). Default: `96.0`.
    pub dpi: f64,
    /// Default font family (`options.default_font` in PHP). Default: `"serif"`.
    pub default_font: String,
    /// Media type for `@media` queries (`options.default_media_type` in PHP). Default: `Screen`.
    pub default_media_type: MediaType,
    /// Default paper size when not overridden by `set_paper` or `@page size`.
    /// Engine default is `"letter"`; Laravel config default is `"a4"`.
    pub default_paper_size: PaperSize,
    /// Default paper orientation. Default: `Portrait`.
    pub default_paper_orientation: Orientation,
    /// Normal line-height multiplier (`options.font_height_ratio` in PHP). Default: `1.1`.
    pub font_height_ratio: f64,
    /// Whether to subset embedded fonts when supported (`options.enable_font_subsetting`). Default: `false`.
    pub enable_font_subsetting: bool,
    /// Compatibility flag for entity substitution in raw HTML/views (`convert_entities`). Default: `true`.
    pub convert_entities: bool,
    /// Whether remote HTTP(S) asset fetching is opted in (`options.enable_remote` / `isRemoteEnabled`). Default: `false`.
    pub enable_remote: bool,
    /// Allowed hostnames for remote fetching (`options.allowed_remote_hosts`). Must be non-empty to fetch remotely.
    pub allowed_remote_hosts: Vec<String>,
    /// Canonical directory roots permitted for local file reads (`options.chroot`). Empty denies all local reads.
    pub chroot: Vec<PathBuf>,
    /// Directories scanned for TrueType/OpenType font files (`options.font_dir`).
    pub font_dirs: Vec<PathBuf>,
    /// Explicitly registered in-memory TrueType/OpenType font faces.
    pub registered_fonts: Vec<FontRegistration>,
    /// Emit a heading-based PDF outline (bookmarks). Opt-in extension; default `false`.
    pub enable_outline: bool,
    /// Escalate renderer warnings into a [`PdfError::Warnings`] error (`show_warnings` / `setWarnings`). Default: `false`.
    pub show_warnings: bool,
    /// Compress PDF content streams with FlateDecode by default. Default: `true`.
    pub compress: bool,
    /// Resource and DoS budgets enforced during rendering.
    pub limits: ResourceLimits,
}

impl Default for EngineOptions {
    fn default() -> Self {
        Self {
            dpi: 96.0,
            default_font: "serif".to_owned(),
            default_media_type: MediaType::Screen,
            default_paper_size: PaperSize::named("letter"),
            default_paper_orientation: Orientation::Portrait,
            font_height_ratio: 1.1,
            enable_font_subsetting: false,
            convert_entities: true,
            enable_remote: false,
            allowed_remote_hosts: Vec::new(),
            chroot: Vec::new(),
            font_dirs: Vec::new(),
            registered_fonts: Vec::new(),
            enable_outline: false,
            show_warnings: false,
            compress: true,
            limits: ResourceLimits::default(),
        }
    }
}

impl EngineOptions {
    /// Applies a single named option key (matching PHP snake_case keys and documented aliases).
    ///
    /// Unknown keys, invalid values, or security-downgrading options (`enable_php = true`,
    /// `pdf_backend` other than native) return [`PdfError::InvalidConfig`] or [`PdfError::Unsupported`].
    ///
    /// ```
    /// use laravel_rust_pdf_core::{EngineOptions, OptionValue};
    ///
    /// let mut opts = EngineOptions::default();
    /// opts.apply_option("dpi", OptionValue::Int(120)).expect("valid dpi");
    /// opts.apply_option("default_font", OptionValue::from("monospace")).expect("valid font");
    /// assert_eq!(opts.dpi, 120.0);
    /// assert_eq!(opts.default_font, "monospace");
    /// ```
    pub fn apply_option(&mut self, key: &str, value: OptionValue) -> Result<()> {
        match key {
            "dpi" => {
                let v = as_f64(key, &value)?;
                if !v.is_finite() || v <= 0.0 {
                    return Err(PdfError::InvalidConfig(format!(
                        "dpi must be a positive finite number, got {v}"
                    )));
                }
                self.dpi = v;
            }
            "default_font" | "defaultFont" => {
                self.default_font = as_string(key, value)?;
            }
            "default_media_type" | "defaultMediaType" => {
                let s = as_string(key, value)?;
                self.default_media_type = MediaType::parse(&s)?;
            }
            "default_paper_size" | "defaultPaperSize" => {
                let s = as_string(key, value)?;
                self.default_paper_size = PaperSize::named(s);
            }
            "default_paper_orientation" | "defaultPaperOrientation" => {
                let s = as_string(key, value)?;
                self.default_paper_orientation = Orientation::parse(&s)?;
            }
            "font_height_ratio" | "fontHeightRatio" => {
                let v = as_f64(key, &value)?;
                if !v.is_finite() || v <= 0.0 {
                    return Err(PdfError::InvalidConfig(format!(
                        "font_height_ratio must be positive, got {v}"
                    )));
                }
                self.font_height_ratio = v;
            }
            "enable_font_subsetting" | "isFontSubsettingEnabled" => {
                self.enable_font_subsetting = as_bool(key, &value)?;
            }
            "convert_entities" => {
                self.convert_entities = as_bool(key, &value)?;
            }
            "enable_remote" | "isRemoteEnabled" => {
                self.enable_remote = as_bool(key, &value)?;
            }
            "allowed_remote_hosts" | "allowedRemoteHosts" => {
                self.allowed_remote_hosts = as_string_list(key, value)?;
            }
            "chroot" => {
                self.chroot = as_string_list(key, value)?
                    .into_iter()
                    .map(PathBuf::from)
                    .collect();
            }
            "font_dir" | "fontDir" => {
                self.font_dirs = as_string_list(key, value)?
                    .into_iter()
                    .map(PathBuf::from)
                    .collect();
            }
            "font_cache" | "fontCache" | "temp_dir" | "tempDir" | "log_output_file" => {
                // Accepted for configuration compatibility; Rust engine uses in-memory rendering.
                let _ = as_string(key, value)?;
            }
            "enable_html5_parser" | "isHtml5ParserEnabled" => {
                if !as_bool(key, &value)? {
                    return Err(PdfError::Unsupported(
                        "disabling the HTML5 parser is not supported".to_owned(),
                    ));
                }
            }
            "enable_php" | "isPhpEnabled" => {
                if as_bool(key, &value)? {
                    return Err(PdfError::Unsupported(
                        "embedded PHP execution is never supported".to_owned(),
                    ));
                }
            }
            "enable_javascript" | "isJavascriptEnabled" => {
                // Rust never emits PDF JavaScript; accept false, reject explicit true as unsupported?
                // Wait: published config has enable_javascript = true by default in PHP, while
                // SPEC says Rust never emits PDF JavaScript. Accept bool silently without enabling JS.
                let _ = as_bool(key, &value)?;
            }
            "pdf_backend" | "pdfBackend" => {
                let s = as_string(key, value)?;
                if !s.eq_ignore_ascii_case("native") && !s.eq_ignore_ascii_case("cpdf") {
                    return Err(PdfError::Unsupported(format!(
                        "custom pdf_backend {s:?} is not supported"
                    )));
                }
            }
            "enable_outline" => {
                self.enable_outline = as_bool(key, &value)?;
            }
            "show_warnings" => {
                self.show_warnings = as_bool(key, &value)?;
            }
            "compress" => {
                self.compress = as_bool(key, &value)?;
            }
            other => {
                return Err(PdfError::InvalidConfig(format!(
                    "unknown or unsupported option {other:?}"
                )));
            }
        }
        Ok(())
    }

    /// Applies a map of named options in deterministic key order.
    pub fn apply_options<K, V>(&mut self, options: impl IntoIterator<Item = (K, V)>) -> Result<()>
    where
        K: AsRef<str>,
        V: Into<OptionValue>,
    {
        for (k, v) in options {
            self.apply_option(k.as_ref(), v.into())?;
        }
        Ok(())
    }
}

fn as_bool(key: &str, value: &OptionValue) -> Result<bool> {
    match value {
        OptionValue::Bool(b) => Ok(*b),
        OptionValue::Int(0) => Ok(false),
        OptionValue::Int(1) => Ok(true),
        _ => Err(PdfError::InvalidConfig(format!(
            "option {key:?} expects a boolean value"
        ))),
    }
}

fn as_f64(key: &str, value: &OptionValue) -> Result<f64> {
    match value {
        OptionValue::Float(f) => Ok(*f),
        OptionValue::Int(i) => Ok(*i as f64),
        OptionValue::String(s) => s.parse::<f64>().map_err(|_| {
            PdfError::InvalidConfig(format!("option {key:?} expects a numeric value, got {s:?}"))
        }),
        _ => Err(PdfError::InvalidConfig(format!(
            "option {key:?} expects a numeric value"
        ))),
    }
}

fn as_string(key: &str, value: OptionValue) -> Result<String> {
    match value {
        OptionValue::String(s) => Ok(s),
        _ => Err(PdfError::InvalidConfig(format!(
            "option {key:?} expects a string value"
        ))),
    }
}

fn as_string_list(key: &str, value: OptionValue) -> Result<Vec<String>> {
    match value {
        OptionValue::StringList(list) => Ok(list),
        OptionValue::String(s) => Ok(vec![s]),
        _ => Err(PdfError::InvalidConfig(format!(
            "option {key:?} expects a string or list of strings"
        ))),
    }
}

/// Output serialization options (`Pdf::output($options)` in PHP).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct OutputOptions {
    /// Compress PDF content streams with FlateDecode. Default: `true`.
    pub compress: bool,
}

impl Default for OutputOptions {
    fn default() -> Self {
        Self { compress: true }
    }
}

impl OutputOptions {
    /// Creates output options with compression enabled or disabled.
    ///
    /// ```
    /// use laravel_rust_pdf_core::OutputOptions;
    ///
    /// let opts = OutputOptions::with_compression(false);
    /// assert!(!opts.compress);
    /// ```
    pub const fn with_compression(compress: bool) -> Self {
        Self { compress }
    }
}

/// PDF document Info dictionary metadata (`Pdf::addInfo` in PHP).
///
/// Supports the six standard text fields: `Title`, `Author`, `Subject`,
/// `Keywords`, `Creator`, and `Producer`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct DocumentInfo {
    /// Document title (`/Title`).
    pub title: Option<String>,
    /// Document author (`/Author`).
    pub author: Option<String>,
    /// Document subject (`/Subject`, also populated from `<meta name="description">`).
    pub subject: Option<String>,
    /// Document keywords (`/Keywords`).
    pub keywords: Option<String>,
    /// Creating application (`/Creator`).
    pub creator: Option<String>,
    /// PDF producer (`/Producer`). Defaults to `"laravel-rust-pdf"` unless overridden.
    pub producer: Option<String>,
}

impl DocumentInfo {
    /// Sets a named PDF Info field (case-insensitive among the six standard keys).
    ///
    /// ```
    /// use laravel_rust_pdf_core::DocumentInfo;
    ///
    /// let mut info = DocumentInfo::default();
    /// info.set_field("Title", "Quarterly Report").expect("valid field");
    /// assert_eq!(info.title.as_deref(), Some("Quarterly Report"));
    /// ```
    pub fn set_field(&mut self, key: &str, value: impl Into<String>) -> Result<()> {
        let val = value.into();
        match key.trim().to_ascii_lowercase().as_str() {
            "title" => self.title = Some(val),
            "author" => self.author = Some(val),
            "subject" => self.subject = Some(val),
            "keywords" => self.keywords = Some(val),
            "creator" => self.creator = Some(val),
            "producer" => self.producer = Some(val),
            other => {
                return Err(PdfError::InvalidConfig(format!(
                    "unsupported PDF Info field {other:?}"
                )));
            }
        }
        Ok(())
    }

    /// Merges non-empty fields from a map into this metadata struct.
    pub fn merge_map(&mut self, map: &BTreeMap<String, String>) -> Result<()> {
        for (k, v) in map {
            self.set_field(k, v.clone())?;
        }
        Ok(())
    }

    /// Applies HTML-derived metadata (`<title>` and `<meta>` tags), taking precedence
    /// over pre-render values as specified in Section 4 of `design/SPEC.md`.
    pub fn apply_html_metadata(&mut self, html_meta: &DocumentInfo) {
        if let Some(ref title) = html_meta.title {
            self.title = Some(title.clone());
        }
        if let Some(ref author) = html_meta.author {
            self.author = Some(author.clone());
        }
        if let Some(ref subject) = html_meta.subject {
            self.subject = Some(subject.clone());
        }
        if let Some(ref keywords) = html_meta.keywords {
            self.keywords = Some(keywords.clone());
        }
    }
}
