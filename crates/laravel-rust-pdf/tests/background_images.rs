//! CSS background image geometry, paint ordering, and image-pool integration.

#![allow(clippy::expect_used, clippy::unwrap_used)]

mod common;

use common::PdfFacts;
use laravel_rust_pdf::{Document, OutputOptions};

const ISSUE_PNG: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+X2dIAAAAASUVORK5CYII=";
// The posted PNG has an invalid IDAT CRC. No other bytes differ in the repaired fixture.
const REPAIRED_PNG: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+ip1sAAAAASUVORK5CYII=";
const WIDE_PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAUAAAADCAIAAADUVFKvAAAACXBIWXMAAA7EAAAOxAGVKw4bAAAAFElEQVQImWOUielgQAJMDKgAnQ8ALlQBBqE34D0AAAAASUVORK5CYII=";

fn render(html: &str) -> Vec<u8> {
    let mut doc = Document::new();
    doc.load_html(html);
    doc.output_with_options(OutputOptions::with_compression(false))
        .expect("render PDF")
}

fn specimen(css: &str) -> Vec<u8> {
    render(&format!(
        r#"<style>@page {{ size: letter; margin: 0 }} body {{ margin: 0 }}</style>
        <div style="width: 50pt; height: 40pt; background-image: url('data:image/png;base64,{WIDE_PNG}'); {css}">Header</div>"#
    ))
}

fn image_matrices(pdf: &str) -> Vec<[f64; 6]> {
    pdf.lines()
        .zip(pdf.lines().skip(1))
        .filter_map(|(transform, draw)| {
            if !draw.starts_with("/Im") || !draw.ends_with(" Do") {
                return None;
            }
            let nums: Vec<f64> = transform
                .strip_suffix(" cm")?
                .split_whitespace()
                .map(|n| n.parse().expect("numeric matrix coordinate"))
                .collect();
            Some(nums.try_into().expect("image matrix"))
        })
        .collect()
}

#[test]
fn issue_9_banner_paints_a_data_image_and_keeps_header_text() {
    let html = format!(
        r#"<!doctype html><html><head><style>.banner {{
            width: 200 px;
            height: 80 px;
            background-image: url("data:image/png;base64,{REPAIRED_PNG}");
            background-repeat: no-repeat;
            background-size: cover;
        }}</style></head><body><div class="banner">Header</div></body></html>"#
    );
    let pdf = render(&html);
    let facts = PdfFacts::parse(&pdf);
    assert_eq!(facts.image_count, 1);
    assert_eq!(facts.text_pages("Header"), vec![1]);
    let raw = String::from_utf8_lossy(&pdf);
    assert_eq!(raw.matches("/Subtype /Image").count(), 1);
    assert!(raw.contains(" re\nW\nn\nq\n"), "must clip the scaled image");

    // Corrupt input still follows the <img> warning path and must not be embedded.
    let mut doc = Document::new();
    doc.load_html(html.replace(REPAIRED_PNG, ISSUE_PNG));
    let pdf = doc.output().expect("non-strict render");
    assert_eq!(PdfFacts::parse(&pdf).image_count, 0);
    assert_eq!(doc.diagnostics().len(), 1);
}

#[test]
fn background_size_position_and_clip_use_the_box_geometry() {
    let pdf = specimen(
        "background-size: cover; background-position: center; background-repeat: no-repeat; background-color: #f00; color: blue; border: 2pt solid black",
    );
    let raw = String::from_utf8_lossy(&pdf);
    let color = raw.find("1 0 0 rg").expect("background fill");
    let clip = raw.find(" re\nW\nn").expect("background clip");
    let tile = raw.find("/Im1 Do").expect("background placement");
    let text = raw.find("(Header) Tj").expect("header text");
    let border = raw.find("0 0 0 RG").expect("border");
    assert!(color < clip && clip < tile && tile < border && border < text);
    assert_eq!(raw.matches("1 0 0 rg").count(), 1);
    assert!(
        raw.contains("/Im1 Do\nQ\nQ\n"),
        "clip state must end before foreground"
    );
    let matrices = image_matrices(&raw);
    assert_eq!(matrices.len(), 1);
    let [tw, _, _, th, x, _] = matrices[0];
    assert!(
        (tw - 66.6667).abs() < 0.001 && (th - 40.0).abs() < 0.001,
        "{matrices:?}"
    );
    assert!((x - (-8.3333)).abs() < 0.001, "{matrices:?}");

    let pdf =
        specimen("background-size: contain; background-position: bottom right; background-repeat: no-repeat");
    let raw = String::from_utf8_lossy(&pdf);
    assert_eq!(image_matrices(&raw), vec![[50., 0., 0., 30., 0., 752.]]);

    let pdf =
        specimen("background-size: 40% 10pt; background-position: -5pt 25%; background-repeat: no-repeat");
    let raw = String::from_utf8_lossy(&pdf);
    assert_eq!(image_matrices(&raw), vec![[20., 0., 0., 10., -5., 774.5]]);

    let pdf =
        specimen("background-size: auto 12pt; background-position: right; background-repeat: no-repeat");
    let raw = String::from_utf8_lossy(&pdf);
    assert_eq!(image_matrices(&raw), vec![[20., 0., 0., 12., 30., 766.]]);
}

#[test]
fn background_repeat_tiles_share_one_xobject() {
    for (mode, count) in [("repeat", 12), ("repeat-x", 3), ("repeat-y", 4), ("no-repeat", 1)] {
        let pdf = specimen(&format!(
            "background-repeat: {mode}; background-position: 0 0; background-size: 20pt 10pt"
        ));
        let raw = String::from_utf8_lossy(&pdf);
        assert_eq!(image_matrices(&raw).len(), count, "{mode}");
        assert_eq!(raw.matches("/Subtype /Image").count(), 1, "{mode}");
        assert_eq!(raw.matches(" re\nW\nn").count(), 1, "{mode}");
        assert_eq!(PdfFacts::parse(&pdf).text_pages("Header"), vec![1]);
    }
}

#[test]
fn background_shorthand_resets_an_earlier_layer() {
    let pdf = specimen("background: #fff; background-size: 20pt 10pt");
    let raw = String::from_utf8_lossy(&pdf);
    assert!(raw.contains("1 1 1 rg"));
    assert!(!raw.contains("/Subtype /Image"));
    assert_eq!(PdfFacts::parse(&pdf).text_pages("Header"), vec![1]);
}

#[test]
fn background_layers_follow_block_fragments_and_existing_inline_and_cell_boxes() {
    let pdf = render(&format!(
        r#"<style>
        @page {{ size: letter; margin: 20pt }}
        .art {{ background: white url('data:image/png;base64,{WIDE_PNG}') no-repeat center / contain }}
        .new-page {{ page-break-before: always }}
        </style>
        <div class="art"><p>First</p><p class="new-page">Second</p></div>
        <p><span class="art">Inline</span></p>
        <table><tr><td class="art">Cell</td></tr></table>"#
    ));
    let facts = PdfFacts::parse(&pdf);
    assert_eq!(facts.page_count, 2);
    assert_eq!(facts.text_pages("First"), vec![1]);
    for text in ["Second", "Inline", "Cell"] {
        assert_eq!(facts.text_pages(text), vec![2]);
    }
    let raw = String::from_utf8_lossy(&pdf);
    assert_eq!(raw.matches("/Subtype /Image").count(), 1);
    assert_eq!(raw.matches("/Im1 Do").count(), 4);
    assert_eq!(raw.matches(" re\nW\nn").count(), 4);
}

#[test]
fn image_only_block_counts_as_content_for_forced_page_break() {
    let pdf = render(&format!(
        r#"<div style="width: 80pt; height: 40pt; background: url(data:image/png;base64,{WIDE_PNG}) no-repeat center / cover"></div>
        <div style="page-break-before: always">Next page</div>"#
    ));
    let facts = PdfFacts::parse(&pdf);
    assert_eq!(facts.image_count, 1);
    assert_eq!(facts.page_count, 2);
    assert_eq!(facts.text_pages("Next page"), vec![2]);
}

#[test]
fn sized_empty_body_paints_its_background() {
    let pdf = render(&format!(
        r#"<style>@page {{ size: letter; margin: 0 }}
        body {{ margin: 0; height: 200px; background: url(data:image/png;base64,{WIDE_PNG}) no-repeat center / cover }}
        </style><body></body>"#
    ));
    let raw = String::from_utf8_lossy(&pdf);
    assert_eq!(PdfFacts::parse(&pdf).image_count, 1);
    assert!(raw.contains("0 642 612 150 re\nW\nn"), "{raw}");
}

#[test]
fn svg_background_clips_both_the_box_and_the_tile_viewport() {
    use laravel_rust_pdf::MemoryResourceResolver;
    use std::sync::Arc;

    let mut resolver = MemoryResourceResolver::new();
    resolver.insert(
        "large-art.svg",
        br#"<svg viewBox="0 0 10 10"><rect x="-20" width="50" height="50" fill="navy"/></svg>"#.to_vec(),
    );
    let mut doc = Document::new().with_resolver(Arc::new(resolver));
    doc.load_html(r#"<style>@page {size:letter;margin:0} body {margin:0}</style>
        <div style="width:50pt;height:40pt;background:url(large-art.svg) no-repeat center / 20pt 10pt">Header</div>"#);
    let pdf = doc
        .output_with_options(OutputOptions::with_compression(false))
        .expect("SVG tile");
    let raw = String::from_utf8_lossy(&pdf);
    assert!(
        raw.contains("0 752 50 40 re\nW\nn\nq\n15 767 20 10 re\nW\nn\n2 0 0 -1 15 777 cm"),
        "{raw}"
    );
    assert!(
        raw.contains("-20 0 m"),
        "test artwork must extend outside the tile"
    );
}

#[test]
fn paginated_block_borders_stay_between_background_and_foreground() {
    let pdf = render(&format!(
        r#"<style>@page {{ size: letter; margin: 20pt }} body {{ margin: 0 }}</style>
        <div style="width: 100pt; border: 2pt solid black; background: red url(data:image/png;base64,{WIDE_PNG}) no-repeat center / cover">
            <div>First</div><div style="page-break-before: always; height: 40pt">Second</div>
        </div>"#
    ));
    let facts = PdfFacts::parse(&pdf);
    assert_eq!(facts.page_count, 2);
    assert_eq!(facts.text_pages("First"), vec![1]);
    assert_eq!(facts.text_pages("Second"), vec![2]);
    let raw = String::from_utf8_lossy(&pdf);
    let streams: Vec<_> = raw
        .split("\nstream\n")
        .filter_map(|stream| stream.split_once("\nendstream").map(|(content, _)| content))
        .filter(|stream| stream.contains("/Im1 Do"))
        .collect();
    assert_eq!(streams.len(), 2);

    for (stream, text, rect, edges) in [
        (
            streams[0],
            "(First) Tj",
            "20 20 100 752 re",
            ["20 772 m\n120 772 l", "120 772 m\n120 20 l", "20 772 m\n20 20 l"],
        ),
        (
            streams[1],
            "(Second) Tj",
            "20 730 100 42 re",
            [
                "120 772 m\n120 730 l",
                "20 730 m\n120 730 l",
                "20 772 m\n20 730 l",
            ],
        ),
    ] {
        let fill = stream
            .find(&format!("1 0 0 rg\n{rect}\nf\n"))
            .expect("red rectangle fill");
        let clip = stream.find(&format!("{rect}\nW\nn\n")).expect("image clip");
        let image = stream.find("/Im1 Do\n").expect("background image");
        let begin_text = stream.find("\nBT\n").expect("begin foreground text");
        let text = stream.find(text).expect("foreground text");
        let end_text = stream.find("\nET\n").expect("end foreground text");
        assert!(fill < clip && clip < image && image < begin_text && begin_text < text && text < end_text);
        assert_eq!(stream.matches("0 0 0 RG").count(), edges.len());
        for edge in edges {
            let edge_at = stream
                .find(&format!("{edge}\nS\n"))
                .unwrap_or_else(|| panic!("missing stroked edge {edge:?} in {stream}"));
            assert!(image < edge_at && edge_at < begin_text);
        }
    }
}

#[test]
fn nested_inline_text_paints_ancestor_and_inner_backgrounds_in_order() {
    for nested in [false, true] {
        let style = if nested {
            format!(
                r#"style="background: url(data:image/png;base64,{REPAIRED_PNG}) no-repeat center / 2pt 5pt""#
            )
        } else {
            String::new()
        };
        let pdf = render(&format!(
            r#"<p><span style="background: url(data:image/png;base64,{WIDE_PNG}) no-repeat center / 4pt 3pt"><strong {style}>Nested</strong></span></p>"#
        ));
        let facts = PdfFacts::parse(&pdf);
        assert_eq!(facts.image_count, if nested { 2 } else { 1 });
        let matrices = image_matrices(&String::from_utf8_lossy(&pdf));
        let sizes: Vec<_> = matrices.iter().map(|m| [m[0], m[3]]).collect();
        assert_eq!(
            sizes,
            if nested {
                vec![[4.0, 3.0], [2.0, 5.0]]
            } else {
                vec![[4.0, 3.0]]
            }
        );
        let raw = String::from_utf8_lossy(&pdf);
        let outer = raw.find("4 0 0 3 ").expect("outer background");
        let text = raw.find("(Nested) Tj").expect("foreground text");
        assert!(outer < text);
        if nested {
            let inner = raw.find("2 0 0 5 ").expect("inner background");
            assert!(outer < inner && inner < text);
        }
    }
}
