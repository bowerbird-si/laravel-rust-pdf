//! Compiled cookbook recipes backing `docs/cookbook.md` and `docs/home.toml`.

#![allow(clippy::expect_used, clippy::unwrap_used)]

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use common::PdfFacts;
use laravel::Application;
use laravel::http::{StatusCode, header};
use laravel::view::ViewData;
use laravel_rust_pdf::core::{validate_remote_url, validate_remote_url_with_addresses};
use laravel_rust_pdf::{
    BaseContext, DiagnosticKind, Document, EngineOptions, FontRegistration, HttpContext,
    MemoryResourceResolver, OptionValue, Orientation, OutputOptions, Pdf, PdfConfig, PdfError, PdfFactory,
    PdfServiceProvider, ResolvedResource, ResourceResolver, ViewRenderer,
};
use serde_json::{Map, Value, json};

fn unique_tmp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("laravel-rust-pdf-cookbook-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn recipe_invoice_with_page_numbers_and_metadata() -> laravel_rust_pdf::Result<()> {
    let html = r#"
        <!doctype html>
        <html>
          <head>
            <title>Invoice 2026-0042</title>
            <meta name="author" content="Billing Service">
            <style>
              @page {
                size: A4 portrait;
                margin: 56pt 42pt 56pt 42pt;
                @top-right {
                  content: "Invoice 2026-0042";
                  font-size: 9pt;
                  color: #555555;
                }
                @bottom-center {
                  content: "Page " counter(page) " of " counter(pages);
                  font-size: 9pt;
                  color: #555555;
                }
              }
              body { font-family: sans-serif; font-size: 10pt; }
              table { width: 100%; border-collapse: collapse; }
              th, td { border: 1pt solid #cccccc; padding: 6pt; text-align: left; }
              .page-break { page-break-before: always; }
            </style>
          </head>
          <body>
            <h1>Invoice 2026-0042</h1>
            <p>Total due: &euro;1,250.00</p>
            <table>
              <thead>
                <tr><th>Item</th><th>Qty</th><th>Amount</th></tr>
              </thead>
              <tbody>
                <tr><td>Hosting cluster</td><td>1</td><td>&euro;800.00</td></tr>
                <tr><td>Backup storage</td><td>3</td><td>&euro;450.00</td></tr>
              </tbody>
            </table>
            <div class="page-break">
              <h2>Payment Terms</h2>
              <p>Net 30 days from invoice date.</p>
            </div>
          </body>
        </html>
    "#;

    let mut pdf = Pdf::load_html(html);
    pdf.set_paper("a4", Orientation::Portrait)
        .add_info("Creator", "Billing Worker")?;

    // Render once, then override Title after render without re-running layout.
    let rendered = pdf.render_output(OutputOptions::default())?;
    assert_eq!(rendered.page_count, 2);
    assert!(rendered.diagnostics.is_empty());
    assert!((rendered.media_boxes[0].width() - 595.28).abs() < 0.02);

    let facts = PdfFacts::parse(&rendered.bytes);
    assert_eq!(
        facts.info.get("Title").map(String::as_str),
        Some("Invoice 2026-0042")
    );
    assert_eq!(
        facts.info.get("Author").map(String::as_str),
        Some("Billing Service")
    );
    assert_eq!(
        facts.info.get("Creator").map(String::as_str),
        Some("Billing Worker")
    );
    assert_eq!(facts.text_pages("Page 1 of 2"), vec![1]);
    assert_eq!(facts.text_pages("Page 2 of 2"), vec![2]);

    pdf.add_info("Title", "Invoice 2026-0042 (Final)")?;
    let updated = pdf.output()?;
    let updated_facts = PdfFacts::parse(&updated);
    assert_eq!(
        updated_facts.info.get("Title").map(String::as_str),
        Some("Invoice 2026-0042 (Final)")
    );
    Ok(())
}

#[test]
fn recipe_report_with_outlines_inline_svg_and_custom_paper() -> laravel_rust_pdf::Result<()> {
    let html = r##"
        <h1>Operations Overview</h1>
        <p>Quarterly uptime and throughput summary.</p>
        <svg width="160" height="40" viewBox="0 0 160 40">
          <rect x="0" y="0" width="160" height="40" fill="#eef6ff"/>
          <rect x="8" y="10" width="120" height="20" fill="#2563eb"/>
        </svg>
        <h2>Service Latency</h2>
        <p>Median response time stayed under 18 ms.</p>
        <h1 style="page-break-before: always">Appendix</h1>
        <p>Measurement methodology.</p>
    "##;

    let mut pdf = Pdf::load_html(html);
    pdf.set_paper_rect([0.0, 0.0, 420.0, 595.0], Orientation::Landscape)?
        .set_outline(true);

    let rendered = pdf.render_output(OutputOptions::default())?;
    assert_eq!(rendered.page_count, 2);
    assert_eq!(rendered.media_boxes[0].as_array(), [0.0, 0.0, 595.0, 420.0]);

    let facts = PdfFacts::parse(&rendered.bytes);
    assert!(facts.rgb_present([37, 99, 235]));
    assert_eq!(facts.outlines.len(), 3);
    assert!(
        facts
            .outlines
            .iter()
            .any(|o| o.title == "Operations Overview" && o.is_root_child)
    );
    assert!(facts.outlines.iter().any(|o| {
        o.title == "Service Latency" && o.parent_title.as_deref() == Some("Operations Overview")
    }));
    assert!(
        facts
            .outlines
            .iter()
            .any(|o| o.title == "Appendix" && o.dest_page == Some(2))
    );
    Ok(())
}

#[test]
fn recipe_confined_local_assets_and_custom_fonts() -> laravel_rust_pdf::Result<()> {
    let root = unique_tmp_dir("assets");
    fs::write(root.join("report.css"), "h1 { color: #196b38; }").expect("write css");
    fs::write(
        root.join("report.html"),
        "<link rel='stylesheet' href='report.css'><h1>Confined Report</h1><p style='font-family: BrandSans'>ČŁ€</p>",
    )
    .expect("write html");

    let mut cfg = PdfConfig::default();
    cfg.chroot = vec![root.clone()];

    let factory = PdfFactory::new(cfg);
    let mut pdf = factory.load_file(root.join("report.html").to_str().expect("utf8"))?;
    pdf.register_font(FontRegistration::new("BrandSans", common::font::test_font()));

    let bytes = pdf.output()?;
    let facts = PdfFacts::parse(&bytes);
    assert!(facts.rgb_present([25, 107, 56]));
    assert!(facts.embedded_font_with_unicode);
    assert_eq!(facts.text_pages("ČŁ€"), vec![1]);
    assert!(pdf.diagnostics().is_empty());

    // Missing optional assets record a diagnostic when warnings are off,
    // and escalate to PdfError::Warnings when set_warnings(true) is enabled.
    let mut strict = Pdf::load_html("<p>Doc</p><img src='missing.png' alt='Logo'>");
    let soft_bytes = strict.output()?;
    assert!(soft_bytes.starts_with(b"%PDF-1.7"));
    assert!(
        strict
            .diagnostics()
            .iter()
            .any(|d| d.kind == DiagnosticKind::Resource)
    );

    strict.set_warnings(true);
    assert!(matches!(strict.output(), Err(PdfError::Warnings(_))));

    // Embedded in-memory assets without touching the filesystem:
    let mut mem = MemoryResourceResolver::new();
    mem.insert("theme.css", b"p { color: #0b5394; }".to_vec());
    let mut embedded = Pdf::load_html("<link rel='stylesheet' href='theme.css'><p>In memory</p>");
    embedded.set_resolver(Arc::new(mem));
    let embedded_facts = PdfFacts::parse(&embedded.output()?);
    assert!(embedded_facts.rgb_present([11, 83, 148]));

    let _ = fs::remove_dir_all(&root);
    Ok(())
}

struct PolicyCheckedStubResolver;

impl ResourceResolver for PolicyCheckedStubResolver {
    fn resolve(
        &self,
        reference: &str,
        base: &BaseContext,
        options: &EngineOptions,
    ) -> laravel_rust_pdf::Result<ResolvedResource> {
        // Validate scheme, allowlist, port (80/443), DNS, and public IP ranges first.
        let (_url, _addrs) = validate_remote_url_with_addresses(reference, options)?;

        // A production resolver connects only to one of `_addrs` while sending `_url`'s
        // original host header and TLS SNI, enforcing `base.http_context.timeout_secs`,
        // `base.http_context.max_redirects`, and `options.limits.max_asset_bytes`.
        let _timeout = base.http_context.timeout_secs.unwrap_or(5);
        Err(PdfError::ResourceDenied(
            "stub resolver does not perform live network I/O".to_owned(),
        ))
    }
}

#[test]
fn recipe_ssrf_safe_custom_resolver_and_resource_limits() {
    // 1. Custom resolver policy enforcement: private/loopback and unlisted hosts are rejected.
    let mut cfg = PdfConfig::default();
    cfg.enable_remote = true;
    cfg.allowed_remote_hosts = vec!["127.0.0.1".to_owned(), "assets.example.invalid".to_owned()];

    let mut pdf = Pdf::try_with_config(cfg).expect("valid config");
    pdf.set_http_context(HttpContext::with_timeout_secs(3))
        .set_resolver(Arc::new(PolicyCheckedStubResolver))
        .set_warnings(true)
        .replace_html("<img src='http://127.0.0.1/internal.png'>");

    // Loopback is rejected even when listed in allowed_remote_hosts.
    assert!(matches!(
        validate_remote_url("http://127.0.0.1/internal.png", pdf.options()),
        Err(PdfError::ResourceDenied(_))
    ));
    assert!(matches!(pdf.output(), Err(PdfError::Warnings(_))));

    // 2. ResourceLimits budgets return explicit PdfError::LimitExceeded.
    let mut bounded = Pdf::load_html(
        "<p>Page 1</p><p style='page-break-before:always'>Page 2</p><p style='page-break-before:always'>Page 3</p>",
    );
    bounded.options_mut().limits.max_pages = 2;
    assert!(matches!(bounded.output(), Err(PdfError::LimitExceeded(_))));
}

#[laravel::test]
async fn recipe_laravel_views_http_responses_and_storage_disks() {
    let app = Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_env("PDF_PAPER_SIZE", "a4")
        .with_env("PDF_DISK", "public")
        .with_providers(|providers| {
            providers.add(PdfServiceProvider);
        })
        .with_views(|views, _| {
            views.namespace("billing", laravel::embed!("tests/views"));
        })
        .create();

    app.scope(async || {
        let fake_disk = laravel::storage::fake("public").expect("fake disk");

        let mut data = ViewData::new();
        data.insert("name", "2026-0042");
        let mut defaults = ViewData::new();
        defaults.insert("name", "draft");
        defaults.insert("suffix", "final");

        let factory = PdfFactory::from_app();
        let mut pdf = factory
            .load_view_with_merge("billing::report", data, defaults)
            .expect("render view");

        // Attachment download response with Unicode filename (RFC 6266 + RFC 8187) + Content-Length.
        let download = pdf.download(Some("Résumé 2026.pdf")).expect("download response");
        assert_eq!(download.status(), StatusCode::OK);
        assert_eq!(
            download
                .headers()
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok()),
            Some("application/pdf")
        );
        let disp = download
            .headers()
            .get(header::CONTENT_DISPOSITION)
            .and_then(|v| v.to_str().ok())
            .expect("Content-Disposition");
        assert!(disp.starts_with("attachment; filename=\"Resume 2026.pdf\"; filename*=utf-8''"));
        assert!(download.headers().contains_key(header::CONTENT_LENGTH));

        // Inline stream response defaults to document.pdf and omits Content-Length.
        let inline = pdf.stream(None).expect("stream response");
        assert_eq!(
            inline
                .headers()
                .get(header::CONTENT_DISPOSITION)
                .and_then(|v| v.to_str().ok()),
            Some("inline; filename=document.pdf")
        );
        assert!(!inline.headers().contains_key(header::CONTENT_LENGTH));

        // Header injection attempts are rejected cleanly.
        assert!(matches!(
            pdf.download(Some("bad\r\nname.pdf")),
            Err(PdfError::InvalidFilename(_))
        ));

        // Save to the configured default Laravel storage disk (PDF_DISK=exports).
        pdf.save_async("invoices/2026-0042.pdf", None)
            .await
            .expect("save to default disk");
        let stored = fake_disk
            .get("invoices/2026-0042.pdf")
            .await
            .expect("read saved PDF");
        let facts = PdfFacts::parse(&stored);
        assert_eq!(facts.text_pages("Report 2026-0042 final"), vec![1]);

        // Or save directly to a Disk handle.
        pdf.save_to_disk(&fake_disk, "invoices/copy.pdf")
            .await
            .expect("save_to_disk");
        assert!(fake_disk.get("invoices/copy.pdf").await.is_ok());
    })
    .await;
}

struct SimpleTemplateRenderer;

impl ViewRenderer for SimpleTemplateRenderer {
    fn render_view(&self, name: &str, data: &Map<String, Value>) -> laravel_rust_pdf::Result<String> {
        let heading = data.get("heading").and_then(Value::as_str).unwrap_or("Untitled");
        let status = data.get("status").and_then(Value::as_str).unwrap_or("draft");
        Ok(format!("<h1>{heading}</h1><p>Template: {name} ({status})</p>"))
    }
}

#[test]
fn recipe_custom_view_renderer_and_factory_isolation() -> laravel_rust_pdf::Result<()> {
    let factory = PdfFactory::new(PdfConfig::default());

    let mut data = Map::new();
    data.insert("heading".to_owned(), json!("Release Notes"));
    let mut merge_data = Map::new();
    merge_data.insert("heading".to_owned(), json!("Fallback"));
    merge_data.insert("status".to_owned(), json!("published"));

    let mut first =
        factory.load_view_with_renderer("notes.release", &data, &merge_data, &SimpleTemplateRenderer)?;
    first.set_paper("a4", Orientation::Landscape);

    // Every call to factory produces an independent document.
    let second = factory.make();
    assert_eq!(second.paper_orientation(), Orientation::Portrait);

    let facts = PdfFacts::parse(&first.output()?);
    assert_eq!(facts.text_pages("Release Notes"), vec![1]);
    assert_eq!(facts.text_pages("Template: notes.release (published)"), vec![1]);
    Ok(())
}

#[test]
fn recipe_core_engine_encoding_compression_and_unsupported() -> laravel_rust_pdf::Result<()> {
    // Framework-free Document defaults to US Letter (612 x 792 pt).
    let mut doc = Document::new();
    doc.load_html_bytes(b"<p>Caf\xe9 menu</p>", Some("ISO-8859-1"))?;

    let mut info = BTreeMap::new();
    info.insert("Title".to_owned(), "Menu".to_owned());
    info.insert("Subject".to_owned(), "Seasonal items".to_owned());
    doc.add_info_map(&info)?;

    let compressed = doc.output()?;
    let uncompressed = doc.output_with_options(OutputOptions::with_compression(false))?;
    assert!(compressed.starts_with(b"%PDF-1.7"));
    assert!(uncompressed.starts_with(b"%PDF-1.7"));
    assert!(
        compressed
            .windows(b"/FlateDecode".len())
            .any(|w| w == b"/FlateDecode")
    );
    assert!(
        !uncompressed
            .windows(b"/FlateDecode".len())
            .any(|w| w == b"/FlateDecode")
    );

    let facts = PdfFacts::parse(&compressed);
    assert_eq!(facts.text_pages("Café menu"), vec![1]);
    assert_eq!(facts.media_boxes_pt[0], [0.0, 0.0, 612.0, 792.0]);

    // Unsupported features return explicit errors instead of failing silently.
    assert!(matches!(
        doc.set_encryption("user", Some("owner"), &["print"]),
        Err(PdfError::Unsupported(_))
    ));
    assert!(matches!(
        doc.set_option("enable_php", OptionValue::Bool(true)),
        Err(PdfError::Unsupported(_))
    ));
    Ok(())
}
