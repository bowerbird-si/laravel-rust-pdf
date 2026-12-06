#![no_main]

use std::sync::Arc;

use laravel_rust_pdf_core::{
    Document, EngineOptions, FontRegistration, MemoryResourceResolver, OutputOptions, RenderOutput,
    ResourceLimits, decode_data_uri,
};
use libfuzzer_sys::fuzz_target;

const MAX_INPUT_BYTES: usize = 32 * 1024;
const MAX_DATA_URI_RAW_BYTES: usize = 8 * 1024;
const MAX_HTML_BYTES: usize = 32 * 1024;
const MAX_NESTING_DEPTH: usize = 16;
const MAX_PAGES: usize = 4;
const MAX_ASSET_BYTES: usize = 32 * 1024;
const MAX_DECODED_IMAGE_BYTES: usize = 64 * 1024;
const MAX_ASSET_REQUESTS: usize = 8;
const MAX_OUTPUT_BYTES: usize = 256 * 1024;
const MAX_DRAW_OPS: usize = 4096;

fn tight_options(compress: bool) -> EngineOptions {
    let mut limits = ResourceLimits::default();
    limits.max_html_bytes = MAX_HTML_BYTES;
    limits.max_nesting_depth = MAX_NESTING_DEPTH;
    limits.max_pages = MAX_PAGES;
    limits.max_asset_bytes = MAX_ASSET_BYTES;
    limits.max_decoded_image_bytes = MAX_DECODED_IMAGE_BYTES;
    limits.max_asset_requests = MAX_ASSET_REQUESTS;
    limits.max_output_bytes = MAX_OUTPUT_BYTES;
    limits.max_draw_ops = MAX_DRAW_OPS;

    let mut options = EngineOptions::default();
    options.enable_remote = false;
    options.allowed_remote_hosts.clear();
    options.chroot.clear();
    options.compress = compress;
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
        output.bytes.len() <= MAX_OUTPUT_BYTES,
        "rendered PDF size {} exceeds max_output_bytes {MAX_OUTPUT_BYTES}",
        output.bytes.len()
    );
    assert!(
        (1..=MAX_PAGES).contains(&output.page_count),
        "rendered page_count {} out of bounds 1..={MAX_PAGES}",
        output.page_count
    );
    assert_eq!(
        output.media_boxes.len(),
        output.page_count,
        "media_boxes length must match page_count"
    );
    for rect in &output.media_boxes {
        let w = rect.width();
        let h = rect.height();
        assert!(w.is_finite() && w > 0.0, "invalid MediaBox width: {w}");
        assert!(h.is_finite() && h > 0.0, "invalid MediaBox height: {h}");
    }
}

fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = u32::from(chunk.get(1).copied().unwrap_or(0));
        let b2 = u32::from(chunk.get(2).copied().unwrap_or(0));
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

fuzz_target!(|data: &[u8]| {
    if data.len() > MAX_INPUT_BYTES {
        return;
    }

    let flags = data.len() ^ usize::from(data.last().copied().unwrap_or(0));
    let bold = flags & 0x01 != 0;
    let italic = flags & 0x02 != 0;
    let compress = flags & 0x04 == 0;

    // 1. Raw binary TrueType font parsing, OS/2 fsType validation, registration,
    //    @font-face loading, glyph mapping, and Type0/CIDFontType2 PDF rendering.
    let mut font_resolver = MemoryResourceResolver::new();
    font_resolver.insert("face.ttf", data.to_vec());
    let mut font_doc = Document::with_options(tight_options(compress)).with_resolver(Arc::new(font_resolver));
    font_doc.register_font(
        FontRegistration::new("FuzzFont", data.to_vec())
            .with_bold(bold)
            .with_italic(italic),
    );
    font_doc.load_html(
        "<!doctype html><html><head>\
         <style>@font-face { font-family: 'FaceFont'; src: url('face.ttf'); }</style>\
         </head><body>\
         <p style=\"font-family: 'FuzzFont'\">Hi <strong>Č</strong><em>Ł</em>€ £àéû</p>\
         <p style=\"font-family: 'FaceFont'\">Face ČŁ€</p>\
         </body></html>",
    );
    if let Ok(rendered) = font_doc.render_output(OutputOptions::with_compression(compress)) {
        assert_valid_pdf(&rendered);
    }

    // 2. Direct binary raster image decoding (PNG, 16-bit PNG, JPEG) and XObject embedding
    //    under tight asset and decoded-pixel memory limits.
    let mut img_resolver = MemoryResourceResolver::new();
    img_resolver.insert("fuzz.img", data.to_vec());
    let mut img_doc = Document::with_options(tight_options(compress)).with_resolver(Arc::new(img_resolver));
    img_doc.load_html(
        "<!doctype html><html><body>\
         <p><img src=\"fuzz.img\" alt=\"fallback\"><img src=\"fuzz.img\" width=\"24\" height=\"24\"></p>\
         </body></html>",
    );
    if let Ok(rendered) = img_doc.render_output(OutputOptions::with_compression(compress)) {
        assert_valid_pdf(&rendered);
    }

    // 3. data:image/png;base64,... and data:image/jpeg;base64,... URI decoding and rendering.
    if data.len() <= MAX_DATA_URI_RAW_BYTES {
        let mime = if data.starts_with(&[0xFF, 0xD8]) || (!data.starts_with(b"\x89PNG") && flags & 0x08 != 0)
        {
            "image/jpeg"
        } else {
            "image/png"
        };
        let uri = format!("data:{mime};base64,{}", encode_base64(data));
        let decoded = decode_data_uri(&uri, MAX_ASSET_BYTES).expect("base64 data URI within asset limit");
        assert_eq!(decoded.bytes.as_slice(), data);

        let html = format!("<!doctype html><html><body><img src=\"{uri}\" alt=\"img\"></body></html>");
        let mut uri_doc = Document::with_options(tight_options(true));
        uri_doc.load_html(html);
        if let Ok(rendered) = uri_doc.render_output(OutputOptions::with_compression(true)) {
            assert_valid_pdf(&rendered);
        }
    }

    if data.len() >= 5 && data[..5].eq_ignore_ascii_case(b"data:") {
        let raw_uri = String::from_utf8_lossy(data);
        let _ = decode_data_uri(&raw_uri, MAX_ASSET_BYTES);
    }
});
