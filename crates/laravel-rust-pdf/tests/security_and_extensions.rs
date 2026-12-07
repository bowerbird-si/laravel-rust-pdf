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
    DispositionKind, Document, EngineOptions, FontRegistration, MemoryResourceResolver, OptionValue,
    Orientation, OutputOptions, Pdf, PdfConfig, PdfError, PdfFactory, PdfServiceProvider,
    content_disposition,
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

    // Matching the allowlist is not enough when DNS cannot resolve the host.
    assert!(matches!(
        validate_remote_url("https://assets.example.invalid/logo.png", &opts),
        Err(PdfError::ResourceDenied(ref message)) if message.contains("could not be resolved")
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
fn special_address_ranges_are_not_public_unicast() {
    for ip in [
        "0.1.2.3",
        "100.64.0.1",
        "100.127.255.255",
        "192.0.0.9",
        "192.0.2.1",
        "192.31.196.1",
        "192.52.193.1",
        "192.88.99.1",
        "192.175.48.1",
        "198.18.0.1",
        "198.19.255.255",
        "198.51.100.1",
        "203.0.113.1",
        "224.0.0.1",
        "240.0.0.1",
        "255.255.255.255",
        "::",
        "::1",
        "::8.8.8.8",
        "::ffff:127.0.0.1",
        "::ffff:192.0.2.1",
        "64:ff9b::808:808",
        "64:ff9b:1::808:808",
        "100::1",
        "2001::1",
        "2001:2::1",
        "2001:10::1",
        "2001:20::1",
        "2001:db8::1",
        "2002:808:808::1",
        "2620:4f:8000::1",
        "3fff::1",
        "3fff:fff::1",
        "::ffff:8.8.8.8",
        "ff00::1",
    ] {
        assert!(!is_public_ip(ip.parse().expect("special address")), "{ip}");
    }
    for ip in [
        "8.8.8.8",
        "100.63.255.255",
        "100.128.0.0",
        "198.20.0.0",
        "2001:4860:4860::8888",
        "2606:4700:4700::1111",
    ] {
        assert!(is_public_ip(ip.parse().expect("public address")), "{ip}");
    }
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
    let html = "<h1>Chapter One</h1><p>Intro</p><h2>Section 1.1</h2><h3>Subsection 1.1.1</h3><h2>Section 1.2</h2><h1 style='page-break-before:always'>Chapter Two</h1>";
    let mut pdf = Pdf::load_html(html);
    // Disabled by default
    let bytes_no_outline = pdf.output().expect("renders without outline");
    let facts_no_outline = PdfFacts::parse(&bytes_no_outline);
    assert!(facts_no_outline.outline_titles.is_empty());

    // Enabled explicitly
    pdf.set_outline(true);
    let bytes_outline = pdf.output().expect("renders with outline");
    let facts_outline = PdfFacts::parse(&bytes_outline);
    let outlines = &facts_outline.outlines;
    let item = |name| {
        outlines
            .iter()
            .find(|item| item.title == name)
            .expect("outline heading")
    };
    assert_eq!(outlines.len(), 5);
    assert!(item("Chapter One").is_root_child);
    assert!(item("Chapter Two").is_root_child);
    assert_eq!(
        item("Chapter One").first_child_title.as_deref(),
        Some("Section 1.1")
    );
    assert_eq!(item("Chapter One").next_title.as_deref(), Some("Chapter Two"));
    assert_eq!(item("Section 1.1").parent_title.as_deref(), Some("Chapter One"));
    assert_eq!(
        item("Section 1.1").first_child_title.as_deref(),
        Some("Subsection 1.1.1")
    );
    assert_eq!(item("Section 1.1").next_title.as_deref(), Some("Section 1.2"));
    assert_eq!(
        item("Subsection 1.1.1").parent_title.as_deref(),
        Some("Section 1.1")
    );
    assert_eq!(item("Section 1.2").parent_title.as_deref(), Some("Chapter One"));
    for entry in outlines {
        let page = if entry.title == "Chapter Two" { 2 } else { 1 };
        assert_eq!(entry.dest_page, Some(page), "{}", entry.title);
        let [x, y] = entry.dest_position.expect("XYZ destination");
        let [left, bottom, right, top] = facts_outline.media_boxes_pt[page - 1];
        assert!((left..=right).contains(&x) && (bottom..=top).contains(&y));
    }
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

#[test]
fn construction_limits_apply_to_html_nodes_attributes_and_payload() {
    let mut doc = Document::new();
    doc.options_mut().limits.max_html_nodes = 7;
    doc.load_html("<span>x</span><template><svg><g/></svg></template>");
    assert!(matches!(doc.render(), Err(PdfError::LimitExceeded(ref msg)) if msg.contains("node count")));

    let mut doc = Document::new();
    doc.options_mut().limits.max_html_attributes = 1;
    doc.load_html("<html lang=en><head></head><body><html dir=ltr>");
    assert!(matches!(doc.render(), Err(PdfError::LimitExceeded(ref msg)) if msg.contains("attribute count")));
    doc.load_html("<p id=x class=y>body</p>");
    assert!(matches!(doc.render(), Err(PdfError::LimitExceeded(ref msg)) if msg.contains("attribute count")));

    let mut doc = Document::new();
    doc.options_mut().limits.max_html_payload_bytes = 12;
    doc.load_html("<p title='four'>sixteen letters</p>");
    assert!(matches!(doc.render(), Err(PdfError::LimitExceeded(ref msg)) if msg.contains("payload")));
    doc.load_html("<p title='four'>abc</p>");
    assert!(doc.output().is_ok());
}

#[test]
fn stylesheet_rule_budget_is_aggregate_and_checks_nested_blocks() {
    let mut doc = Document::new();
    doc.options_mut().limits.max_css_rules = 2;
    doc.load_html("<style>p{color:red}</style><style>p{color:blue}p{color:green}</style><p>Text</p>");
    assert!(matches!(doc.render(), Err(PdfError::LimitExceeded(ref msg)) if msg.contains("CSS rule")));
    doc.options_mut().limits.max_css_depth = 2;
    doc.load_html("<style>@media print { @media all { p { color: red } } }</style><p>Text</p>");
    assert!(matches!(doc.render(), Err(PdfError::LimitExceeded(ref msg)) if msg.contains("CSS block")));
}

#[test]
fn svg_checks_xml_and_path_budgets_and_converted_dimensions() {
    let mut doc = Document::new();
    let malformed = "<svg width='10' height='10'><path d='M1 1L4 5ZZz 1'/></svg>";
    doc.load_html(malformed);
    assert!(doc.output().is_ok());
    doc.options_mut().limits.max_path_ops = 4;
    assert!(matches!(doc.render(), Err(PdfError::LimitExceeded(ref msg)) if msg.contains("path operation")));
    doc.load_html("<svg width='10' height='10'><path d='M1 1L4 5'/><path d='M1 1L4 5Z'/></svg>");
    assert!(matches!(doc.render(), Err(PdfError::LimitExceeded(ref msg)) if msg.contains("path operation")));

    let mut doc = Document::new();
    doc.options_mut().limits.max_asset_bytes = 20;
    doc.load_html(malformed);
    assert!(matches!(doc.render(), Err(PdfError::LimitExceeded(ref msg)) if msg.contains("SVG input")));
    doc.options_mut().limits.max_asset_bytes = 8192;
    doc.options_mut().limits.max_svg_nodes = 3;
    doc.load_html("<svg><g><g/></g></svg>");
    assert!(matches!(doc.render(), Err(PdfError::LimitExceeded(ref msg)) if msg.contains("XML node count")));

    let mut resolver = MemoryResourceResolver::new();
    resolver.insert("depth.svg", b"<svg><defs><g><g/></g></defs></svg>".to_vec());
    let mut doc = Document::new().with_resolver(Arc::new(resolver));
    doc.load_html("<img src='depth.svg'>");
    doc.options_mut().limits.max_nesting_depth = 3;
    assert!(matches!(doc.render(), Err(PdfError::LimitExceeded(ref msg)) if msg.contains("SVG XML nesting")));

    let mut doc = Document::new();
    doc.options_mut().limits.max_svg_dim = 100;
    for svg in [
        "<svg width='1e308in' height='10'/>",
        "<svg width='NaN' height='10'/>",
        "<svg width='0' height='10'/>",
        "<svg width='10' height='10' viewBox='0 0 101 10'/>",
    ] {
        doc.load_html(svg);
        assert!(matches!(doc.render(), Err(PdfError::LimitExceeded(_))), "{svg}");
    }
}

#[test]
fn svg_rejects_depth_before_parsing_the_tree() {
    let mut resolver = MemoryResourceResolver::new();
    // An unclosed document would fail XML parsing. The depth limit must take precedence.
    let deep = format!("<svg>{}", "<g>".repeat(512));
    resolver.insert("deep.svg", deep.into_bytes());
    resolver.insert(
        "shallow.svg",
        br#"<?xml version="1.0"?><svg><?hint <g >?><g title="> /">
        <![CDATA[<fake><deep>]]><!-- <fake><deep> --><rect width="10" height="10"/>
        <rect width="10" height="10"/></g></svg>"#
            .to_vec(),
    );
    let mut doc = Document::new().with_resolver(Arc::new(resolver));
    doc.options_mut().limits.max_nesting_depth = 3;
    doc.load_html("<img src=deep.svg>");
    assert!(matches!(doc.render(), Err(PdfError::LimitExceeded(ref msg)) if msg.contains("SVG XML nesting")));
    doc.load_html("<img src=shallow.svg>");
    assert!(doc.output().is_ok());
    assert!(doc.diagnostics().is_empty(), "{:?}", doc.diagnostics());
}

#[test]
fn html_depth_is_checked_during_construction() {
    // The depth quota must fire before the node quota later in the input.
    let mut doc = Document::new();
    doc.options_mut().limits.max_nesting_depth = 8;
    doc.options_mut().limits.max_html_nodes = 32;
    for tag in ["div", "template"] {
        doc.load_html(format!(
            "{}X{}",
            format!("<{tag}>").repeat(512),
            format!("</{tag}>").repeat(512)
        ));
        assert!(
            matches!(doc.render(), Err(PdfError::LimitExceeded(ref msg)) if msg.contains("HTML element nesting"))
        );
    }
}

#[test]
fn oversized_wrapped_and_preformatted_text_respect_layout_budgets() {
    let mut doc = Document::new();
    doc.options_mut().limits.max_pages = 1;
    doc.load_html(format!(
        "<div style='width:20pt'>{}</div>",
        "word ".repeat(100_000)
    ));
    assert!(matches!(doc.render(), Err(PdfError::LimitExceeded(ref msg)) if msg.contains("page count")));

    let mut doc = Document::new();
    doc.options_mut().limits.max_draw_ops = 2;
    doc.load_html(format!("<pre>{}</pre>", "line\n".repeat(100_000)));
    assert!(matches!(doc.render(), Err(PdfError::LimitExceeded(ref msg)) if msg.contains("drawing")));

    // Blank lines are still layout work, including during table measurement.
    doc.load_html(format!(
        "<table><tr><td><pre>{}</pre></td></tr></table>",
        "\n".repeat(100_000)
    ));
    assert!(
        matches!(doc.render(), Err(PdfError::LimitExceeded(ref msg)) if msg.contains("layout line work"))
    );
}

#[test]
fn long_descendant_selectors_match_without_combinatorial_search() {
    let ancestors = "div ".repeat(20);
    let mut doc = Document::new();
    doc.load_html(format!(
        "<style>article > {ancestors}span {{color: #196b38}}          section > {ancestors}span {{color: red}}</style>         <article>{}<span>Matched</span>{}</article>",
        "<div>".repeat(36), "</div>".repeat(36)
    ));
    let facts = PdfFacts::parse(&doc.output().expect("bounded selector matching"));
    assert!(facts.rgb_present([25, 107, 56]));
    assert!(!facts.rgb_present([255, 0, 0]));
}

#[test]
fn tables_check_individual_spans_and_aggregate_columns_and_cells() {
    for span in [
        "colspan='999999'",
        "rowspan='999999'",
        "colspan='9999999999999999999999999'",
    ] {
        let mut doc = Document::new();
        doc.load_html(format!("<table><tr><td {span}>Cell</td></tr></table>"));
        assert!(matches!(doc.render(), Err(PdfError::LimitExceeded(ref msg)) if msg.contains("table span")));
    }
    for cells in [
        "<td colspan=128>A</td>".repeat(9),
        "<td colspan=128 rowspan=128>A</td>".repeat(7),
    ] {
        let mut doc = Document::new();
        doc.load_html(format!("<table><tr>{cells}</tr></table>"));
        assert!(matches!(doc.render(), Err(PdfError::LimitExceeded(_))));
    }
    let mut doc = Document::new();
    doc.load_html("<table><colgroup><col span=999999></colgroup><tr><td>Cell</td></tr></table>");
    assert!(matches!(doc.render(), Err(PdfError::LimitExceeded(_))));
}

#[test]
fn pdf_checks_draw_and_encoded_output_budgets() {
    let mut doc = Document::new();
    doc.load_html("<div style='background: red; border: 1px solid blue'>Text</div>");
    doc.options_mut().limits.max_draw_ops = 2;
    assert!(matches!(doc.render(), Err(PdfError::LimitExceeded(ref msg)) if msg.contains("drawing")));

    for compress in [true, false] {
        let mut doc = Document::new();
        doc.load_html("<p>First</p><p style='page-break-before:always'>Second</p>");
        let output = OutputOptions::with_compression(compress);
        let full = doc.output_with_options(output).expect("unlimited PDF");
        doc.options_mut().limits.max_output_bytes = full.len() - 1;
        assert!(matches!(
            doc.output_with_options(output),
            Err(PdfError::LimitExceeded(_))
        ));
        doc.options_mut().limits.max_output_bytes = 20;
        assert!(matches!(
            doc.output_with_options(output),
            Err(PdfError::LimitExceeded(_))
        ));
    }
}

#[test]
fn stylesheet_bases_and_imports_follow_document_cascade() {
    let root = unique_tmp_dir("stylesheet-order");
    let styles = root.join("css");
    let nested = styles.join("nested");
    fs::create_dir_all(nested.join("fonts")).expect("create stylesheet dirs");
    fs::write(
        styles.join("first.css"),
        "@import 'nested/import.css'; .local {color: #07539b} .last {color: red}",
    )
    .expect("first");
    fs::write(
        nested.join("import.css"),
        "@import 'deeper.css'; .import {color: #1a693e} .local {color:red}",
    )
    .expect("import");
    fs::write(
        nested.join("deeper.css"),
        "@font-face{font-family: Export; src: url('fonts/test.ttf')} .import {color:red}",
    )
    .expect("deep");
    fs::write(nested.join("fonts/test.ttf"), common::font::test_font()).expect("font");
    fs::write(
        styles.join("last.css"),
        ".last {color: #df5313} .inline {color:red}",
    )
    .expect("last");
    let mut doc = Document::new();
    doc.options_mut().chroot = vec![root.clone()];
    doc.set_base_path(root.to_string_lossy());
    doc.load_html(
        "<style>.last {color:red}</style><link rel=stylesheet href=css/first.css>         <link rel=stylesheet href=css/last.css><style>.inline {color: #6a35a1}</style>         <p class=import>Import wins</p><p class=local>Importer wins</p><p class=last>Last link wins</p>         <p class=inline>Inline wins</p><p style='font-family: Export'>ČŁ€</p>",
    );
    let facts = PdfFacts::parse(&doc.output().expect("PDF with resolved font"));
    assert!(doc.diagnostics().is_empty(), "{:?}", doc.diagnostics());
    for color in [[26, 105, 62], [7, 83, 155], [223, 83, 19], [106, 53, 161]] {
        assert!(facts.rgb_present(color), "{color:?}");
    }
    assert!(!facts.rgb_present([255, 0, 0]));
    assert!(facts.embedded_font_with_unicode);
    assert_eq!(facts.text_pages("ČŁ€"), vec![1]);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn memory_stylesheets_normalize_parent_imports_and_load_shared_rules_once() {
    let mut resolver = MemoryResourceResolver::new();
    for (name, value) in [
        (
            "styles/theme.css",
            r#"@import "../shared/base.css"; @import "./override.css";"#,
        ),
        (
            "styles/./override.css",
            "@import '../shared/./base.css'; p {color: blue}",
        ),
        ("shared/base.css", "@import '../styles/theme.css'; p {color: red}"),
    ] {
        resolver.insert(name, value.as_bytes().to_vec());
    }
    let mut doc = Document::new().with_resolver(Arc::new(resolver));
    // The cycle, diamond, and repeated link must not consume extra CSS rules.
    doc.options_mut().limits.max_css_rules = 6;
    doc.load_html("<link rel=stylesheet href=styles/theme.css><link rel=stylesheet href=./shared/base.css><p>Styled</p>");
    let facts = PdfFacts::parse(&doc.output().expect("normalized stylesheet imports"));
    assert!(doc.diagnostics().is_empty(), "{:?}", doc.diagnostics());
    assert!(facts.rgb_present([0, 0, 255]));
    assert!(
        matches!(doc.load_file("../shared/base.css"), Err(PdfError::ResourceDenied(ref msg)) if msg.contains("memory root"))
    );
}

#[test]
fn document_reuse_does_not_inherit_the_previous_file_base() {
    let mut resolver = MemoryResourceResolver::new();
    for (name, value) in [
        (
            "one/page.html",
            "<link rel=stylesheet href=style.css><p>First</p>",
        ),
        (
            "two/page.html",
            "<link rel=stylesheet href=style.css><p>Second</p>",
        ),
        ("one/style.css", "p {color: red}"),
        ("two/style.css", "p {color: blue}"),
        ("style.css", "p {color: green}"),
    ] {
        resolver.insert(name, value.as_bytes().to_vec());
    }
    let mut doc = Document::new().with_resolver(Arc::new(resolver));
    doc.load_file("one/page.html").expect("first source");
    assert_eq!(doc.base_path(), Some("one"));
    assert!(PdfFacts::parse(&doc.output().expect("first PDF")).rgb_present([255, 0, 0]));
    doc.load_file("two/page.html")
        .expect("second source from default base");
    assert_eq!(doc.base_path(), Some("two"));
    assert!(PdfFacts::parse(&doc.output().expect("second PDF")).rgb_present([0, 0, 255]));
    doc.load_html("<link rel=stylesheet href=style.css><p>Third</p>");
    assert_eq!(doc.base_path(), None);
    assert!(PdfFacts::parse(&doc.output().expect("third PDF")).rgb_present([0, 128, 0]));
    doc.set_base_path("one");
    doc.load_html("<link rel=stylesheet href=style.css><p>Explicit base</p>");
    assert_eq!(doc.base_path(), Some("one"));
    assert!(PdfFacts::parse(&doc.output().expect("explicit base PDF")).rgb_present([255, 0, 0]));
}

#[test]
fn font_directory_limits_and_unreadable_embedding_permissions() {
    let root = unique_tmp_dir("fonts");
    let font_path = root.join("face.ttf");
    let mut doc = Document::new();
    doc.options_mut().font_dirs = vec![root.clone()];
    doc.load_html("<p style='font-family:Synthetic Export'>ČŁ€</p>");

    fs::write(&font_path, common::font::test_font()).expect("valid font");
    doc.options_mut().limits.max_font_dir_entries = 0;
    assert!(matches!(doc.render(), Err(PdfError::LimitExceeded(ref msg)) if msg.contains("directory entry")));
    doc.options_mut().limits.max_font_dir_entries = 1;
    doc.options_mut().limits.max_asset_bytes = 32;
    assert!(matches!(doc.render(), Err(PdfError::LimitExceeded(ref msg)) if msg.contains("directory font")));

    doc.options_mut().limits.max_asset_bytes = 8192;
    assert!(PdfFacts::parse(&doc.output().expect("valid font")).embedded_font_with_unicode);
    doc.load_html("<p style='font-family:Synthetic Export'>ŁČ</p>");
    assert_eq!(
        PdfFacts::parse(&doc.output().expect("cached font")).text_pages("ŁČ"),
        vec![1]
    );
    let mut truncated_version_five = vec![0; 78];
    truncated_version_five[1] = 5;
    for malformed in [vec![0; 8], truncated_version_five] {
        fs::write(&font_path, common::font::font_with_os2(malformed)).expect("short OS/2");
        doc.load_html("<p style='font-family:Synthetic Export'>ČŁ</p>");
        let facts = PdfFacts::parse(&doc.output().expect("PDF with fallback"));
        assert!(!facts.embedded_font_with_unicode);
        assert!(
            doc.diagnostics()
                .iter()
                .any(|d| d.message.contains("unreadable OS/2"))
        );
    }

    #[cfg(unix)]
    {
        fs::remove_file(&font_path).expect("remove original");
        let outside = unique_tmp_dir("fonts-outside");
        let target = outside.join("outside.ttf");
        fs::write(&target, common::font::test_font()).expect("outside font");
        std::os::unix::fs::symlink(&target, &font_path).expect("link outside");
        doc.load_html("<p style='font-family:Synthetic Export'>ČŁ</p>");
        assert!(!PdfFacts::parse(&doc.output().expect("PDF")).embedded_font_with_unicode);
        let _ = fs::remove_dir_all(&outside);
    }

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn truetype_fonts_without_os2_are_not_embedded() {
    let mut doc = Document::new();
    doc.register_font(FontRegistration::new(
        "No Permissions",
        common::font::font_without_os2(),
    ));
    doc.load_html("<p style='font-family: No Permissions'>No embedding</p>");
    let facts = PdfFacts::parse(&doc.output().expect("PDF with fallback"));
    assert!(!facts.embedded_font_with_unicode);
    assert!(
        doc.diagnostics()
            .iter()
            .any(|d| d.message.contains("missing OS/2"))
    );
}

#[test]
fn public_config_api_surfaces_errors_and_preserves_warning_escalation() {
    let mut config = PdfConfig::default();
    config.dpi = f64::NAN;
    config.show_warnings = true;
    assert!(matches!(
        Pdf::try_with_config(config.clone()),
        Err(PdfError::InvalidConfig(_))
    ));
    let mut pdf = Pdf::with_config(config);
    pdf.replace_html("<img src='missing.png'>");
    assert!(matches!(pdf.output(), Err(PdfError::InvalidConfig(_))));

    let mut config = PdfConfig::default();
    config.show_warnings = true;
    let mut pdf = Pdf::try_with_config(config).expect("valid config");
    pdf.replace_html("<img src='missing.png'>");
    assert!(matches!(pdf.output(), Err(PdfError::Warnings(_))));
}

#[test]
fn bookstack_callout_paints_background_and_stroke() {
    let mut pdf = Pdf::load_html(
        "<blockquote class='callout' style='background-color:#edf6ff;border-left:4pt solid #2563eb;padding:10pt'>         <strong>Note:</strong> Reference material</blockquote>",
    );
    let facts = PdfFacts::parse(&pdf.output().expect("callout PDF"));
    assert_eq!(facts.text_pages("Note: Reference material"), vec![1]);
    let paint = &facts.page_graphics[0];
    assert!(
        paint
            .windows(3)
            .any(|ops| ops[0].ends_with(" rg") && ops[1].ends_with(" re") && ops[2] == "f"),
        "{paint:?}"
    );
    assert!(
        paint.windows(5).any(|ops| ops[0].ends_with(" RG")
            && ops[1] == "4 w"
            && ops[2].ends_with(" m")
            && ops[3].ends_with(" l")
            && ops[4] == "S"),
        "{paint:?}"
    );
    assert!(facts.rgb_present([237, 246, 255]));
    assert!(facts.rgb_present([37, 99, 235]));
}

#[test]
fn non_winansi_text_uses_embedded_font_and_survives_pdf_extraction() {
    let mut pdf = Pdf::load_html("<p style='font-family:Synthetic Export'>ČŁ€</p>");
    pdf.register_font(FontRegistration::new(
        "Synthetic Export",
        common::font::test_font(),
    ));
    let facts = PdfFacts::parse(&pdf.output().expect("PDF"));
    assert!(facts.embedded_font_with_unicode);
    assert_eq!(facts.text_pages("ČŁ€"), vec![1]);
}

#[test]
fn content_disposition_never_uses_dot_only_ascii_fallback() {
    for name in [".💡", "..💡", "..%", "💡"] {
        let header = content_disposition(DispositionKind::Attachment, name).expect("safe fallback");
        assert!(
            header.starts_with("attachment; filename=document.pdf; filename*="),
            "{header}"
        );
    }
}

#[cfg(unix)]
#[test]
fn stylesheet_image_and_css_font_reads_share_chroot_policy() {
    let root = unique_tmp_dir("confined-assets");
    let jail = root.join("jail");
    fs::create_dir(&jail).expect("jail");
    fs::write(root.join("font.ttf"), common::font::test_font()).expect("font");
    fs::write(root.join("style.css"), "p { color: red }").expect("style");
    fs::write(
        root.join("image.svg"),
        "<svg><rect width='4' height='4' fill='red'/></svg>",
    )
    .expect("image");
    for name in ["font.ttf", "style.css", "image.svg"] {
        std::os::unix::fs::symlink(root.join(name), jail.join(name)).expect("outside symlink");
    }
    let mut doc = Document::new();
    doc.options_mut().chroot = vec![jail.clone()];
    doc.set_base_path(jail.to_string_lossy());
    doc.load_html("<link rel=stylesheet href=style.css><style>                   @font-face { font-family: Escape; src: url(font.ttf) }                   </style><img src=image.svg><p style='font-family:Escape'>Test</p>");
    let facts = PdfFacts::parse(&doc.output().expect("fallback PDF"));
    assert!(!facts.embedded_font_with_unicode);
    assert!(!facts.rgb_present([255, 0, 0]));
    assert_eq!(doc.diagnostics().len(), 3);
    assert!(
        doc.diagnostics()
            .iter()
            .all(|diag| diag.message.contains("resource access denied"))
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn memory_stylesheet_deduplicates_relative_and_leading_slash_spellings() {
    let mut resolver = MemoryResourceResolver::new();
    resolver.insert("shared/base.css", b"p { color: #ff0000; }".to_vec());
    resolver.insert("styles/theme.css", b"@import '../shared/base.css';".to_vec());

    let mut doc = Document::new();
    doc.set_resolver(std::sync::Arc::new(resolver));
    doc.load_html(
        "<link rel=stylesheet href='styles/theme.css'>\
         <style>p { color: #0000ff; }</style>\
         <link rel=stylesheet href='/shared/base.css'>\
         <p>Cascade</p>",
    );
    let facts = PdfFacts::parse(&doc.output().expect("dedup PDF"));
    assert!(facts.rgb_present([0, 0, 255]), "blue override should win");
    assert!(
        !facts.rgb_present([255, 0, 0]),
        "/shared/base.css must deduplicate against shared/base.css"
    );
}

const BACKGROUND_PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAUAAAADCAIAAADUVFKvAAAACXBIWXMAAA7EAAAOxAGVKw4bAAAAFElEQVQImWOUielgQAJMDKgAnQ8ALlQBBqE34D0AAAAASUVORK5CYII=";

#[test]
fn css_backgrounds_share_resolver_cache_and_resource_limits_with_img() {
    use base64::Engine;
    use laravel_rust_pdf::{BaseContext, ResolvedResource, ResourceResolver};
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct ThemeResolver {
        png: Vec<u8>,
        requests: AtomicUsize,
    }

    impl ResourceResolver for ThemeResolver {
        fn resolve(
            &self,
            reference: &str,
            _: &BaseContext,
            _: &EngineOptions,
        ) -> laravel_rust_pdf::Result<ResolvedResource> {
            self.requests.fetch_add(1, Ordering::Relaxed);
            if reference == "theme.png" {
                Ok(ResolvedResource::new(self.png.clone()))
            } else {
                Err(PdfError::ResourceDenied(reference.to_owned()))
            }
        }
    }

    let resolver = Arc::new(ThemeResolver {
        png: base64::engine::general_purpose::STANDARD
            .decode(BACKGROUND_PNG)
            .expect("known PNG"),
        requests: AtomicUsize::new(0),
    });
    let mut doc = Document::new().with_resolver(resolver.clone());
    doc.options_mut().limits.max_asset_requests = 1;
    doc.load_html("<style>div { background: white URL(theme.png) no-repeat center / 100% auto }</style><div>One</div><div>Two</div><img src=theme.png>");
    let pdf = doc
        .output_with_options(OutputOptions::with_compression(false))
        .expect("shared image");
    assert_eq!(resolver.requests.load(Ordering::Relaxed), 1);
    assert_eq!(PdfFacts::parse(&pdf).image_count, 3);
    assert_eq!(
        String::from_utf8_lossy(&pdf).matches("/Subtype /Image").count(),
        1
    );

    doc.load_html("<div style='background: url(theme.png) no-repeat'>One</div><img src=other.png>");
    assert!(matches!(doc.output(), Err(PdfError::LimitExceeded(_))));

    for cap in ["bytes", "decoded"] {
        let mut doc = Document::new().with_resolver(resolver.clone());
        let limits = &mut doc.options_mut().limits;
        if cap == "bytes" {
            limits.max_asset_bytes = 12;
        } else {
            limits.max_decoded_image_bytes = 15;
        }
        doc.load_html("<div style='background-image: url(theme.png)'>Header</div>");
        assert!(matches!(doc.output(), Err(PdfError::LimitExceeded(_))), "{cap}");
    }
}

#[test]
fn css_background_paths_and_remote_urls_use_img_warning_policy() {
    use base64::Engine;

    let sandbox = unique_tmp_dir("background-chroot");
    let root = sandbox.join("public");
    fs::create_dir(&root).expect("chroot");
    let png = base64::engine::general_purpose::STANDARD
        .decode(BACKGROUND_PNG)
        .expect("known PNG");
    fs::write(sandbox.join("secret.png"), &png).expect("outside chroot");
    fs::write(root.join("allowed.png"), &png).expect("inside chroot");
    let path = root.join("document.html");
    fs::write(
        &path,
        r#"
        <div style="background: url(allowed.png) no-repeat">Local</div>
        <div style="background-image: URL(https://example.invalid/blocked.png)">Remote</div>
        <div style="background-image: url(file:///etc/passwd)">File</div>
        <div style="background-image: url('../secret.png')">Traversal</div>
        <div style="background-image: url(missing.png)">Missing</div>
        <div style="background-image: url('data:image/png;base64,YmFk')">Corrupt</div>
    "#,
    )
    .expect("test HTML");

    let mut doc = Document::new();
    doc.options_mut().chroot = vec![root];
    doc.load_local_path(&path).expect("load confined HTML");
    let facts = PdfFacts::parse(&doc.output().expect("non-strict PDF"));
    assert_eq!(facts.image_count, 1);
    for text in ["Local", "Remote", "File", "Traversal", "Missing", "Corrupt"] {
        assert_eq!(facts.text_pages(text), vec![1]);
    }
    assert_eq!(doc.diagnostics().len(), 5);
    doc.set_warnings(true);
    assert!(matches!(doc.output(), Err(PdfError::Warnings(warnings)) if warnings.len() == 5));
    fs::remove_dir_all(sandbox).expect("remove test files");
}

#[test]
fn css_background_urls_follow_the_winning_stylesheet_base() {
    use base64::Engine;

    let bytes = base64::engine::general_purpose::STANDARD
        .decode(BACKGROUND_PNG)
        .expect("known PNG");
    let mut resolver = MemoryResourceResolver::new();
    resolver.insert("theme/cover.png", bytes);
    resolver.insert(
        "theme/banner.css",
        b".banner { background: url(cover.png) no-repeat center / cover }".to_vec(),
    );
    let mut doc = Document::new().with_resolver(Arc::new(resolver));
    doc.load_html(
        "<link rel=stylesheet href=theme/banner.css><div class=banner>Header</div><img src=cover.png>",
    );
    let bytes = doc.output().expect("relative stylesheet URL");
    assert_eq!(PdfFacts::parse(&bytes).image_count, 1);
    assert_eq!(
        doc.diagnostics().len(),
        1,
        "the document-relative img must not reuse the stylesheet-relative image"
    );
}

#[test]
fn css_background_svg_obeys_vector_limits_and_blocks_external_references() {
    let mut resolver = MemoryResourceResolver::new();
    resolver.insert(
        "art.svg",
        br#"<svg width="8" height="8" xmlns="http://www.w3.org/2000/svg"><rect width="8" height="8" fill="navy"/><image href="https://example.invalid/background.png"/></svg>"#.to_vec(),
    );
    let mut doc = Document::new().with_resolver(Arc::new(resolver));
    doc.options_mut().limits.max_asset_requests = 1; // No secondary request for the SVG's external URL.
    doc.load_html("<div style='background: url(art.svg) no-repeat'>Vector</div>");
    let pdf = doc
        .output_with_options(OutputOptions::with_compression(false))
        .expect("safe SVG");
    assert!(String::from_utf8_lossy(&pdf).contains(" re\nW\nn"));
    assert!(PdfFacts::parse(&pdf).rgb_present([0, 0, 128]));
    doc.options_mut().limits.max_svg_dim = 4;
    assert!(matches!(doc.output(), Err(PdfError::LimitExceeded(_))));
}

#[test]
fn css_background_tile_bombs_and_degenerate_sizes_are_bounded() {
    // A valid 1x1 PNG. Its intrinsic tile size would produce millions of placements.
    let png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+ip1sAAAAASUVORK5CYII=";
    for size in ["auto", "0 0", "0.00001pt 0.00001pt"] {
        let mut doc = Document::new();
        doc.load_html(format!(
            r#"<div style="width: 10000pt; height: 10000pt; background: red url(data:image/png;base64,{png}) repeat 0 0 / {size}">Bounded</div>"#
        ));
        let pdf = doc
            .output_with_options(OutputOptions::with_compression(false))
            .expect("bounded PDF");
        assert!(pdf.len() < 8192, "{size}: {} bytes", pdf.len());
        assert!(!String::from_utf8_lossy(&pdf).contains("/Subtype /Image"));
        assert!(doc.diagnostics().is_empty(), "{:?}", doc.diagnostics());
    }

    // Many individually acceptable grids must still respect the document-wide tile cap.
    let mut doc = Document::new();
    let row = format!(
        r#"<div style="width: 450pt; height: 80pt; background: url(data:image/png;base64,{png}) repeat 0 0 / 3pt 3pt"></div>"#
    );
    doc.load_html(row.repeat(12));
    let pdf = doc
        .output_with_options(OutputOptions::with_compression(false))
        .expect("bounded document");
    let text = String::from_utf8_lossy(&pdf);
    assert_eq!(text.matches("/Subtype /Image").count(), 1);
    let draws = text.matches("/Im1 Do").count();
    assert_eq!(draws, 16_200); // Four complete 4,050-tile grids, then later grids are skipped.
    assert!(pdf.len() < 1_000_000);
}

#[derive(Default)]
struct BackgroundCountingResolver(std::sync::atomic::AtomicUsize);

impl laravel_rust_pdf::ResourceResolver for BackgroundCountingResolver {
    fn resolve(
        &self,
        reference: &str,
        base: &laravel_rust_pdf::BaseContext,
        options: &EngineOptions,
    ) -> laravel_rust_pdf::Result<laravel_rust_pdf::ResolvedResource> {
        self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        laravel_rust_pdf::LocalResourceResolver.resolve(reference, base, options)
    }
}

#[test]
fn commented_inline_background_declarations_never_reach_the_resolver() {
    let mut doc = Document::new();
    // Any resolver call would fail before the call site because the budget is zero.
    doc.options_mut().limits.max_asset_requests = 0;
    doc.load_html(
        r#"<div style="color: red; /* ; background-image: url(safe.png); */ back/**/ground-image: url(safe.png); color: blue">Header</div>"#,
    );
    let pdf = doc.output().expect("comment must not consume any request budget");
    assert!(doc.diagnostics().is_empty());
    assert_eq!(PdfFacts::parse(&pdf).text_pages("Header"), vec![1]);
}

#[test]
fn wrapped_inline_backgrounds_reuse_large_urls_and_cached_failures() {
    for valid in [true, false] {
        let start = if valid {
            "%3Csvg%20width=%228%22%20height=%228%22%3E%3Crect%20width=%228%22%20height=%228%22%20fill=%22navy%22/%3E"
        } else {
            "%3Cinvalid%3E"
        };
        let end = if valid { "%3C/svg%3E" } else { "%3C/invalid%3E" };
        let large_url = format!(
            "data:image/svg+xml,{start}%3C!--{}--%3E{end}",
            "a".repeat(128 * 1024)
        );
        let resolver = Arc::new(BackgroundCountingResolver::default());
        let mut doc = Document::new().with_resolver(resolver.clone());
        doc.options_mut().limits.max_asset_requests = 1;
        doc.load_html(format!(r#"<div style="width: 60pt"><span style="background: url('{large_url}') no-repeat center / contain">{}</span></div>"#, "wrapped ".repeat(120)));
        let pdf = doc
            .output_with_options(OutputOptions::with_compression(false))
            .expect("wrapped backgrounds");
        let raw = String::from_utf8_lossy(&pdf);
        assert_eq!(resolver.0.load(std::sync::atomic::Ordering::Relaxed), 1);
        assert_eq!(doc.diagnostics().len(), usize::from(!valid));
        let clips = raw.matches(" re\nW\nn").count();
        if valid {
            assert!(clips > 2, "must have painted more than one fragment");
        } else {
            assert_eq!(clips, 0);
        }
    }
}

#[test]
fn svg_images_and_backgrounds_reject_nonrepresentable_pdf_operands() {
    for markup in [
        r#"<path d="M1e40 1 L2 2Z"/>"#,
        r#"<g transform="scale(1e30)"><g transform="scale(1e30)"><rect width="5" height="5"/></g></g>"#,
        r#"<g transform="scale(1e200) scale(1e200)"><rect width="5" height="5"/></g>"#,
    ] {
        for html in [
            "<img src=huge.svg><p>Header</p>",
            "<div style='background: url(huge.svg) no-repeat'>Header</div>",
        ] {
            let mut resolver = MemoryResourceResolver::new();
            resolver.insert(
                "huge.svg",
                format!(r#"<svg width="8" height="8">{markup}</svg>"#).into_bytes(),
            );
            let mut doc = Document::new().with_resolver(Arc::new(resolver));
            doc.load_html(html);
            let pdf = doc
                .output_with_options(OutputOptions::with_compression(false))
                .expect("ignore invalid SVG");
            assert!(
                matches!(doc.diagnostics(), [diagnostic] if diagnostic.message.contains("PDF numeric range"))
            );
            let raw = String::from_utf8_lossy(&pdf);
            assert!(
                !raw.split_ascii_whitespace()
                    .any(|token| matches!(token, "inf" | "-inf" | "NaN"))
            );
            assert!(!raw.lines().any(|line| line.ends_with(" cm")));
            assert_eq!(PdfFacts::parse(&pdf).text_pages("Header"), vec![1]);
            doc.set_warnings(true);
            assert!(matches!(doc.output(), Err(PdfError::Warnings(_))));
        }
    }
}

#[test]
fn css_bad_strings_cannot_expose_commented_background_urls() {
    for newline in ["\n", "\r", "\x0c"] {
        let css =
            format!("font-family: 'broken{newline}/* ' ; background-image: url(safe.png); */; color: blue");
        for html in [
            format!("<style>div {{{css}}}</style><div>Header</div>"),
            format!(r#"<div style="{css}">Header</div>"#),
        ] {
            let resolver = Arc::new(BackgroundCountingResolver::default());
            let mut doc = Document::new().with_resolver(resolver.clone());
            doc.load_html(html);
            let pdf = doc.output().expect("bad string recovery");
            let facts = PdfFacts::parse(&pdf);
            assert_eq!(resolver.0.load(std::sync::atomic::Ordering::Relaxed), 0);
            assert_eq!(facts.image_count, 0);
            assert!(
                facts.rgb_present([0, 0, 255]),
                "following color declaration must survive"
            );
        }
    }
}

#[test]
fn css_hex_escape_terminators_cannot_expose_commented_background_urls() {
    for whitespace in ["\r\n", "\n", "\r", "\x0c", " ", "\t"] {
        let css = format!(
            "font-family: '\\41{whitespace}'; /* ' ; background-image: url(data:image/png;base64,{BACKGROUND_PNG}); */; color: blue"
        );
        for html in [
            format!("<style>div {{{css}}}</style><div>Header</div>"),
            format!(r#"<div style="{css}">Header</div>"#),
        ] {
            let resolver = Arc::new(BackgroundCountingResolver::default());
            let mut doc = Document::new().with_resolver(resolver.clone());
            doc.load_html(html);
            let pdf = doc.output().expect("hex escaped string");
            let facts = PdfFacts::parse(&pdf);
            assert_eq!(resolver.0.load(std::sync::atomic::Ordering::Relaxed), 0);
            assert_eq!(facts.image_count, 0);
            assert!(
                facts.rgb_present([0, 0, 255]),
                "following color declaration must survive"
            );
        }
    }
}
