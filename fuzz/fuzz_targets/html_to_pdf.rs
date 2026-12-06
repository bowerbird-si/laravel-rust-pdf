#![no_main]

use laravel_rust_pdf_core::{
    Document, EngineOptions, MediaType, Orientation, OutputOptions, RenderOutput, ResourceLimits,
};
use libfuzzer_sys::fuzz_target;

const MAX_HTML_BYTES: usize = 32 * 1024;
const MAX_INPUT_BYTES: usize = 40 * 1024;
const MAX_NESTING_DEPTH: usize = 32;
const MAX_PAGES: usize = 16;
const MAX_ASSET_BYTES: usize = 16 * 1024;
const MAX_DECODED_IMAGE_BYTES: usize = 64 * 1024;
const MAX_ASSET_REQUESTS: usize = 8;

const ENCODINGS: [Option<&str>; 4] = [None, Some("utf-8"), Some("iso-8859-1"), Some("windows-1252")];

fn tight_options(flags: u8) -> EngineOptions {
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
    options.default_media_type = if flags & 0x01 != 0 {
        MediaType::Print
    } else {
        MediaType::Screen
    };
    options.convert_entities = flags & 0x02 == 0;
    options.enable_outline = flags & 0x04 != 0;
    options.compress = flags & 0x08 == 0;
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

fuzz_target!(|data: &[u8]| {
    if data.len() > MAX_INPUT_BYTES {
        return;
    }

    let flags = data.first().copied().unwrap_or(0);
    let html_lossy = String::from_utf8_lossy(data);

    // 1. Direct UTF-8/lossy HTML5 + CSS -> PDF pipeline with tight limits.
    let mut doc = Document::with_options(tight_options(flags));
    doc.load_html(html_lossy.as_ref());
    if flags & 0x10 != 0 {
        doc.set_paper("a4", Orientation::Landscape);
    } else {
        doc.set_paper("letter", Orientation::Portrait);
    }
    let out_opts = OutputOptions::with_compression(flags & 0x08 == 0);
    if let Ok(rendered) = doc.render_output(out_opts) {
        assert_valid_pdf(&rendered);
    }

    // 2. Raw byte decoding path (`load_html_bytes`) with varied encoding labels.
    let encoding = ENCODINGS[usize::from(flags >> 5) % ENCODINGS.len()];
    let mut byte_doc = Document::with_options(tight_options(flags ^ 0x09));
    if byte_doc.load_html_bytes(data, encoding).is_ok()
        && let Ok(rendered) = byte_doc.render_output(OutputOptions::with_compression(true))
    {
        assert_valid_pdf(&rendered);
    }
});
