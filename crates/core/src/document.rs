//! Stateful document lifecycle: loading, configuration, rendering, caching, and output.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use crate::error::{Diagnostic, PdfError, Result};
use crate::fonts::{FontDirectoryCache, FontRegistry};
use crate::html::{decode_html_bytes, parse_html};
use crate::layout::{LaidOutDocument, LayoutInputs, layout_document, load_author_stylesheets};
use crate::options::{
    BaseContext, DocumentInfo, EngineOptions, FontRegistration, HttpContext, OptionValue, OutputOptions,
};
use crate::paper::{Orientation, PaperRect, PaperSize};
use crate::pdf::write_pdf;
use crate::resource::{LocalResourceResolver, ResourceBudget, ResourceResolver};

/// Result of rendering an HTML document to PDF bytes.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct RenderOutput {
    /// Complete ISO 32000-1 PDF 1.7 document bytes.
    pub bytes: Vec<u8>,
    /// Number of rendered pages.
    pub page_count: usize,
    /// MediaBox rectangles (in PostScript points) for each page in order.
    pub media_boxes: Vec<PaperRect>,
    /// Recoverable diagnostics collected during this render.
    pub diagnostics: Vec<Diagnostic>,
}

/// Framework-free HTML-to-PDF document builder and renderer.
///
/// Corresponds to the document lifecycle of `barryvdh/laravel-dompdf` without
/// depending on Laravel, HTTP responses, or application disks.
pub struct Document {
    source_html: Option<String>,
    options: EngineOptions,
    app_default_options: EngineOptions,
    base: BaseContext,
    explicit_base_path: Option<String>,
    font_directory_cache: FontDirectoryCache,
    explicit_paper: Option<(PaperSize, Orientation)>,
    info: DocumentInfo,
    resolver: Arc<dyn ResourceResolver>,
    laid_out: Option<LaidOutDocument>,
    effective_info: Option<DocumentInfo>,
    last_diagnostics: Vec<Diagnostic>,
    cached_output: Option<(OutputOptions, Vec<u8>)>,
}

impl std::fmt::Debug for Document {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Document")
            .field("has_source", &self.source_html.is_some())
            .field("options", &self.options)
            .field("base", &self.base)
            .field("explicit_paper", &self.explicit_paper)
            .field("info", &self.info)
            .field("rendered", &self.laid_out.is_some())
            .finish()
    }
}

impl Default for Document {
    fn default() -> Self {
        Self::new()
    }
}

impl Document {
    /// Creates an empty document with engine defaults (Letter paper, 96 DPI, remote disabled).
    ///
    /// ```
    /// use laravel_rust_pdf_core::Document;
    ///
    /// let mut doc = Document::new();
    /// doc.load_html("<p>Hello</p>");
    /// let pdf = doc.output().expect("renders PDF");
    /// assert!(pdf.starts_with(b"%PDF-1.7"));
    /// ```
    pub fn new() -> Self {
        Self::with_options(EngineOptions::default())
    }

    /// Creates an empty document with the supplied application default [`EngineOptions`].
    ///
    /// These defaults are also used as the base when [`Document::set_options`] is called
    /// with `merge_with_defaults = true`.
    pub fn with_options(options: EngineOptions) -> Self {
        Self {
            source_html: None,
            app_default_options: options.clone(),
            options,
            base: BaseContext::default(),
            explicit_base_path: None,
            font_directory_cache: FontDirectoryCache::default(),
            explicit_paper: None,
            info: DocumentInfo::default(),
            resolver: Arc::new(LocalResourceResolver),
            laid_out: None,
            effective_info: None,
            last_diagnostics: Vec::new(),
            cached_output: None,
        }
    }

    /// Replaces the [`ResourceResolver`] used for local files, stylesheets, images, and fonts.
    pub fn with_resolver(mut self, resolver: Arc<dyn ResourceResolver>) -> Self {
        self.resolver = resolver;
        self.invalidate();
        self
    }

    /// Sets the [`ResourceResolver`] in place.
    pub fn set_resolver(&mut self, resolver: Arc<dyn ResourceResolver>) -> &mut Self {
        self.resolver = resolver;
        self.invalidate();
        self
    }

    /// Loads UTF-8 HTML text (`Pdf::loadHTML` in PHP), replacing any previous source.
    pub fn load_html(&mut self, html: impl Into<String>) -> &mut Self {
        self.base.path.clone_from(&self.explicit_base_path);
        self.source_html = Some(html.into());
        self.invalidate();
        self
    }

    /// Decodes raw HTML bytes with an optional character encoding label (`Pdf::loadHTML($str, $encoding)` in PHP).
    ///
    /// Rejects unrecognized encodings with [`PdfError::UnsupportedEncoding`].
    pub fn load_html_bytes(&mut self, bytes: &[u8], encoding: Option<&str>) -> Result<&mut Self> {
        let html = decode_html_bytes(bytes, encoding)?;
        self.load_html(html);
        Ok(self)
    }

    /// Loads an HTML file or permitted URL through the configured [`ResourceResolver`] (`Pdf::loadFile` in PHP).
    ///
    /// Local files are subject to `options.chroot` confinement. When loaded from a local file,
    /// its parent directory becomes the default base path for relative references unless an
    /// explicit base path is already configured.
    pub fn load_file(&mut self, reference: &str) -> Result<&mut Self> {
        let mut explicit_base = self.base.clone();
        explicit_base.path.clone_from(&self.explicit_base_path);
        let res = self.resolver.resolve(reference, &explicit_base, &self.options)?;
        if res.bytes.len() > self.options.limits.max_html_bytes {
            return Err(PdfError::LimitExceeded(format!(
                "HTML file size ({} bytes) exceeds limit of {} bytes",
                res.bytes.len(),
                self.options.limits.max_html_bytes
            )));
        }
        let html = String::from_utf8(res.bytes)
            .map_err(|e| PdfError::UnsupportedEncoding(format!("HTML file is not UTF-8: {e}")))?;

        self.load_html(html);
        if self.base.path.is_none()
            && let Some(ref resolved_path) = res.resolved_path
            && let Some(parent) = resolved_path.parent()
        {
            self.base.path = Some(parent.to_string_lossy().into_owned());
        }
        Ok(self)
    }

    /// Convenience wrapper for [`Document::load_file`] accepting a [`Path`].
    pub fn load_local_path(&mut self, path: &Path) -> Result<&mut Self> {
        let s = path
            .to_str()
            .ok_or_else(|| PdfError::ResourceDenied("path is not valid UTF-8".to_owned()))?;
        self.load_file(s)
    }

    /// Sets the paper size and orientation (`Pdf::setPaper` in PHP).
    pub fn set_paper(&mut self, paper: impl Into<PaperSize>, orientation: Orientation) -> &mut Self {
        self.explicit_paper = Some((paper.into(), orientation));
        self.invalidate();
        self
    }

    /// Sets a custom `[x1, y1, x2, y2]` paper rectangle and orientation (`Pdf::setPaper([$x1, $y1, $x2, $y2], ...)` in PHP).
    pub fn set_paper_rect(&mut self, coords: [f64; 4], orientation: Orientation) -> Result<&mut Self> {
        let paper = PaperSize::custom(coords)?;
        self.explicit_paper = Some((paper, orientation));
        self.invalidate();
        Ok(self)
    }

    /// Returns the requested paper size (`getPaperSize` in PHP).
    pub fn paper_size(&self) -> &PaperSize {
        self.explicit_paper
            .as_ref()
            .map_or(&self.options.default_paper_size, |(p, _)| p)
    }

    /// Returns the requested paper orientation (`getPaperOrientation` in PHP).
    pub fn paper_orientation(&self) -> Orientation {
        self.explicit_paper
            .as_ref()
            .map_or(self.options.default_paper_orientation, |(_, o)| *o)
    }

    /// Returns the resolved API paper rectangle in PostScript points (before any CSS `@page size` override).
    pub fn effective_paper_rect(&self) -> PaperRect {
        self.paper_size().resolve(self.paper_orientation())
    }

    /// Sets the base host used to resolve relative references (`setBaseHost` in PHP).
    pub fn set_base_host(&mut self, host: impl Into<String>) -> &mut Self {
        self.base.host = Some(host.into());
        self.invalidate();
        self
    }

    /// Returns the configured base host (`getBaseHost` in PHP).
    pub fn base_host(&self) -> Option<&str> {
        self.base.host.as_deref()
    }

    /// Sets the base path used to resolve relative references (`setBasePath` in PHP).
    pub fn set_base_path(&mut self, path: impl Into<String>) -> &mut Self {
        self.explicit_base_path = Some(path.into());
        self.base.path.clone_from(&self.explicit_base_path);
        self.invalidate();
        self
    }

    /// Returns the configured base path (`getBasePath` in PHP).
    pub fn base_path(&self) -> Option<&str> {
        self.base.path.as_deref()
    }

    /// Sets the URL protocol used to resolve relative references (`setProtocol` in PHP).
    pub fn set_protocol(&mut self, protocol: impl Into<String>) -> &mut Self {
        self.base.protocol = Some(protocol.into());
        self.invalidate();
        self
    }

    /// Returns the configured base protocol (`getProtocol` in PHP).
    pub fn protocol(&self) -> Option<&str> {
        self.base.protocol.as_deref()
    }

    /// Sets the typed HTTP fetch context (`setHttpContext` in PHP).
    ///
    /// Changing the HTTP context never enables remote fetching.
    pub fn set_http_context(&mut self, ctx: HttpContext) -> &mut Self {
        self.base.http_context = ctx;
        self.invalidate();
        self
    }

    /// Returns the configured HTTP fetch context (`getHttpContext` in PHP).
    pub fn http_context(&self) -> &HttpContext {
        &self.base.http_context
    }

    /// Returns the full [`BaseContext`].
    pub fn base_context(&self) -> &BaseContext {
        &self.base
    }

    /// Patches a single option key (`Pdf::setOption` in PHP).
    pub fn set_option(&mut self, key: &str, value: impl Into<OptionValue>) -> Result<&mut Self> {
        self.options.apply_option(key, value.into())?;
        self.invalidate();
        Ok(self)
    }

    /// Replaces options from engine defaults (`merge_with_defaults = false`) or from
    /// app defaults (`merge_with_defaults = true`), then applies `overrides` (`Pdf::setOptions` in PHP).
    ///
    /// Prior per-document option overrides are discarded in either mode.
    pub fn set_options<K, V>(
        &mut self,
        overrides: impl IntoIterator<Item = (K, V)>,
        merge_with_defaults: bool,
    ) -> Result<&mut Self>
    where
        K: AsRef<str>,
        V: Into<OptionValue>,
    {
        let mut next = if merge_with_defaults {
            self.app_default_options.clone()
        } else {
            EngineOptions::default()
        };
        next.apply_options(overrides)?;
        self.options = next;
        self.invalidate();
        Ok(self)
    }

    /// Returns the active [`EngineOptions`] (`getOptions` in PHP).
    pub fn options(&self) -> &EngineOptions {
        &self.options
    }

    /// Mutably accesses [`EngineOptions`] directly, invalidating cached render output.
    pub fn options_mut(&mut self) -> &mut EngineOptions {
        self.invalidate();
        &mut self.options
    }

    /// Registers a caller-supplied TrueType/OpenType font face for embedding.
    pub fn register_font(&mut self, registration: FontRegistration) -> &mut Self {
        self.options.registered_fonts.push(registration);
        self.invalidate();
        self
    }

    /// Enables or disables escalating warnings to errors (`Pdf::setWarnings` in PHP).
    pub fn set_warnings(&mut self, show_warnings: bool) -> &mut Self {
        self.options.show_warnings = show_warnings;
        self.invalidate();
        self
    }

    /// Enables or disables heading-based PDF outline generation.
    pub fn set_outline(&mut self, enabled: bool) -> &mut Self {
        self.options.enable_outline = enabled;
        self.invalidate();
        self
    }

    /// Sets a PDF Info dictionary field (`Pdf::addInfo` in PHP).
    ///
    /// If called after [`Document::render`], overrides HTML-derived metadata for serialization
    /// without re-running layout.
    pub fn add_info(&mut self, key: &str, value: impl Into<String>) -> Result<&mut Self> {
        let val = value.into();
        self.info.set_field(key, val.clone())?;
        if let Some(ref mut eff) = self.effective_info {
            eff.set_field(key, val)?;
        }
        self.cached_output = None;
        Ok(self)
    }

    /// Merges multiple PDF Info fields (`Pdf::addInfo($array)` in PHP).
    pub fn add_info_map(&mut self, map: &BTreeMap<String, String>) -> Result<&mut Self> {
        self.info.merge_map(map)?;
        if let Some(ref mut eff) = self.effective_info {
            eff.merge_map(map)?;
        }
        self.cached_output = None;
        Ok(self)
    }

    /// Returns the current [`DocumentInfo`] metadata.
    pub fn info(&self) -> &DocumentInfo {
        self.effective_info.as_ref().unwrap_or(&self.info)
    }

    /// Document encryption (`Pdf::setEncryption` in PHP) — intentionally unsupported in v0.1.
    ///
    /// Always returns [`PdfError::Unsupported`]; never returns an unencrypted PDF as though
    /// encryption succeeded.
    pub fn set_encryption(
        &mut self,
        _user_password: &str,
        _owner_password: Option<&str>,
        _permissions: &[&str],
    ) -> Result<&mut Self> {
        Err(PdfError::Unsupported(
            "PDF encryption (setEncryption) is not supported in v0.1".to_owned(),
        ))
    }

    /// Returns the diagnostics recorded during the most recent render.
    pub fn diagnostics(&self) -> &[Diagnostic] {
        &self.last_diagnostics
    }

    /// Explicitly parses, lays out, and prepares the loaded HTML document (`Pdf::render` in PHP).
    pub fn render(&mut self) -> Result<&mut Self> {
        let Some(ref html) = self.source_html else {
            return Err(PdfError::NoSourceLoaded);
        };

        let dom = parse_html(html, &self.options.limits, self.options.convert_entities)?;
        let (html_meta, sheets) = dom.extract_head_assets();
        let mut eff_info = self.info.clone();
        eff_info.apply_html_metadata(&html_meta);
        let mut budget = ResourceBudget::new(self.options.limits.clone());
        let mut diagnostics = Vec::new();
        let stylesheet = load_author_stylesheets(
            &sheets,
            &self.base,
            &self.options,
            self.resolver.as_ref(),
            &mut budget,
            &mut diagnostics,
        )?;

        // Prepare font registry: caller-registered fonts, font_dirs, and @font-face
        let mut fonts = FontRegistry::new();
        for reg in &self.options.registered_fonts {
            fonts.register_face(reg, &mut diagnostics);
        }
        self.font_directory_cache
            .register_fonts(&self.options, &mut fonts, &mut diagnostics)?;
        for ff in &stylesheet.font_faces {
            budget.charge_request()?;
            match self.resolver.resolve(&ff.src_url, &ff.base, &self.options) {
                Ok(res) => {
                    budget.check_asset_size(res.bytes.len())?;
                    fonts.register_raw(&ff.family, ff.bold, ff.italic, res.bytes, &mut diagnostics);
                }
                Err(PdfError::LimitExceeded(msg)) => return Err(PdfError::LimitExceeded(msg)),
                Err(err) => {
                    diagnostics.push(Diagnostic::new(
                        crate::error::DiagnosticKind::Font,
                        format!("failed to load @font-face {:?}: {err}", ff.src_url),
                    ));
                }
            }
        }

        let api_rect = self.effective_paper_rect();
        let laid_out = layout_document(
            LayoutInputs {
                dom: &dom,
                stylesheet: &stylesheet,
                api_rect,
                options: &self.options,
                base: &self.base,
                resolver: self.resolver.as_ref(),
            },
            fonts,
            budget,
            diagnostics,
        )?;

        self.last_diagnostics = laid_out.diagnostics.clone();
        self.effective_info = Some(eff_info);
        self.laid_out = Some(laid_out);
        self.cached_output = None;

        if self.options.show_warnings && !self.last_diagnostics.is_empty() {
            return Err(PdfError::Warnings(self.last_diagnostics.clone()));
        }

        Ok(self)
    }

    /// Renders on demand (if needed) and returns the PDF bytes using default compression (`Pdf::output` in PHP).
    pub fn output(&mut self) -> Result<Vec<u8>> {
        self.output_with_options(OutputOptions::with_compression(self.options.compress))
    }

    /// Renders on demand (if needed) and returns the PDF bytes with explicit [`OutputOptions`].
    pub fn output_with_options(&mut self, output_options: OutputOptions) -> Result<Vec<u8>> {
        if self.laid_out.is_none() {
            self.render()?;
        } else if self.options.show_warnings && !self.last_diagnostics.is_empty() {
            return Err(PdfError::Warnings(self.last_diagnostics.clone()));
        }

        if let Some((cached_opts, ref bytes)) = self.cached_output
            && cached_opts == output_options
        {
            return Ok(bytes.clone());
        }

        let info = self.effective_info.as_ref().unwrap_or(&self.info).clone();
        let laid_out = self.laid_out.as_mut().ok_or(PdfError::NoSourceLoaded)?;
        let bytes = write_pdf(
            laid_out,
            &info,
            self.options.enable_outline,
            output_options,
            self.options.limits.max_output_bytes,
        )?;
        self.last_diagnostics = laid_out.diagnostics.clone();

        if self.options.show_warnings && !self.last_diagnostics.is_empty() {
            return Err(PdfError::Warnings(self.last_diagnostics.clone()));
        }

        self.cached_output = Some((output_options, bytes.clone()));
        Ok(bytes)
    }

    /// Renders on demand and returns a full [`RenderOutput`] summary alongside PDF bytes.
    pub fn render_output(&mut self, output_options: OutputOptions) -> Result<RenderOutput> {
        let bytes = self.output_with_options(output_options)?;
        let laid_out = self.laid_out.as_ref().ok_or(PdfError::NoSourceLoaded)?;
        let media_boxes = laid_out.pages.iter().map(|p| p.style.media_box).collect();
        Ok(RenderOutput {
            bytes,
            page_count: laid_out.pages.len(),
            media_boxes,
            diagnostics: self.last_diagnostics.clone(),
        })
    }

    fn invalidate(&mut self) {
        self.laid_out = None;
        self.effective_info = None;
        self.last_diagnostics.clear();
        self.cached_output = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::PaintOp;
    use crate::resource::MemoryResourceResolver;

    #[test]
    fn repeated_table_headers_share_inline_background_identity() -> Result<()> {
        for valid in [true, false] {
            let svgtag = if valid { "svg" } else { "invalid" };
            let url = format!(
                "data:image/svg+xml,%3C{svgtag}%3E%3C!--{}--%3E%3Crect%20width=%228%22%20height=%228%22/%3E%3C/{svgtag}%3E",
                "a".repeat(128 * 1024),
            );
            let mut doc = Document::new();
            doc.options_mut().limits.max_asset_requests = 1;
            doc.load_html(format!(r#"
                <style>@page {{ size: 200pt 140pt; margin: 15pt }} body {{ margin: 0 }}</style>
                <table><thead><tr><th style="background-image: url('{url}'); background-repeat: no-repeat">Header</th></tr></thead>
                <tbody>{}</tbody></table>
            "#, "<tr><td>Body row</td></tr>".repeat(60)));
            doc.render()?;
            let layout = doc.laid_out.as_ref().ok_or(PdfError::NoSourceLoaded)?;
            assert!(layout.pages.len() > 2);
            assert!(layout.pages.iter().all(|page| {
                page.ops
                    .iter()
                    .any(|op| matches!(op, PaintOp::Text(run) if run.text == "Header"))
            }));
            assert_eq!(
                layout.background_identity_count, 1,
                "cache must not grow with header repetitions"
            );
            assert_eq!(layout.diagnostics.len(), usize::from(!valid));
        }
        Ok(())
    }

    #[test]
    fn repeated_svg_placements_share_one_command_tree() -> Result<()> {
        let mut resolver = MemoryResourceResolver::new();
        resolver.insert(
            "icon.svg",
            b"<svg width='8' height='8'><path d='M1 1L7 7Z'/></svg>".to_vec(),
        );
        let mut doc = Document::new().with_resolver(Arc::new(resolver));
        doc.options_mut().limits.max_asset_requests = 1;
        doc.load_html("<img src='icon.svg'><img src='icon.svg'><img src='icon.svg'>");
        doc.render()?;
        let laid_out = doc.laid_out.as_ref().ok_or(PdfError::NoSourceLoaded)?;
        let placements: Vec<_> = laid_out
            .pages
            .iter()
            .flat_map(|page| &page.ops)
            .filter_map(|op| match op {
                PaintOp::Svg(op) => Some(&op.svg),
                _ => None,
            })
            .collect();
        assert_eq!(placements.len(), 3);
        assert!(placements.iter().all(|svg| Arc::ptr_eq(placements[0], svg)));
        doc.options_mut().limits.max_draw_ops = 14; // 5 per placement
        assert!(matches!(doc.render(), Err(PdfError::LimitExceeded(_))));
        Ok(())
    }
}
