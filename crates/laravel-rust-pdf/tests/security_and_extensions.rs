//! Security boundaries, resource quotas, document lifecycle, extensions, and Laravel integration tests.

#![allow(clippy::expect_used, clippy::unwrap_used)]

mod common;

use std::fs;
use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::Arc;

use common::PdfFacts;
use laravel::Application;
use laravel_rust_pdf::core::{is_public_ip, validate_remote_url};
use laravel_rust_pdf::{
    Document, EngineOptions, MemoryResourceResolver, OptionValue, Orientation, OutputOptions, Pdf, PdfConfig,
    PdfError, PdfFactory, PdfServiceProvider,
};

fn unique_tmp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("laravel-rust-pdf-sec-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn chroot_blocks_traversal_and_symlink_escapes() {
    let root = unique_tmp_dir("chroot");
    let jail = root.join("jail");
    let secret_dir = root.join("jail-sibling");
    fs::create_dir_all(&jail).expect("jail");
    fs::create_dir_all(&secret_dir).expect("secret");

    let allowed_file = jail.join("ok.html");
    let secret_file = secret_dir.join("secret.html");
    fs::write(&allowed_file, "<p>Allowed</p>").expect("write ok");
    fs::write(&secret_file, "<p>Secret</p>").expect("write secret");

    // Prefix-collision attack (`/tmp/.../jail-sibling` must NOT match `/tmp/.../jail`)
    let mut cfg = PdfConfig::default();
    cfg.chroot = vec![jail.clone()];
    let factory = PdfFactory::new(cfg);
    assert!(matches!(
        factory.load_file(secret_file.to_str().expect("utf8")),
        Err(PdfError::ResourceDenied(_))
    ));

    // Parent traversal attack (`jail/../jail-sibling/secret.html`)
    let traversal = format!("{}/../jail-sibling/secret.html", jail.display());
    assert!(matches!(
        factory.load_file(&traversal),
        Err(PdfError::ResourceDenied(_))
    ));

    // Symlink escape inside jail pointing outside jail
    #[cfg(unix)]
    {
        let link_path = jail.join("escape.html");
        std::os::unix::fs::symlink(&secret_file, &link_path).expect("symlink");
        assert!(matches!(
            factory.load_file(link_path.to_str().expect("utf8")),
            Err(PdfError::ResourceDenied(_))
        ));
    }

    // Empty chroot denies every local read
    let empty_cfg = PdfConfig::default();
    assert!(matches!(
        PdfFactory::new(empty_cfg).load_file(allowed_file.to_str().expect("utf8")),
        Err(PdfError::ResourceDenied(_))
    ));

    // Allowed file inside chroot succeeds
    let mut ok_pdf = factory
        .load_file(allowed_file.to_str().expect("utf8"))
        .expect("confined file allowed");
    let facts = PdfFacts::parse(&ok_pdf.output().expect("pdf"));
    assert_eq!(facts.text_pages("Allowed"), vec![1]);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn remote_policy_enforces_opt_in_allowlist_ports_and_public_ips() {
    let mut opts = EngineOptions::default();

    // Disabled by default
    assert!(matches!(
        validate_remote_url("https://example.com/logo.png", &opts),
        Err(PdfError::ResourceDenied(_))
    ));

    // Enabled without allowlist -> still denied
    opts.enable_remote = true;
    assert!(matches!(
        validate_remote_url("https://example.com/logo.png", &opts),
        Err(PdfError::ResourceDenied(_))
    ));

    // Non-matching host -> denied
    opts.allowed_remote_hosts = vec!["assets.example.invalid".to_owned()];
    assert!(matches!(
        validate_remote_url("https://other.example.invalid/logo.png", &opts),
        Err(PdfError::ResourceDenied(_))
    ));

    // Non-standard port -> denied
    assert!(matches!(
        validate_remote_url("https://assets.example.invalid:8443/logo.png", &opts),
        Err(PdfError::ResourceDenied(_))
    ));

    // Embedded credentials -> denied
    assert!(matches!(
        validate_remote_url("https://user:pass@assets.example.invalid/logo.png", &opts),
        Err(PdfError::ResourceDenied(_))
    ));

    // Loopback / private / link-local IPs -> always denied even if listed
    opts.allowed_remote_hosts = vec![
        "127.0.0.1".to_owned(),
        "10.0.0.1".to_owned(),
        "169.254.169.254".to_owned(),
        "[::1]".to_owned(),
    ];
    for blocked in [
        "http://127.0.0.1/secret",
        "http://10.0.0.1/internal",
        "http://169.254.169.254/latest/meta-data/",
        "http://[::1]/local",
    ] {
        assert!(
            matches!(
                validate_remote_url(blocked, &opts),
                Err(PdfError::ResourceDenied(_))
            ),
            "{blocked} must be denied"
        );
    }

    assert!(!is_public_ip("127.0.0.1".parse::<IpAddr>().expect("ip")));
    assert!(!is_public_ip("192.168.1.1".parse::<IpAddr>().expect("ip")));
    assert!(!is_public_ip("172.16.0.5".parse::<IpAddr>().expect("ip")));
    assert!(!is_public_ip("100.64.0.1".parse::<IpAddr>().expect("ip")));
    assert!(!is_public_ip("fe80::1".parse::<IpAddr>().expect("ip")));
    assert!(!is_public_ip("fc00::1".parse::<IpAddr>().expect("ip")));
    assert!(is_public_ip("93.184.216.34".parse::<IpAddr>().expect("ip")));
}

#[test]
fn resource_quotas_reject_oversized_html_nesting_pages_and_assets() {
    // 1. HTML size limit
    let mut doc = Document::new();
    doc.options_mut().limits.max_html_bytes = 32;
    doc.load_html("<p>This HTML string is clearly longer than thirty-two bytes.</p>");
    assert!(matches!(doc.render(), Err(PdfError::LimitExceeded(_))));

    // 2. Nesting depth limit
    let mut doc = Document::new();
    doc.options_mut().limits.max_nesting_depth = 6;
    let deep = format!("{}X{}", "<div>".repeat(12), "</div>".repeat(12));
    doc.load_html(deep);
    assert!(matches!(doc.render(), Err(PdfError::LimitExceeded(_))));

    // 3. Page count limit
    let mut doc = Document::new();
    doc.options_mut().limits.max_pages = 2;
    doc.load_html(
        "<p>1</p><p style='page-break-before:always'>2</p><p style='page-break-before:always'>3</p>",
    );
    assert!(matches!(doc.render(), Err(PdfError::LimitExceeded(_))));

    // 4. Asset request count limit
    let mut doc = Document::new();
    doc.options_mut().limits.max_asset_requests = 2;
    doc.load_html("<img src='a.png'><img src='b.png'><img src='c.png'>");
    assert!(matches!(doc.render(), Err(PdfError::LimitExceeded(_))));

    // 5. Decoded image memory budget
    let png_5x3 = base64::Engine::decode(
        &base64::engine::general_purpose::STANDARD,
        "iVBORw0KGgoAAAANSUhEUgAAAAUAAAADCAIAAADUVFKvAAAACXBIWXMAAA7EAAAOxAGVKw4bAAAAFElEQVQImWOUielgQAJMDKgAnQ8ALlQBBqE34D0AAAAASUVORK5CYII=",
    )
    .expect("valid png");
    let mut resolver = MemoryResourceResolver::new();
    resolver.insert("tiny.png", png_5x3);
    let mut doc = Document::new().with_resolver(Arc::new(resolver));
    // 5 * 3 * 4 = 60 decoded RGBA bytes -> cap at 32 bytes
    doc.options_mut().limits.max_decoded_image_bytes = 32;
    doc.load_html("<img src='tiny.png'>");
    assert!(matches!(doc.render(), Err(PdfError::LimitExceeded(_))));
}

#[test]
fn unsupported_features_return_explicit_errors() {
    let mut pdf = Pdf::load_html("<p>Secret</p>");
    assert!(matches!(
        pdf.set_encryption("user", Some("owner"), &["print"]),
        Err(PdfError::Unsupported(_))
    ));
    assert!(matches!(
        pdf.set_option("enable_php", OptionValue::Bool(true)),
        Err(PdfError::Unsupported(_))
    ));
    assert!(matches!(
        pdf.set_option("enable_html5_parser", OptionValue::Bool(false)),
        Err(PdfError::Unsupported(_))
    ));
    assert!(matches!(
        pdf.set_option("nonexistent_option_key", OptionValue::Bool(true)),
        Err(PdfError::InvalidConfig(_))
    ));
}

#[test]
fn heading_outlines_opt_in_extension() {
    let html =
        "<h1>Chapter One</h1><p>Intro</p><h2>Section 1.1</h2><h3>Subsection 1.1.1</h3><h1>Chapter Two</h1>";
    let mut pdf = Pdf::load_html(html);
    // Disabled by default
    let bytes_no_outline = pdf.output().expect("renders without outline");
    let facts_no_outline = PdfFacts::parse(&bytes_no_outline);
    assert!(facts_no_outline.outline_titles.is_empty());

    // Enabled explicitly
    pdf.set_outline(true);
    let bytes_outline = pdf.output().expect("renders with outline");
    let facts_outline = PdfFacts::parse(&bytes_outline);
    assert_eq!(facts_outline.outline_titles.len(), 4);
    assert!(facts_outline.outline_titles.contains(&"Chapter One".to_owned()));
    assert!(facts_outline.outline_titles.contains(&"Section 1.1".to_owned()));
    assert!(
        facts_outline
            .outline_titles
            .contains(&"Subsection 1.1.1".to_owned())
    );
    assert!(facts_outline.outline_titles.contains(&"Chapter Two".to_owned()));
}

#[test]
fn html_metadata_and_post_render_override_precedence() {
    let html = r#"
        <html><head>
            <title>HTML Title</title>
            <meta name="author" content="HTML Author">
            <meta name="description" content="HTML Subject">
            <meta name="keywords" content="rust, pdf">
        </head><body><p>Body</p></body></html>
    "#;
    let mut pdf = Pdf::load_html(html);
    pdf.add_info("Title", "Pre-render Title").expect("add_info");
    pdf.render().expect("render");

    // HTML metadata overrides pre-render add_info
    let first_bytes = pdf.output().expect("output");
    let first_facts = PdfFacts::parse(&first_bytes);
    assert_eq!(
        first_facts.info.get("Title").map(String::as_str),
        Some("HTML Title")
    );
    assert_eq!(
        first_facts.info.get("Author").map(String::as_str),
        Some("HTML Author")
    );
    assert_eq!(
        first_facts.info.get("Subject").map(String::as_str),
        Some("HTML Subject")
    );
    assert_eq!(
        first_facts.info.get("Keywords").map(String::as_str),
        Some("rust, pdf")
    );
    assert_eq!(
        first_facts.info.get("Producer").map(String::as_str),
        Some("laravel-rust-pdf")
    );

    // Post-render add_info overrides HTML metadata for serialization
    pdf.add_info("Title", "Post-render Override").expect("override");
    let second_bytes = pdf.output().expect("output after override");
    let second_facts = PdfFacts::parse(&second_bytes);
    assert_eq!(
        second_facts.info.get("Title").map(String::as_str),
        Some("Post-render Override")
    );
}

#[test]
fn lifecycle_empty_no_source_encoding_and_cache_invalidation() {
    // No source loaded -> NoSourceLoaded
    let mut empty = Pdf::new();
    assert!(matches!(empty.render(), Err(PdfError::NoSourceLoaded)));
    assert!(matches!(empty.output(), Err(PdfError::NoSourceLoaded)));

    // Empty HTML string -> valid 1-page blank PDF
    let mut blank = Pdf::load_html("");
    let blank_facts = PdfFacts::parse(&blank.output().expect("blank pdf"));
    assert!(blank_facts.header_valid);
    assert_eq!(blank_facts.page_count, 1);

    // Explicit encoding decoding & rejection
    let latin1_bytes = b"<p>Caf\xe9</p>";
    let mut latin1_pdf = Pdf::load_html_bytes(latin1_bytes, Some("ISO-8859-1")).expect("latin1");
    let latin1_facts = PdfFacts::parse(&latin1_pdf.output().expect("pdf"));
    assert_eq!(latin1_facts.text_pages("Café"), vec![1]);
    assert!(matches!(
        Pdf::load_html_bytes(b"<p>x</p>", Some("no-such-charset")),
        Err(PdfError::UnsupportedEncoding(_))
    ));

    // Cache reuse and invalidation on paper change
    let mut pdf = Pdf::load_html("<p>Cached</p>");
    let first = pdf.output().expect("first");
    let second = pdf.output().expect("cached");
    assert_eq!(first, second);

    pdf.set_paper("a4", Orientation::Landscape);
    let rotated = pdf
        .output_with_options(OutputOptions::default())
        .expect("rotated");
    assert_ne!(first, rotated);
    let rot_facts = PdfFacts::parse(&rotated);
    assert!((rot_facts.media_boxes_pt[0][2] - 841.89).abs() < 0.02);
    assert!((rot_facts.media_boxes_pt[0][3] - 595.28).abs() < 0.02);
}

#[test]
fn custom_non_zero_origin_landscape_rotates_around_origin() {
    let mut pdf = Pdf::load_html("<p>Origin</p>");
    pdf.set_paper_rect([12.0, 24.0, 312.0, 424.0], Orientation::Landscape)
        .expect("valid rect");
    let facts = PdfFacts::parse(&pdf.output().expect("pdf"));
    // Width=300, Height=400 -> rotated around (12, 24) => [12, 24, 412, 324]
    assert_eq!(facts.media_boxes_pt[0], [12.0, 24.0, 412.0, 324.0]);

    // Inverted or non-finite custom rectangles rejected
    assert!(
        pdf.set_paper_rect([100.0, 0.0, 100.0, 200.0], Orientation::Portrait)
            .is_err()
    );
    assert!(
        pdf.set_paper_rect([0.0, 0.0, f64::NAN, 200.0], Orientation::Portrait)
            .is_err()
    );
}

#[laravel::test]
async fn service_provider_boots_with_default_config() {
    let app = Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_providers(|providers| {
            providers.add(PdfServiceProvider);
        })
        .create();
    app.boot()
        .await
        .expect("application boots with PdfServiceProvider");
    let cfg = app.config().section::<PdfConfig>();
    assert_eq!(cfg.default_paper_size, "a4");
    assert_eq!(cfg.default_paper_orientation, "portrait");
    assert!(!cfg.enable_remote);

    // Invalid orientation rejected at boot
    let bad_app = Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_env("PDF_PAPER_ORIENTATION", "diagonal")
        .with_providers(|providers| {
            providers.add(PdfServiceProvider);
        })
        .create();
    assert!(bad_app.boot().await.is_err());
}

#[laravel::test]
async fn load_view_renders_minijinja_template_with_merge_data() {
    let app = Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_providers(|providers| {
            providers.add(PdfServiceProvider);
        })
        .with_views(|views, _| {
            views.namespace("pdf-test", laravel::embed!("tests/views"));
        })
        .create();

    app.scope(async || {
        let mut data = laravel::view::ViewData::new();
        data.insert("name", "Sample");
        let mut merge_data = laravel::view::ViewData::new();
        merge_data.insert("name", "Default");
        merge_data.insert("suffix", "record");
        let mut pdf =
            Pdf::load_view_with_merge("pdf-test::report", data, merge_data).expect("renders MiniJinja view");
        let bytes = pdf.output().expect("produces PDF");
        let facts = PdfFacts::parse(&bytes);
        assert!(facts.header_valid);
        assert_eq!(facts.text_pages("Report Sample record"), vec![1]);
    })
    .await;
}
