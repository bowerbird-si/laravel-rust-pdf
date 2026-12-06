//! Laravel PDF facade, factory, view rendering, storage saving, and HTTP responses.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::sync::Arc;

use laravel::http::{HeaderValue, Response, StatusCode, header};
use laravel::storage::{self, Disk};
use laravel::view::{IntoViewData, ViewData, view};
use laravel_rust_pdf_core::{
    BaseContext, Diagnostic, DispositionKind, Document, DocumentInfo, EngineOptions, FontRegistration,
    HttpContext, OptionValue, Orientation, OutputOptions, PaperRect, PaperSize, PdfError, RenderOutput,
    ResourceResolver, Result, content_disposition,
};
use serde_json::{Map, Value};

use crate::config::PdfConfig;

/// Default filename used by [`Pdf::download`] and [`Pdf::stream`] when omitted.
pub const DEFAULT_FILENAME: &str = "document.pdf";

/// Abstraction for rendering named views with merged template data.
///
/// By default [`Pdf::load_view`] delegates to Laravel's active view engine
/// (`laravel::view::view`, which supports MiniJinja, `oxblade`, or any custom
/// registered [`laravel::view::Engine`]). Implement this trait to plug in a
/// standalone or custom view renderer outside a booted Laravel application.
pub trait ViewRenderer {
    /// Renders a named view template using `data` (already merged with any defaults).
    fn render_view(&self, name: &str, data: &Map<String, Value>) -> Result<String>;
}

/// Factory that mints a fresh, independent [`Pdf`] document on every call.
///
/// Corresponds to resolving the `dompdf.wrapper` binding or calling methods on
/// the `Pdf` facade in `barryvdh/laravel-dompdf`. Configuration is shared;
/// loaded HTML, paper overrides, metadata, base context, warnings, and cached
/// render output are never shared across documents.
///
/// ```
/// use laravel_rust_pdf::{Orientation, PdfConfig, PdfFactory};
///
/// let factory = PdfFactory::new(PdfConfig::default());
/// let mut first = factory.make();
/// first.set_paper("a4", Orientation::Landscape);
/// let second = factory.make();
/// assert_eq!(second.paper_orientation(), Orientation::Portrait);
/// ```
#[derive(Debug, Clone)]
pub struct PdfFactory {
    config: PdfConfig,
}

impl Default for PdfFactory {
    fn default() -> Self {
        Self::new(PdfConfig::default())
    }
}

impl PdfFactory {
    /// Creates a factory from an explicit [`PdfConfig`].
    pub fn new(config: PdfConfig) -> Self {
        Self { config }
    }

    /// Creates a factory using the active Laravel application's [`PdfConfig`].
    pub fn from_app() -> Self {
        let cfg = laravel::config::config().section::<PdfConfig>().clone();
        Self::new(cfg)
    }

    /// Returns a reference to the factory's [`PdfConfig`].
    pub fn config(&self) -> &PdfConfig {
        &self.config
    }

    /// Creates a new, empty, independent [`Pdf`] document configured from this factory.
    pub fn make(&self) -> Pdf {
        Pdf::with_config(self.config.clone())
    }

    /// Creates a new [`Pdf`] document loaded with UTF-8 HTML (`Pdf::loadHTML` in PHP).
    pub fn load_html(&self, html: impl Into<String>) -> Pdf {
        let mut pdf = self.make();
        pdf.replace_html(html);
        pdf
    }

    /// Creates a new [`Pdf`] document from raw HTML bytes with an optional encoding label.
    pub fn load_html_bytes(&self, bytes: &[u8], encoding: Option<&str>) -> Result<Pdf> {
        let mut pdf = self.make();
        pdf.replace_html_bytes(bytes, encoding)?;
        Ok(pdf)
    }

    /// Creates a new [`Pdf`] document loaded from a confined local file or permitted URL (`Pdf::loadFile` in PHP).
    pub fn load_file(&self, path: &str) -> Result<Pdf> {
        let mut pdf = self.make();
        pdf.replace_file(path)?;
        Ok(pdf)
    }

    /// Creates a new [`Pdf`] document by rendering a Laravel view (`Pdf::loadView` in PHP).
    pub fn load_view(&self, name: &str, data: impl IntoViewData) -> Result<Pdf> {
        let mut pdf = self.make();
        pdf.replace_view(name, data)?;
        Ok(pdf)
    }

    /// Creates a new [`Pdf`] document by rendering a Laravel view with `merge_data` defaults
    /// overridden by `data` (`Pdf::loadView($view, $data, $mergeData)` in PHP).
    pub fn load_view_with_merge(
        &self,
        name: &str,
        data: impl IntoViewData,
        merge_data: impl IntoViewData,
    ) -> Result<Pdf> {
        let mut pdf = self.make();
        pdf.replace_view_with_merge(name, data, merge_data)?;
        Ok(pdf)
    }

    /// Creates a new [`Pdf`] document using a custom [`ViewRenderer`].
    pub fn load_view_with_renderer(
        &self,
        name: &str,
        data: &Map<String, Value>,
        merge_data: &Map<String, Value>,
        renderer: &dyn ViewRenderer,
    ) -> Result<Pdf> {
        let mut pdf = self.make();
        pdf.replace_view_with_renderer(name, data, merge_data, renderer)?;
        Ok(pdf)
    }
}

/// Laravel HTML-to-PDF document wrapper (`Barryvdh\DomPDF\PDF` / `Pdf` facade in PHP).
///
/// Each instance owns an independent core [`Document`] along with Laravel's
/// default disk, public path, view rendering, and HTTP response helpers.
///
/// ```
/// use laravel_rust_pdf::{Orientation, Pdf};
///
/// let mut pdf = Pdf::load_html("<h1>Invoice</h1><p>Total: €42.00</p>");
/// pdf.set_paper("a4", Orientation::Portrait);
/// let bytes = pdf.output().expect("renders PDF");
/// assert!(bytes.starts_with(b"%PDF-1.7"));
/// ```
#[derive(Debug)]
pub struct Pdf {
    doc: Document,
    config_error: Option<String>,
    config: PdfConfig,
}

impl Default for Pdf {
    fn default() -> Self {
        Self::new()
    }
}

impl Pdf {
    /// Creates a fresh empty document with the published Laravel defaults (A4 portrait, 96 DPI, remote disabled).
    pub fn new() -> Self {
        Self::with_config(PdfConfig::default())
    }

    /// Creates a fresh empty document configured from `config`.
    ///
    /// Invalid settings are reported when loading a file or rendering. Use
    /// [`Pdf::try_with_config`] to check configuration immediately.
    pub fn with_config(config: PdfConfig) -> Self {
        match config.to_engine_options() {
            Ok(options) => Self::configured(config, options, None),
            Err(error) => {
                let message = match error {
                    PdfError::InvalidConfig(message) => message,
                    other => other.to_string(),
                };
                Self::configured(config, EngineOptions::default(), Some(message))
            }
        }
    }

    /// Creates a configured document, returning an error for invalid settings.
    ///
    /// This validates the Rust configuration that replaces PHP's published config file.
    ///
    /// ```
    /// use laravel_rust_pdf::{Pdf, PdfConfig};
    ///
    /// let pdf = Pdf::try_with_config(PdfConfig::default()).expect("valid config");
    /// assert_eq!(pdf.options().dpi, 96.0);
    /// ```
    pub fn try_with_config(config: PdfConfig) -> Result<Self> {
        let options = config.to_engine_options()?;
        Ok(Self::configured(config, options, None))
    }

    fn configured(config: PdfConfig, options: EngineOptions, config_error: Option<String>) -> Self {
        let mut doc = Document::with_options(options);
        if let Some(ref public_path) = config.public_path {
            doc.set_base_path(public_path.to_string_lossy().into_owned());
        }
        Self {
            doc,
            config,
            config_error,
        }
    }

    fn check_config(&self) -> Result<()> {
        self.config_error
            .as_ref()
            .map_or(Ok(()), |message| Err(PdfError::InvalidConfig(message.clone())))
    }

    /// Creates a fresh empty document using the active Laravel application's [`PdfConfig`].
    pub fn from_app() -> Self {
        PdfFactory::from_app().make()
    }

    /// Creates a fresh document loaded with UTF-8 HTML (`Pdf::loadHTML` in PHP).
    ///
    /// ```
    /// use laravel_rust_pdf::Pdf;
    ///
    /// let mut pdf = Pdf::load_html("<p>Hello</p>");
    /// assert!(pdf.output().expect("valid pdf").starts_with(b"%PDF-1.7"));
    /// ```
    pub fn load_html(html: impl Into<String>) -> Self {
        let mut pdf = Self::new();
        pdf.replace_html(html);
        pdf
    }

    /// Creates a fresh document from raw HTML bytes with an optional encoding (`Pdf::loadHTML($str, $encoding)` in PHP).
    pub fn load_html_bytes(bytes: &[u8], encoding: Option<&str>) -> Result<Self> {
        let mut pdf = Self::new();
        pdf.replace_html_bytes(bytes, encoding)?;
        Ok(pdf)
    }

    /// Creates a fresh document loaded from a local file or permitted URL (`Pdf::loadFile` in PHP).
    ///
    /// Local files require `chroot` to include the file's directory; use [`Pdf::with_config`]
    /// or [`PdfFactory`] to supply the application's configured `chroot`.
    pub fn load_file(path: &str) -> Result<Self> {
        let mut pdf = Self::new();
        pdf.replace_file(path)?;
        Ok(pdf)
    }

    /// Creates a fresh document by rendering a Laravel view (`Pdf::loadView` in PHP).
    ///
    /// Works with any view engine registered in Laravel for Rust (including MiniJinja and `oxblade`).
    pub fn load_view(name: &str, data: impl IntoViewData) -> Result<Self> {
        let mut pdf = Self::new();
        pdf.replace_view(name, data)?;
        Ok(pdf)
    }

    /// Creates a fresh document by rendering a Laravel view with merge defaults (`Pdf::loadView($view, $data, $mergeData)` in PHP).
    pub fn load_view_with_merge(
        name: &str,
        data: impl IntoViewData,
        merge_data: impl IntoViewData,
    ) -> Result<Self> {
        let mut pdf = Self::new();
        pdf.replace_view_with_merge(name, data, merge_data)?;
        Ok(pdf)
    }

    /// Replaces the document's HTML source (`$pdf->loadHTML($str)` in PHP).
    pub fn replace_html(&mut self, html: impl Into<String>) -> &mut Self {
        self.doc.load_html(html);
        self
    }

    /// Replaces the document's HTML source from encoded bytes (`$pdf->loadHTML($bytes, $encoding)` in PHP).
    pub fn replace_html_bytes(&mut self, bytes: &[u8], encoding: Option<&str>) -> Result<&mut Self> {
        self.doc.load_html_bytes(bytes, encoding)?;
        Ok(self)
    }

    /// Replaces the document's source by loading a local file or permitted URL (`$pdf->loadFile($path)` in PHP).
    pub fn replace_file(&mut self, path: &str) -> Result<&mut Self> {
        self.check_config()?;
        self.doc.load_file(path)?;
        Ok(self)
    }

    /// Replaces the document's source by rendering a Laravel view (`$pdf->loadView($name, $data)` in PHP).
    pub fn replace_view(&mut self, name: &str, data: impl IntoViewData) -> Result<&mut Self> {
        let rendered = view(name, data)
            .render()
            .map_err(|err| PdfError::View(err.to_string()))?;
        self.doc.load_html(rendered.into_string());
        Ok(self)
    }

    /// Replaces the document's source by rendering a Laravel view where `data` overrides `merge_data`.
    pub fn replace_view_with_merge(
        &mut self,
        name: &str,
        data: impl IntoViewData,
        merge_data: impl IntoViewData,
    ) -> Result<&mut Self> {
        let merged = merge_view_data(data, merge_data);
        self.replace_view(name, merged)
    }

    /// Replaces the document's source using a custom [`ViewRenderer`], merging `merge_data` under `data`.
    pub fn replace_view_with_renderer(
        &mut self,
        name: &str,
        data: &Map<String, Value>,
        merge_data: &Map<String, Value>,
        renderer: &dyn ViewRenderer,
    ) -> Result<&mut Self> {
        let mut merged = merge_data.clone();
        for (k, v) in data {
            merged.insert(k.clone(), v.clone());
        }
        let html = renderer.render_view(name, &merged)?;
        self.doc.load_html(html);
        Ok(self)
    }

    /// Sets the paper size and orientation (`$pdf->setPaper($paper, $orientation)` in PHP).
    pub fn set_paper(&mut self, paper: impl Into<PaperSize>, orientation: Orientation) -> &mut Self {
        self.doc.set_paper(paper, orientation);
        self
    }

    /// Sets a custom `[x1, y1, x2, y2]` paper rectangle and orientation.
    pub fn set_paper_rect(&mut self, coords: [f64; 4], orientation: Orientation) -> Result<&mut Self> {
        self.doc.set_paper_rect(coords, orientation)?;
        Ok(self)
    }

    /// Returns the requested paper size (`getPaperSize` in PHP).
    pub fn paper_size(&self) -> &PaperSize {
        self.doc.paper_size()
    }

    /// Returns the requested paper orientation (`getPaperOrientation` in PHP).
    pub fn paper_orientation(&self) -> Orientation {
        self.doc.paper_orientation()
    }

    /// Returns the resolved API paper rectangle in PostScript points (before any CSS `@page size` override).
    pub fn effective_paper_rect(&self) -> PaperRect {
        self.doc.effective_paper_rect()
    }

    /// Sets the base host for resolving relative references (`setBaseHost` in PHP).
    pub fn set_base_host(&mut self, host: impl Into<String>) -> &mut Self {
        self.doc.set_base_host(host);
        self
    }

    /// Returns the configured base host (`getBaseHost` in PHP).
    pub fn base_host(&self) -> Option<&str> {
        self.doc.base_host()
    }

    /// Sets the base path for resolving relative references (`setBasePath` in PHP).
    pub fn set_base_path(&mut self, path: impl Into<String>) -> &mut Self {
        self.doc.set_base_path(path);
        self
    }

    /// Returns the configured base path (`getBasePath` in PHP).
    pub fn base_path(&self) -> Option<&str> {
        self.doc.base_path()
    }

    /// Sets the base protocol for resolving relative references (`setProtocol` in PHP).
    pub fn set_protocol(&mut self, protocol: impl Into<String>) -> &mut Self {
        self.doc.set_protocol(protocol);
        self
    }

    /// Returns the configured base protocol (`getProtocol` in PHP).
    pub fn protocol(&self) -> Option<&str> {
        self.doc.protocol()
    }

    /// Sets the typed HTTP fetch context (`setHttpContext` in PHP). Never enables remote fetching.
    pub fn set_http_context(&mut self, ctx: HttpContext) -> &mut Self {
        self.doc.set_http_context(ctx);
        self
    }

    /// Returns the configured HTTP fetch context (`getHttpContext` in PHP).
    pub fn http_context(&self) -> &HttpContext {
        self.doc.http_context()
    }

    /// Returns the complete [`BaseContext`].
    pub fn base_context(&self) -> &BaseContext {
        self.doc.base_context()
    }

    /// Patches a single option key (`$pdf->setOption($key, $value)` in PHP).
    pub fn set_option(&mut self, key: &str, value: impl Into<OptionValue>) -> Result<&mut Self> {
        self.doc.set_option(key, value)?;
        Ok(self)
    }

    /// Replaces options from engine defaults (`merge_with_defaults = false`) or from
    /// Laravel app defaults (`merge_with_defaults = true`), then applies `overrides` (`$pdf->setOptions` in PHP).
    pub fn set_options<K, V>(
        &mut self,
        overrides: impl IntoIterator<Item = (K, V)>,
        merge_with_defaults: bool,
    ) -> Result<&mut Self>
    where
        K: AsRef<str>,
        V: Into<OptionValue>,
    {
        self.doc.set_options(overrides, merge_with_defaults)?;
        Ok(self)
    }

    /// Returns the active [`EngineOptions`] (`getOptions` in PHP).
    pub fn options(&self) -> &EngineOptions {
        self.doc.options()
    }

    /// Mutably accesses [`EngineOptions`], invalidating cached render output.
    pub fn options_mut(&mut self) -> &mut EngineOptions {
        self.doc.options_mut()
    }

    /// Registers a caller-supplied TrueType/OpenType font face.
    pub fn register_font(&mut self, registration: FontRegistration) -> &mut Self {
        self.doc.register_font(registration);
        self
    }

    /// Sets a custom [`ResourceResolver`] on this document.
    pub fn set_resolver(&mut self, resolver: Arc<dyn ResourceResolver>) -> &mut Self {
        self.doc.set_resolver(resolver);
        self
    }

    /// Escalates renderer warnings to an error when `true` (`$pdf->setWarnings($warnings)` in PHP).
    pub fn set_warnings(&mut self, show_warnings: bool) -> &mut Self {
        self.doc.set_warnings(show_warnings);
        self
    }

    /// Enables or disables heading-based PDF outline generation.
    pub fn set_outline(&mut self, enabled: bool) -> &mut Self {
        self.doc.set_outline(enabled);
        self
    }

    /// Sets a PDF Info dictionary field (`$pdf->addInfo([$key => $value])` in PHP).
    pub fn add_info(&mut self, key: &str, value: impl Into<String>) -> Result<&mut Self> {
        self.doc.add_info(key, value)?;
        Ok(self)
    }

    /// Merges a map of PDF Info dictionary fields (`$pdf->addInfo($info)` in PHP).
    pub fn add_info_map(&mut self, map: &BTreeMap<String, String>) -> Result<&mut Self> {
        self.doc.add_info_map(map)?;
        Ok(self)
    }

    /// Returns the effective PDF Info dictionary metadata.
    pub fn info(&self) -> &DocumentInfo {
        self.doc.info()
    }

    /// Document encryption (`$pdf->setEncryption(...)` in PHP) — intentionally unsupported in v0.1.
    ///
    /// Always returns [`PdfError::Unsupported`].
    pub fn set_encryption(
        &mut self,
        user_password: &str,
        owner_password: Option<&str>,
        permissions: &[&str],
    ) -> Result<&mut Self> {
        self.doc
            .set_encryption(user_password, owner_password, permissions)?;
        Ok(self)
    }

    /// Explicitly lays out and renders the loaded document (`$pdf->render()` in PHP).
    pub fn render(&mut self) -> Result<&mut Self> {
        self.check_config()?;
        self.doc.render()?;
        Ok(self)
    }

    /// Returns recoverable diagnostics recorded by the most recent render.
    pub fn diagnostics(&self) -> &[Diagnostic] {
        self.doc.diagnostics()
    }

    /// Renders on demand and returns the raw PDF bytes (`$pdf->output()` in PHP).
    pub fn output(&mut self) -> Result<Vec<u8>> {
        self.check_config()?;
        self.doc.output()
    }

    /// Renders on demand and returns the raw PDF bytes with explicit [`OutputOptions`].
    pub fn output_with_options(&mut self, output_options: OutputOptions) -> Result<Vec<u8>> {
        self.check_config()?;
        self.doc.output_with_options(output_options)
    }

    /// Renders on demand and returns full [`RenderOutput`] metadata alongside PDF bytes.
    pub fn render_output(&mut self, output_options: OutputOptions) -> Result<RenderOutput> {
        self.check_config()?;
        self.doc.render_output(output_options)
    }

    /// Saves the rendered PDF bytes to a local filesystem path (`$pdf->save($filename)` in PHP).
    ///
    /// Returns `&mut Self` for chaining, matching PHP's `$pdf->save($path)->output()`.
    pub fn save(&mut self, path: impl AsRef<Path>) -> Result<&mut Self> {
        let bytes = self.output()?;
        fs::write(path, bytes)?;
        Ok(self)
    }

    /// Saves the rendered PDF bytes to an explicit Laravel storage disk, the configured
    /// default [`PdfConfig::disk`], or the local filesystem (`$pdf->save($filename, $disk)` in PHP).
    ///
    /// Precedence matches PHP: explicit non-empty `disk` argument wins, then `config.disk`,
    /// then the local filesystem.
    pub async fn save_async(&mut self, path: &str, disk: Option<&str>) -> Result<&mut Self> {
        let bytes = self.output()?;
        let effective_disk = disk
            .filter(|d| !d.trim().is_empty())
            .or_else(|| self.config.disk.as_deref().filter(|d| !d.trim().is_empty()));

        if let Some(disk_name) = effective_disk {
            let storage_disk = storage::disk(disk_name)
                .map_err(|err| PdfError::Io(std::io::Error::other(err.to_string())))?;
            storage_disk
                .put(path, bytes)
                .await
                .map_err(|err| PdfError::Io(std::io::Error::other(err.to_string())))?;
        } else {
            fs::write(path, bytes)?;
        }
        Ok(self)
    }

    /// Saves the rendered PDF bytes directly to a specific Laravel [`Disk`] instance.
    pub async fn save_to_disk(&mut self, disk: &Disk, path: &str) -> Result<&mut Self> {
        let bytes = self.output()?;
        disk.put(path, bytes)
            .await
            .map_err(|err| PdfError::Io(std::io::Error::other(err.to_string())))?;
        Ok(self)
    }

    /// Builds an HTTP 200 attachment download [`Response`] (`$pdf->download($filename)` in PHP).
    ///
    /// Sets `Content-Type: application/pdf`, an RFC 6266 / RFC 8187 `Content-Disposition: attachment; ...`
    /// header, and an exact `Content-Length` header. Defaults to `document.pdf` when `filename` is `None`.
    pub fn download(&mut self, filename: Option<&str>) -> Result<Response> {
        let name = filename.unwrap_or(DEFAULT_FILENAME);
        let disposition = content_disposition(DispositionKind::Attachment, name)?;
        let bytes = self.output()?;
        let len = bytes.len();
        build_pdf_response(bytes, &disposition, Some(len))
    }

    /// Builds an HTTP 200 inline [`Response`] (`$pdf->stream($filename)` in PHP).
    ///
    /// Sets `Content-Type: application/pdf` and an RFC 6266 / RFC 8187 `Content-Disposition: inline; ...`
    /// header, without setting an explicit `Content-Length` header. Defaults to `document.pdf`.
    pub fn stream(&mut self, filename: Option<&str>) -> Result<Response> {
        let name = filename.unwrap_or(DEFAULT_FILENAME);
        let disposition = content_disposition(DispositionKind::Inline, name)?;
        let bytes = self.output()?;
        build_pdf_response(bytes, &disposition, None)
    }
}

fn build_pdf_response(bytes: Vec<u8>, disposition: &str, content_length: Option<usize>) -> Result<Response> {
    let disp_val = HeaderValue::from_str(disposition)
        .map_err(|e| PdfError::InvalidFilename(format!("invalid header value: {e}")))?;
    let mut response = Response::new(bytes).with_status(StatusCode::OK);
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/pdf"));
    headers.insert(header::CONTENT_DISPOSITION, disp_val);
    if let Some(len) = content_length {
        let len_val = HeaderValue::from_str(&len.to_string())
            .map_err(|e| PdfError::Render(format!("invalid Content-Length: {e}")))?;
        headers.insert(header::CONTENT_LENGTH, len_val);
    } else {
        headers.remove(header::CONTENT_LENGTH);
    }
    Ok(response)
}

fn merge_view_data(data: impl IntoViewData, merge_data: impl IntoViewData) -> ViewData {
    let mut merged = merge_data.into_view_data();
    let primary = data.into_view_data();
    for (k, v) in primary.iter() {
        merged.insert(k.to_owned(), v.clone());
    }
    merged
}
