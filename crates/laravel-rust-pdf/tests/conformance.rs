//! Full conformance test suite validating all 110 fixture cases in
//! `conformance/fixtures/{paper,response,adapter,html}.json`.

#![allow(clippy::expect_used, clippy::unwrap_used)]

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use base64::Engine;
use common::PdfFacts;
use laravel::http::header;
use laravel_rust_pdf::{
    FontRegistration, HttpContext, MemoryResourceResolver, OptionValue, Orientation, OutputOptions, Pdf,
    PdfConfig, PdfError, PdfFactory, ViewRenderer,
};
use serde::Deserialize;
use serde_json::{Map, Value};

#[derive(Deserialize)]
struct FixtureFile {
    group: String,
    cases: Vec<FixtureCase>,
}

#[derive(Deserialize)]
struct FixtureCase {
    id: String,
    ability: String,
    op: String,
    input: Value,
    php: Value,
}

fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("conformance/fixtures")
}

fn load_fixture_group(filename: &str) -> FixtureFile {
    let path = fixtures_dir().join(filename);
    let raw = fs::read_to_string(&path).expect("fixture JSON readable");
    serde_json::from_str(&raw).expect("valid fixture JSON")
}

fn assert_rect_approx(actual: [f64; 4], expected: [f64; 4], tol: f64, case_id: &str) {
    for i in 0..4 {
        assert!(
            (actual[i] - expected[i]).abs() <= tol,
            "case {case_id}: MediaBox[{i}] mismatch: actual={actual:?} expected={expected:?} tol={tol}"
        );
    }
}

fn parse_expected_boxes(php_pdf: &Value) -> Vec<[f64; 4]> {
    php_pdf["media_boxes_pt"]
        .as_array()
        .expect("media_boxes_pt array")
        .iter()
        .map(|arr| {
            let nums = arr.as_array().expect("4-element box");
            [
                nums[0].as_f64().expect("x1"),
                nums[1].as_f64().expect("y1"),
                nums[2].as_f64().expect("x2"),
                nums[3].as_f64().expect("y2"),
            ]
        })
        .collect()
}

#[test]
fn manifest_matches_119_cases() {
    let raw = fs::read_to_string(fixtures_dir().join("manifest.json")).expect("manifest");
    let manifest: Value = serde_json::from_str(&raw).expect("valid manifest");
    let expected_total = manifest["case_count"].as_u64().expect("case_count") as usize;
    assert_eq!(expected_total, 119);

    let mut actual_total = 0usize;
    for file in manifest["files"].as_array().expect("files") {
        let group = load_fixture_group(file.as_str().expect("filename"));
        actual_total += group.cases.len();
    }
    assert_eq!(actual_total, expected_total);
}

#[test]
fn conformance_paper_all_66_cases() {
    let group = load_fixture_group("paper.json");
    assert_eq!(group.group, "paper");
    assert_eq!(group.cases.len(), 66);

    for case in &group.cases {
        assert_eq!(case.ability, "paper");
        assert_eq!(case.op, "render");
        let html = case.input["html"].as_str().expect("html");
        let mut pdf = Pdf::load_html(html);

        let orientation = case.input["orientation"]
            .as_str()
            .map(|s| Orientation::parse(s).expect("valid orientation"))
            .unwrap_or(Orientation::Portrait);

        if let Some(name) = case.input["paper"].as_str() {
            pdf.set_paper(name, orientation);
        } else if let Some(arr) = case.input["paper"].as_array() {
            let coords = [
                arr[0].as_f64().expect("x1"),
                arr[1].as_f64().expect("y1"),
                arr[2].as_f64().expect("x2"),
                arr[3].as_f64().expect("y2"),
            ];
            pdf.set_paper_rect(coords, orientation).expect("valid rect");
        }

        let bytes = pdf.output().expect("renders paper fixture");
        let facts = PdfFacts::parse(&bytes);
        let php_pdf = &case.php["pdf"];

        assert!(facts.header_valid, "case {}: invalid PDF header", case.id);
        assert_eq!(
            facts.pdf_version,
            php_pdf["pdf_version"].as_str().expect("pdf_version"),
            "case {}",
            case.id
        );
        assert!(facts.page_count >= 1, "case {}: empty PDF", case.id);

        let expected_boxes = parse_expected_boxes(php_pdf);
        if case.id == "paper-statement" {
            // Intentional documented divergence per SPEC §4: Rust accepts `statement` (396 x 612 pt),
            // whereas PHP only recognized `half-letter` and fell back to Letter.
            assert_rect_approx(facts.media_boxes_pt[0], [0.0, 0.0, 396.0, 612.0], 0.02, &case.id);
        } else {
            assert_rect_approx(facts.media_boxes_pt[0], expected_boxes[0], 0.02, &case.id);
        }
    }
}

#[test]
fn conformance_response_all_11_cases() {
    let group = load_fixture_group("response.json");
    assert_eq!(group.group, "response");
    assert_eq!(group.cases.len(), 11);

    let rt = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("tokio runtime");

    for case in &group.cases {
        let mut pdf = Pdf::load_html("<p>Response specimen</p>");
        let filename = case.input["filename"].as_str();

        let res = match case.op.as_str() {
            "stream" => pdf.stream(filename),
            "download" => pdf.download(filename),
            other => panic!("unexpected response op {other}"),
        };

        if case.id == "download-line-break" {
            // Intentional security hardening per SPEC §5: Rust rejects CR/LF control characters
            // in filenames rather than percent-encoding them into headers.
            assert!(
                matches!(res, Err(PdfError::InvalidFilename(_))),
                "case {}: expected InvalidFilename for CR/LF",
                case.id
            );
            continue;
        }

        if case.php["rejected"].as_bool() == Some(true) {
            assert!(
                matches!(res, Err(PdfError::InvalidFilename(_))),
                "case {}: expected filename rejection",
                case.id
            );
            continue;
        }

        let response = res.expect("valid PDF response");
        let php_resp = &case.php["response"];
        assert_eq!(
            response.status().as_u16(),
            php_resp["status"].as_u64().expect("status") as u16,
            "case {}",
            case.id
        );
        assert_eq!(
            response
                .headers()
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok()),
            php_resp["content_type"].as_str(),
            "case {}",
            case.id
        );
        assert_eq!(
            response
                .headers()
                .get(header::CONTENT_DISPOSITION)
                .and_then(|v| v.to_str().ok()),
            php_resp["content_disposition"].as_str(),
            "case {}",
            case.id
        );

        let content_len_header = response
            .headers()
            .get(header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.parse::<usize>().ok());

        let http_resp = response.into_http();
        let body_bytes = rt
            .block_on(async {
                use http_body_util::BodyExt;
                http_resp.into_body().collect().await.expect("body").to_bytes()
            })
            .to_vec();

        if php_resp["content_length"].is_null() {
            assert!(
                content_len_header.is_none(),
                "case {}: stream must not set Content-Length",
                case.id
            );
        } else {
            assert_eq!(
                content_len_header,
                Some(body_bytes.len()),
                "case {}: Content-Length must equal body length",
                case.id
            );
        }

        let facts = PdfFacts::parse(&body_bytes);
        assert!(facts.header_valid, "case {}", case.id);
        assert_eq!(facts.pdf_version, "1.7", "case {}", case.id);
        assert_eq!(facts.page_count, 1, "case {}", case.id);
        let expected_boxes = parse_expected_boxes(&case.php["pdf"]);
        assert_rect_approx(facts.media_boxes_pt[0], expected_boxes[0], 0.02, &case.id);
    }
}

struct SimpleTemplateRenderer {
    template: String,
}

impl ViewRenderer for SimpleTemplateRenderer {
    fn render_view(&self, _name: &str, data: &Map<String, Value>) -> laravel_rust_pdf::Result<String> {
        let mut out = self.template.clone();
        for (k, v) in data {
            let placeholder = format!("{{{{ ${k} }}}}");
            let replacement = v.as_str().map(ToOwned::to_owned).unwrap_or_else(|| v.to_string());
            out = out.replace(&placeholder, &replacement);
        }
        Ok(out)
    }
}

#[test]
fn conformance_adapter_all_19_cases() {
    let group = load_fixture_group("adapter.json");
    assert_eq!(group.group, "adapter");
    assert_eq!(group.cases.len(), 19);

    let tmp_root = temp_test_dir("adapter-conformance");
    let chroot_dir = tmp_root.join("app");
    let outside_dir = tmp_root.join("outside");
    fs::create_dir_all(&chroot_dir).expect("create chroot");
    fs::create_dir_all(&outside_dir).expect("create outside");

    let rt = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("tokio runtime");

    for case in &group.cases {
        match case.id.as_str() {
            "published-config" => {
                let cfg = PdfConfig::default();
                let published = &case.php["published"];
                assert_eq!(
                    cfg.show_warnings,
                    published["show_warnings"].as_bool().expect("bool")
                );
                assert!(cfg.public_path.is_none());
                assert_eq!(
                    cfg.convert_entities,
                    published["convert_entities"].as_bool().expect("bool")
                );
                let opts = &published["options"];
                assert_eq!(
                    cfg.default_media_type,
                    opts["default_media_type"].as_str().expect("str")
                );
                assert_eq!(
                    cfg.default_paper_size,
                    opts["default_paper_size"].as_str().expect("str")
                );
                assert_eq!(
                    cfg.default_paper_orientation,
                    opts["default_paper_orientation"].as_str().expect("str")
                );
                assert_eq!(cfg.default_font, opts["default_font"].as_str().expect("str"));
                assert_eq!(cfg.dpi, opts["dpi"].as_f64().expect("f64"));
                assert_eq!(cfg.enable_remote, opts["enable_remote"].as_bool().expect("bool"));
                assert!(!cfg.enable_remote);
                assert_eq!(
                    cfg.font_height_ratio,
                    opts["font_height_ratio"].as_f64().expect("f64")
                );
                assert_eq!(
                    cfg.enable_font_subsetting,
                    opts["enable_font_subsetting"].as_bool().expect("bool")
                );
            }
            "facade-fresh-document" => {
                let factory = PdfFactory::default();
                let mut first = factory.make();
                first.set_paper("a4", Orientation::Landscape);
                let second = factory.make();
                assert_eq!(first.paper_orientation(), Orientation::Landscape);
                assert_eq!(
                    second.paper_orientation().as_str(),
                    case.php["second_orientation"].as_str().expect("orient")
                );
            }
            "base-settings" => {
                let mut pdf = Pdf::new();
                pdf.set_base_host(case.input["host"].as_str().expect("host"))
                    .set_protocol(case.input["protocol"].as_str().expect("protocol"))
                    .set_base_path(case.input["path"].as_str().expect("path"))
                    .set_http_context(HttpContext::with_timeout_secs(
                        case.input["timeout"].as_u64().expect("timeout"),
                    ));
                assert_eq!(pdf.base_host(), case.php["host"].as_str());
                assert_eq!(pdf.protocol(), case.php["protocol"].as_str());
                assert_eq!(pdf.base_path(), case.php["path"].as_str());
                assert_eq!(pdf.http_context().timeout_secs, case.php["timeout"].as_u64());
                assert_eq!(
                    pdf.options().enable_remote,
                    case.php["remote_enabled"].as_bool().expect("bool")
                );
            }
            "load-raw" => {
                let html = case.input["html"].as_str().expect("html");
                let mut pdf = Pdf::load_html(html);
                let bytes = pdf.output().expect("renders raw HTML");
                let facts = PdfFacts::parse(&bytes);
                assert_facts_against_php(&facts, &case.php["pdf"], &case.id);
            }
            "load-from-file" => {
                let file_path = chroot_dir.join("local.html");
                fs::write(&file_path, case.input["html"].as_str().expect("html")).expect("write");
                let mut cfg = PdfConfig::default();
                cfg.chroot = vec![chroot_dir.clone()];
                let file_uri = format!("file://{}", file_path.display());
                let mut pdf = PdfFactory::new(cfg).load_file(&file_uri).expect("load file://");
                let bytes = pdf.output().expect("renders file");
                let facts = PdfFacts::parse(&bytes);
                assert_facts_against_php(&facts, &case.php["pdf"], &case.id);
            }
            "load-file-default-protocol" => {
                // Documented intentional improvement per SPEC §3: Rust accepts a plain confined local path.
                let file_path = chroot_dir.join("plain-local.html");
                fs::write(&file_path, case.input["html"].as_str().expect("html")).expect("write");
                let mut cfg = PdfConfig::default();
                cfg.chroot = vec![chroot_dir.clone()];
                let mut pdf = PdfFactory::new(cfg)
                    .load_file(file_path.to_str().expect("utf8 path"))
                    .expect("plain confined local path succeeds in Rust");
                let bytes = pdf.output().expect("renders plain local file");
                let facts = PdfFacts::parse(&bytes);
                assert!(facts.header_valid);
                assert_eq!(facts.text_pages("Local document"), vec![1]);
            }
            "load-from-view" => {
                let template = case.input["template"].as_str().expect("template").to_owned();
                let data = case.input["data"].as_object().expect("data").clone();
                let merge_data = case.input["merge_data"].as_object().expect("merge_data").clone();
                let renderer = SimpleTemplateRenderer { template };
                let mut pdf = PdfFactory::default()
                    .load_view_with_renderer("sample", &data, &merge_data, &renderer)
                    .expect("load view");
                let bytes = pdf.output().expect("renders view");
                let facts = PdfFacts::parse(&bytes);
                assert_facts_against_php(&facts, &case.php["pdf"], &case.id);
            }
            "remote-disabled" => {
                let res = Pdf::load_file("https://example.invalid/document.html");
                assert!(
                    matches!(res, Err(PdfError::ResourceDenied(_))),
                    "remote URL must be denied when enable_remote=false"
                );
            }
            "file-outside-chroot" => {
                let secret = outside_dir.join("secret.html");
                fs::write(&secret, "<p>Outside</p>").expect("write");
                let mut cfg = PdfConfig::default();
                cfg.chroot = vec![chroot_dir.clone()];
                let res = PdfFactory::new(cfg).load_file(secret.to_str().expect("utf8"));
                assert!(
                    matches!(res, Err(PdfError::ResourceDenied(_))),
                    "file outside chroot must be denied"
                );
            }
            "options-patch" => {
                let mut pdf = Pdf::new();
                apply_json_options(&mut pdf, &case.input["options"], None);
                assert_eq!(pdf.options().dpi, case.php["dpi"].as_f64().expect("dpi"));
                assert_eq!(
                    pdf.options().default_font,
                    case.php["font"].as_str().expect("font")
                );
                assert_eq!(
                    pdf.options().default_paper_size.name(),
                    case.php["default_paper"].as_str()
                );
            }
            "options-replace" => {
                let mut pdf = Pdf::new();
                apply_json_options(&mut pdf, &case.input["options"], None);
                apply_json_options(&mut pdf, &case.input["replace_options"], Some(false));
                assert_eq!(pdf.options().dpi, case.php["dpi"].as_f64().expect("dpi"));
                assert_eq!(
                    pdf.options().default_font,
                    case.php["font"].as_str().expect("font")
                );
                assert_eq!(
                    pdf.options().default_paper_size.name(),
                    case.php["default_paper"].as_str()
                );
            }
            "options-merge-config" => {
                let mut pdf = Pdf::new();
                apply_json_options(&mut pdf, &case.input["options"], None);
                apply_json_options(&mut pdf, &case.input["replace_options"], Some(true));
                assert_eq!(pdf.options().dpi, case.php["dpi"].as_f64().expect("dpi"));
                assert_eq!(
                    pdf.options().default_font,
                    case.php["font"].as_str().expect("font")
                );
                assert_eq!(
                    pdf.options().default_paper_size.name(),
                    case.php["default_paper"].as_str()
                );
            }
            "info-caller-fields" => {
                let mut pdf = Pdf::load_html(case.input["html"].as_str().expect("html"));
                let mut map = BTreeMap::new();
                for (k, v) in case.input["info"].as_object().expect("info map") {
                    map.insert(k.clone(), v.as_str().expect("str").to_owned());
                }
                pdf.add_info_map(&map).expect("add info");
                let bytes = pdf.output().expect("renders info PDF");
                let facts = PdfFacts::parse(&bytes);
                assert_facts_against_php(&facts, &case.php["pdf"], &case.id);
                for (k, v) in case.php["pdf"]["info"].as_object().expect("php info") {
                    assert_eq!(
                        facts.info.get(k).map(String::as_str),
                        v.as_str(),
                        "info field {k} mismatch"
                    );
                }
            }
            "save-local" => {
                let dest = tmp_root.join("saved-local.pdf");
                let mut pdf = Pdf::load_html("<p>Saved local</p>");
                let chained = pdf.save(&dest).expect("save local");
                assert!(chained.output().expect("chainable").starts_with(b"%PDF-1.7"));
                let saved_bytes = fs::read(&dest).expect("read saved file");
                let facts = PdfFacts::parse(&saved_bytes);
                assert_facts_against_php(&facts, &case.php["pdf"], &case.id);
            }
            "save-explicit-disk" => {
                let app = laravel::Application::configure()
                    .for_testing(env!("CARGO_MANIFEST_DIR"))
                    .with_providers(|p| {
                        p.add(laravel_rust_pdf::PdfServiceProvider);
                    })
                    .create();
                rt.block_on(app.scope(async || {
                    let fake_disk = laravel::storage::fake("public").expect("fake disk");
                    let mut pdf = Pdf::load_html("<p>Saved explicit disk</p>");
                    let chained = pdf
                        .save_async("reports/explicit.pdf", Some("public"))
                        .await
                        .expect("save explicit disk");
                    assert!(chained.output().expect("chainable").starts_with(b"%PDF-1.7"));
                    let saved = fake_disk.get("reports/explicit.pdf").await.expect("disk bytes");
                    let facts = PdfFacts::parse(&saved);
                    assert_facts_against_php(&facts, &case.php["pdf"], &case.id);
                }));
            }
            "save-default-disk" => {
                let app = laravel::Application::configure()
                    .for_testing(env!("CARGO_MANIFEST_DIR"))
                    .with_env("PDF_DISK", "local")
                    .with_providers(|p| {
                        p.add(laravel_rust_pdf::PdfServiceProvider);
                    })
                    .create();
                rt.block_on(app.scope(async || {
                    let fake_disk = laravel::storage::fake("local").expect("fake disk");
                    let mut pdf = Pdf::from_app();
                    pdf.replace_html("<p>Saved default disk</p>");
                    let chained = pdf
                        .save_async("reports/default.pdf", None)
                        .await
                        .expect("save default disk");
                    assert!(chained.output().expect("chainable").starts_with(b"%PDF-1.7"));
                    let saved = fake_disk.get("reports/default.pdf").await.expect("disk bytes");
                    let facts = PdfFacts::parse(&saved);
                    assert_facts_against_php(&facts, &case.php["pdf"], &case.id);
                }));
            }
            "warnings-off" => {
                let mut pdf = Pdf::load_html(case.input["html"].as_str().expect("html"));
                pdf.set_warnings(false);
                let bytes = pdf.output().expect("warnings off still outputs PDF");
                assert!(
                    !pdf.diagnostics().is_empty(),
                    "missing image should record warning"
                );
                let facts = PdfFacts::parse(&bytes);
                assert_facts_against_php(&facts, &case.php["pdf"], &case.id);
            }
            "warnings-on" => {
                let mut pdf = Pdf::load_html(case.input["html"].as_str().expect("html"));
                pdf.set_warnings(true);
                let res = pdf.output();
                assert!(
                    matches!(res, Err(PdfError::Warnings(ref w)) if !w.is_empty()),
                    "warnings on must fail with PdfError::Warnings"
                );
            }
            "output-uncompressed" => {
                let mut pdf = Pdf::load_html("<p>Paper specimen</p>");
                let bytes = pdf
                    .output_with_options(OutputOptions::with_compression(false))
                    .expect("uncompressed output");
                let facts = PdfFacts::parse(&bytes);
                assert!(facts.has_uncompressed_content_stream);
                assert_facts_against_php(&facts, &case.php["pdf"], &case.id);
            }
            other => panic!("unhandled adapter case {other}"),
        }
    }

    let _ = fs::remove_dir_all(&tmp_root);
}

#[test]
fn conformance_html_all_14_cases() {
    let group = load_fixture_group("html.json");
    assert_eq!(group.group, "html");
    assert_eq!(group.cases.len(), 14);

    for case in &group.cases {
        let html = case.input["html"].as_str().expect("html");
        let mut pdf = Pdf::load_html(html);

        if let Some(paper) = case.input["paper"].as_str() {
            let orient = case.input["orientation"]
                .as_str()
                .map(|s| Orientation::parse(s).expect("orient"))
                .unwrap_or(Orientation::Portrait);
            pdf.set_paper(paper, orient);
        }

        // Supply synthetic in-memory assets when the fixture includes `assets`
        if let Some(assets) = case.input["assets"].as_object() {
            let mut resolver = MemoryResourceResolver::new();
            for (name, b64) in assets {
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(b64.as_str().expect("base64"))
                    .expect("valid fixture base64");
                resolver.insert(name.clone(), bytes);
            }
            pdf.set_resolver(Arc::new(resolver));
        }

        if case.id == "utf8-accents" {
            pdf.register_font(FontRegistration::new("DejaVu Sans", common::font::test_font()));
        }

        let bytes = pdf.output().expect("renders html fixture");
        let facts = PdfFacts::parse(&bytes);
        let php_pdf = &case.php["pdf"];

        assert!(facts.header_valid, "case {}", case.id);
        assert_eq!(facts.pdf_version, "1.7", "case {}", case.id);
        assert_eq!(
            facts.page_count,
            php_pdf["page_count"].as_u64().expect("page_count") as usize,
            "case {}: page_count mismatch (texts={:?})",
            case.id,
            facts.page_texts
        );

        let expected_boxes = parse_expected_boxes(php_pdf);
        for (i, exp) in expected_boxes.iter().enumerate() {
            assert_rect_approx(facts.media_boxes_pt[i], *exp, 0.02, &case.id);
        }

        // Verify text probes
        if let Some(probes) = php_pdf["text_pages"].as_object() {
            for (probe, exp_pages_val) in probes {
                let actual_pages = facts.text_pages(probe);
                if case.id == "page-margin-counter" && probe == "Sheet 1" {
                    // Standards extension: Rust renders @page margin counter(page) whereas PHP did not
                    assert_eq!(actual_pages, vec![1], "case {}: Sheet 1 on page 1", case.id);
                } else if case.id == "page-margin-counter" && probe == "Sheet 2" {
                    assert_eq!(actual_pages, vec![2], "case {}: Sheet 2 on page 2", case.id);
                } else {
                    let expected_pages: Vec<usize> = exp_pages_val
                        .as_array()
                        .expect("pages array")
                        .iter()
                        .map(|n| n.as_u64().expect("page num") as usize)
                        .collect();
                    assert_eq!(
                        actual_pages, expected_pages,
                        "case {}: probe {probe:?} mismatch (extracted={:?})",
                        case.id, facts.page_texts
                    );
                }
            }
        }

        // Verify margin box position probe
        if let Some(probe_word) = case.input["position_probe"].as_str() {
            let (left, top) = facts.first_position_pt(probe_word).expect("found position probe");
            let exp_left = php_pdf["first_position_pt"]["left"].as_f64().expect("left");
            let exp_top = php_pdf["first_position_pt"]["top"].as_f64().expect("top");
            assert!(
                (left - exp_left).abs() <= 0.5,
                "case {}: left inset actual={left} expected={exp_left}",
                case.id
            );
            // Allow small font ascender difference per SPEC §8
            assert!(
                (top - exp_top).abs() <= 6.0,
                "case {}: top inset actual={top} expected={exp_top}",
                case.id
            );
        }

        // Verify embedded TrueType + ToUnicode
        if case.input["inspect_fonts"].as_bool() == Some(true) {
            assert!(
                facts.embedded_font_with_unicode,
                "case {}: expected embedded TrueType font with ToUnicode CMap",
                case.id
            );
        }

        // Verify external URI annotations & internal link destinations
        if case.input["inspect_urls"].as_bool() == Some(true) {
            let expected_urls: Vec<String> = php_pdf["annotation_urls"]
                .as_array()
                .expect("urls")
                .iter()
                .map(|v| v.as_str().expect("url").to_owned())
                .collect();
            assert_eq!(facts.annotation_urls, expected_urls, "case {}", case.id);
            assert!(
                facts.internal_goto_count >= 1,
                "case {}: expected internal GoTo destination for #destination",
                case.id
            );
        }

        // Verify raster image count
        if case.input["inspect_images"].as_bool() == Some(true) {
            let exp_count = php_pdf["image_count"].as_u64().expect("image_count") as usize;
            assert_eq!(facts.image_count, exp_count, "case {}", case.id);
        }

        // Verify SVG RGB paint probe (both svg-image AND inline-svg port extension!)
        if let Some(rgb_arr) = case.input["rgb_probe"].as_array() {
            let rgb = [
                rgb_arr[0].as_u64().expect("r") as u8,
                rgb_arr[1].as_u64().expect("g") as u8,
                rgb_arr[2].as_u64().expect("b") as u8,
            ];
            assert!(
                facts.rgb_present(rgb),
                "case {}: expected RGB {rgb:?} painted on page 1 (got {:?})",
                case.id,
                facts.page_rgb_colors
            );
        }
    }
}

#[test]
fn conformance_background_images() {
    let group = load_fixture_group("background.json");
    assert_eq!(group.group, "background");
    assert_eq!(group.cases.len(), 9);
    for case in &group.cases {
        let mut pdf = Pdf::load_html(case.input["html"].as_str().expect("html"));
        if let Some(assets) = case.input["assets"].as_object() {
            let mut resolver = MemoryResourceResolver::new();
            for (name, b64) in assets {
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(b64.as_str().expect("base64"))
                    .expect("asset PNG");
                resolver.insert(name.clone(), bytes);
            }
            pdf.set_resolver(Arc::new(resolver));
        }

        let facts = PdfFacts::parse(&pdf.output().expect("render background fixture"));
        let oracle = &case.php["pdf"];
        assert_facts_against_php(&facts, oracle, &case.id);
        // Dompdf can precompose a repeating layer into one image. Our stream
        // places tiles separately, so compare whether the layer painted.
        let php_painted = oracle["image_count"].as_u64().expect("PHP image count") > 0;
        assert_eq!(facts.image_count > 0, php_painted, "case {}", case.id);
        assert_eq!(
            php_painted,
            !matches!(case.id.as_str(), "background-reset" | "background-blocked-remote"),
            "oracle must exercise the intended behavior for {}",
            case.id
        );
    }
}

fn assert_facts_against_php(facts: &PdfFacts, php_pdf: &Value, case_id: &str) {
    assert!(facts.header_valid, "case {case_id}: invalid header");
    assert_eq!(
        facts.pdf_version,
        php_pdf["pdf_version"].as_str().expect("pdf_version"),
        "case {case_id}"
    );
    assert_eq!(
        facts.page_count,
        php_pdf["page_count"].as_u64().expect("page_count") as usize,
        "case {case_id}"
    );
    let expected_boxes = parse_expected_boxes(php_pdf);
    for (i, exp) in expected_boxes.iter().enumerate() {
        assert_rect_approx(facts.media_boxes_pt[i], *exp, 0.02, case_id);
    }
    if let Some(probes) = php_pdf["text_pages"].as_object() {
        for (probe, exp_val) in probes {
            let exp_pages: Vec<usize> = exp_val
                .as_array()
                .expect("array")
                .iter()
                .map(|n| n.as_u64().expect("num") as usize)
                .collect();
            assert_eq!(
                facts.text_pages(probe),
                exp_pages,
                "case {case_id}: probe {probe:?}"
            );
        }
    }
}

fn apply_json_options(pdf: &mut Pdf, obj: &Value, replace_merge: Option<bool>) {
    let entries: Vec<(String, OptionValue)> = obj
        .as_object()
        .expect("options object")
        .iter()
        .map(|(k, v)| {
            let ov = if let Some(b) = v.as_bool() {
                OptionValue::Bool(b)
            } else if let Some(i) = v.as_i64() {
                OptionValue::Int(i)
            } else if let Some(f) = v.as_f64() {
                OptionValue::Float(f)
            } else if let Some(s) = v.as_str() {
                OptionValue::String(s.to_owned())
            } else {
                panic!("unsupported option JSON value for {k}")
            };
            (k.clone(), ov)
        })
        .collect();

    if let Some(merge) = replace_merge {
        pdf.set_options(entries, merge).expect("set_options");
    } else {
        for (k, v) in entries {
            pdf.set_option(&k, v).expect("set_option");
        }
    }
}

fn temp_test_dir(prefix: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("laravel-rust-pdf-{prefix}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    assert!(Path::new(&dir).is_dir());
    dir
}
