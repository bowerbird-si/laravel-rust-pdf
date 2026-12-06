#![no_main]

use laravel_rust_pdf_core::{
    Document, EngineOptions, MediaType, OutputOptions, RenderOutput, ResourceLimits, decode_data_uri,
};
use libfuzzer_sys::fuzz_target;

const MAX_HTML_BYTES: usize = 32 * 1024;
const MAX_INPUT_BYTES: usize = 32 * 1024;
const MAX_NESTING_DEPTH: usize = 24;
const MAX_PAGES: usize = 8;
const MAX_ASSET_BYTES: usize = 16 * 1024;
const MAX_DECODED_IMAGE_BYTES: usize = 32 * 1024;
const MAX_ASSET_REQUESTS: usize = 4;

fn tight_options(media: MediaType) -> EngineOptions {
    let mut limits = ResourceLimits::default();
    limits.max_html_bytes = MAX_HTML_BYTES;
    limits.max_nesting_depth = MAX_NESTING_DEPTH;
    limits.max_pages = MAX_PAGES;
    limits.max_asset_bytes = MAX_ASSET_BYTES;
    limits.max_decoded_image_bytes = MAX_DECODED_IMAGE_BYTES;
    limits.max_asset_requests = MAX_ASSET_REQUESTS;

    let mut options = EngineOptions::default();
    options.enable_remote = false;
    options.allowed_remote_hosts.clear();
    options.chroot.clear();
    options.default_media_type = media;
    options.limits = limits;
    options
}

fn assert_valid_pdf(output: &RenderOutput) {
    assert!(
        output.bytes.starts_with(b"%PDF-1.7"),
        "rendered PDF must start with %PDF-1.7 header"
    );
    assert!(
        output.bytes.trim_ascii_end().ends_with(b"%%EOF"),
        "rendered PDF must end with %%EOF trailer"
    );
    assert!(
        (1..=MAX_PAGES).contains(&output.page_count),
        "rendered page_count {} out of bounds 1..={MAX_PAGES}",
        output.page_count
    );
    assert_eq!(output.media_boxes.len(), output.page_count);
    for rect in &output.media_boxes {
        let w = rect.width();
        let h = rect.height();
        assert!(w.is_finite() && w > 0.0, "invalid MediaBox width: {w}");
        assert!(h.is_finite() && h > 0.0, "invalid MediaBox height: {h}");
    }
}

fn render_checked(html: &str, media: MediaType) {
    let mut doc = Document::with_options(tight_options(media));
    doc.load_html(html);
    if let Ok(rendered) = doc.render_output(OutputOptions::with_compression(true)) {
        assert_valid_pdf(&rendered);
    }
}

fuzz_target!(|data: &[u8]| {
    if data.len() > MAX_INPUT_BYTES {
        return;
    }

    let raw = String::from_utf8_lossy(data);
    let media = if data.first().copied().unwrap_or(0) & 1 == 0 {
        MediaType::Print
    } else {
        MediaType::Screen
    };

    // Split on NUL when present so one input can pair arbitrary CSS with arbitrary SVG.
    let (css_part, svg_part) = match raw.split_once('\0') {
        Some((c, s)) => (c, s),
        None => (raw.as_ref(), raw.as_ref()),
    };

    // 1. Fuzz `<style>...</style>` CSS 2.1, CSS Paged Media (`@page`), `@font-face`, `@import`,
    //    and inline `style=""` declarations against a representative DOM skeleton.
    let safe_inline = css_part.replace('"', "'");
    let css_doc = format!(
        "<!doctype html><html><head><style>{css_part}</style></head><body>\
         <h1 id=\"h\" class=\"title\">Heading</h1>\
         <p class=\"lead\" style=\"{safe_inline}\">Body <strong>text</strong> \
         <a href=\"https://example.invalid\">link</a></p>\
         <ul><li>Item one</li><li>Item two</li></ul>\
         <table><thead><tr><th>K</th><th>V</th></tr></thead>\
         <tbody><tr><td>A</td><td>1</td></tr></tbody></table>\
         </body></html>"
    );
    render_checked(&css_doc, media);

    // 2. Fuzz inline `<svg>` vector rendering both as raw SVG markup and wrapped in `<svg>`.
    let svg_direct = format!("<!doctype html><html><body>{svg_part}</body></html>");
    render_checked(&svg_direct, media);

    let svg_wrapped = format!(
        "<!doctype html><html><body>\
         <svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 100 100\" width=\"100\" height=\"100\">\
         {svg_part}</svg></body></html>"
    );
    render_checked(&svg_wrapped, media);

    // 3. Fuzz `data:` URI decoding (for SVG/PNG/CSS/font data URIs) under tight byte limits.
    if raw.len() >= 5 && raw.as_bytes()[..5].eq_ignore_ascii_case(b"data:") {
        let _ = decode_data_uri(&raw, MAX_ASSET_BYTES);
    } else {
        let wrapped_uri = format!("data:image/svg+xml,{svg_part}");
        let _ = decode_data_uri(&wrapped_uri, MAX_ASSET_BYTES);
    }
});
