//! Laravel configuration section and service provider for `laravel-rust-pdf`.

use std::path::PathBuf;

use laravel::config::{Config, Env, Section};
use laravel::container::Container;
use laravel::foundation::ServiceProvider;
use laravel_rust_pdf_core::{EngineOptions, MediaType, Orientation, PaperSize, PdfError, Result};

/// Application configuration for HTML-to-PDF rendering.
///
/// Corresponds to the published `config/dompdf.php` file in `barryvdh/laravel-dompdf`.
/// Defaults match the published PHP wrapper: A4 portrait, 96 DPI, `serif`, `screen`,
/// `convert_entities = true`, `show_warnings = false`, and `enable_remote = false`.
///
/// ```
/// use laravel_rust_pdf::PdfConfig;
///
/// let config = PdfConfig::default();
/// assert_eq!(config.default_paper_size, "a4");
/// assert_eq!(config.default_paper_orientation, "portrait");
/// assert!(!config.enable_remote);
/// assert!(!config.show_warnings);
/// assert!(config.convert_entities);
/// ```
#[derive(Debug, Clone, Section)]
#[non_exhaustive]
pub struct PdfConfig {
    /// Escalate renderer warnings to errors (`show_warnings` in PHP). Default: `false`.
    #[env("PDF_SHOW_WARNINGS", default = false)]
    pub show_warnings: bool,

    /// Canonical public asset directory (`public_path` in PHP). `None` uses the app's `public` directory.
    #[env("PDF_PUBLIC_PATH")]
    pub public_path: Option<PathBuf>,

    /// Compatibility flag for named euro/pound entities in raw HTML and views (`convert_entities`). Default: `true`.
    #[env("PDF_CONVERT_ENTITIES", default = true)]
    pub convert_entities: bool,

    /// Optional default Laravel storage disk name for `save_async` (`disk` in PHP).
    #[env("PDF_DISK")]
    pub disk: Option<String>,

    /// Default paper size (`options.default_paper_size` in PHP). Default: `"a4"`.
    #[env("PDF_PAPER_SIZE", default = "a4")]
    pub default_paper_size: String,

    /// Default paper orientation (`options.default_paper_orientation` in PHP). Default: `"portrait"`.
    #[env("PDF_PAPER_ORIENTATION", default = "portrait")]
    pub default_paper_orientation: String,

    /// Default CSS font family (`options.default_font` in PHP). Default: `"serif"`.
    #[env("PDF_DEFAULT_FONT", default = "serif")]
    pub default_font: String,

    /// Default CSS media type (`options.default_media_type` in PHP). Default: `"screen"`.
    #[env("PDF_MEDIA_TYPE", default = "screen")]
    pub default_media_type: String,

    /// Pixels per inch (`options.dpi` in PHP). Default: `96.0`.
    #[env("PDF_DPI", default = 96.0)]
    pub dpi: f64,

    /// Normal line-height multiplier (`options.font_height_ratio` in PHP). Default: `1.1`.
    #[env("PDF_FONT_HEIGHT_RATIO", default = 1.1)]
    pub font_height_ratio: f64,

    /// Enable font subsetting when supported (`options.enable_font_subsetting` in PHP). Default: `false`.
    #[env("PDF_FONT_SUBSETTING", default = false)]
    pub enable_font_subsetting: bool,

    /// Opt in to remote HTTP(S) asset fetching (`options.enable_remote` in PHP). Default: `false`.
    #[env("PDF_ENABLE_REMOTE", default = false)]
    pub enable_remote: bool,

    /// Comma-separated allowlist of remote hostnames (`options.allowed_remote_hosts` in PHP).
    #[env(with = hosts_from_env)]
    pub allowed_remote_hosts: Vec<String>,

    /// Local directory roots confining file reads (`options.chroot` in PHP). Empty denies all local reads.
    #[env(with = chroot_from_env)]
    pub chroot: Vec<PathBuf>,

    /// Font directories scanned for TrueType/OpenType faces (`options.font_dir` in PHP).
    #[env(with = font_dirs_from_env)]
    pub font_dirs: Vec<PathBuf>,

    /// Emit heading-based PDF bookmarks/outlines (port extension). Default: `false`.
    #[env("PDF_ENABLE_OUTLINE", default = false)]
    pub enable_outline: bool,
}

fn hosts_from_env(env: &Env) -> Option<Vec<String>> {
    let raw: String = env.get("PDF_ALLOWED_REMOTE_HOSTS")?;
    let hosts: Vec<String> = raw
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .collect();
    Some(hosts)
}

fn chroot_from_env(env: &Env) -> Option<Vec<PathBuf>> {
    paths_from_var(env, "PDF_CHROOT")
}

fn font_dirs_from_env(env: &Env) -> Option<Vec<PathBuf>> {
    paths_from_var(env, "PDF_FONT_DIRS")
}

fn paths_from_var(env: &Env, var: &str) -> Option<Vec<PathBuf>> {
    let raw: String = env.get(var)?;
    let paths: Vec<PathBuf> = std::env::split_paths(&raw)
        .filter(|p| !p.as_os_str().is_empty())
        .collect();
    Some(paths)
}

impl PdfConfig {
    /// Converts this Laravel configuration into core [`EngineOptions`], validating
    /// orientation, media type, DPI, and font height ratio.
    ///
    /// ```
    /// use laravel_rust_pdf::PdfConfig;
    ///
    /// let opts = PdfConfig::default().to_engine_options().expect("valid defaults");
    /// assert_eq!(opts.dpi, 96.0);
    /// assert_eq!(opts.default_paper_size.name(), Some("a4"));
    /// ```
    pub fn to_engine_options(&self) -> Result<EngineOptions> {
        let orientation = Orientation::parse(&self.default_paper_orientation)?;
        let media = MediaType::parse(&self.default_media_type)?;
        if !self.dpi.is_finite() || self.dpi <= 0.0 {
            return Err(PdfError::InvalidConfig(format!(
                "PDF_DPI must be positive, got {}",
                self.dpi
            )));
        }
        if !self.font_height_ratio.is_finite() || self.font_height_ratio <= 0.0 {
            return Err(PdfError::InvalidConfig(format!(
                "PDF_FONT_HEIGHT_RATIO must be positive, got {}",
                self.font_height_ratio
            )));
        }

        let mut opts = EngineOptions::default();
        opts.dpi = self.dpi;
        opts.default_font = self.default_font.clone();
        opts.default_media_type = media;
        opts.default_paper_size = PaperSize::named(self.default_paper_size.clone());
        opts.default_paper_orientation = orientation;
        opts.font_height_ratio = self.font_height_ratio;
        opts.enable_font_subsetting = self.enable_font_subsetting;
        opts.convert_entities = self.convert_entities;
        opts.enable_remote = self.enable_remote;
        opts.allowed_remote_hosts = self.allowed_remote_hosts.clone();
        opts.chroot = self.chroot.clone();
        opts.font_dirs = self.font_dirs.clone();
        opts.enable_outline = self.enable_outline;
        opts.show_warnings = self.show_warnings;
        Ok(opts)
    }
}

/// Laravel service provider registering [`PdfConfig`] and validating PDF settings at boot.
///
/// Corresponds to `Barryvdh\DomPDF\ServiceProvider` in PHP.
///
/// ```
/// use laravel::Application;
/// use laravel_rust_pdf::PdfServiceProvider;
///
/// let _builder = Application::configure().with_providers(|providers| {
///     providers.add(PdfServiceProvider);
/// });
/// ```
pub struct PdfServiceProvider;

impl ServiceProvider for PdfServiceProvider {
    fn config(&self, config: &mut Config, env: &Env) {
        config.discover(env!("CARGO_CRATE_NAME"), env);
    }

    async fn boot(&self, app: &Container) -> laravel::Result<()> {
        let cfg = app.config().section::<PdfConfig>();
        cfg.to_engine_options().map_err(|err| {
            laravel::abort_with(500, format!("invalid laravel-rust-pdf configuration: {err}"))
        })?;
        Ok(())
    }
}
