#![no_main]

use std::path::Path;

use laravel_rust_pdf_core::{
    DispositionKind, Document, DocumentInfo, EngineOptions, MediaType, OptionValue, Orientation,
    OutputOptions, PaperRect, PaperSize, ResourceLimits, content_disposition, named_paper_rect,
    validate_filename, validate_remote_url, verify_confined_path,
};
use libfuzzer_sys::fuzz_target;

const MAX_INPUT_BYTES: usize = 8 * 1024;
const MAX_INFO_FIELD_LEN: usize = 512;

fn read_f64(data: &[u8], offset: usize) -> f64 {
    let mut bytes = [0u8; 8];
    for (idx, slot) in bytes.iter_mut().enumerate() {
        *slot = data.get(offset + idx).copied().unwrap_or(0);
    }
    f64::from_le_bytes(bytes)
}

fn tight_options() -> EngineOptions {
    let mut limits = ResourceLimits::default();
    limits.max_html_bytes = 8 * 1024;
    limits.max_nesting_depth = 16;
    limits.max_pages = 4;
    limits.max_asset_bytes = 4 * 1024;
    limits.max_decoded_image_bytes = 8 * 1024;
    limits.max_asset_requests = 2;

    let mut options = EngineOptions::default();
    options.enable_remote = false;
    options.allowed_remote_hosts.clear();
    options.chroot.clear();
    options.limits = limits;
    options
}

fn assert_safe_content_disposition(kind: DispositionKind, raw: &str) {
    let must_reject = raw.is_empty()
        || raw == "."
        || raw == ".."
        || raw.contains('/')
        || raw.contains('\\')
        || raw.contains('\r')
        || raw.contains('\n')
        || raw.contains('\0')
        || raw.chars().any(char::is_control);

    let validated = validate_filename(raw);
    let header = content_disposition(kind, raw);

    if must_reject {
        assert!(
            validated.is_err(),
            "unsafe filename {raw:?} passed validate_filename"
        );
        assert!(
            header.is_err(),
            "unsafe filename {raw:?} passed content_disposition"
        );
    } else if let Ok(value) = header {
        assert!(
            validated.is_ok(),
            "validate_filename disagreed with content_disposition"
        );
        assert!(
            value.is_ascii(),
            "Content-Disposition header must be pure ASCII: {value:?}"
        );
        assert!(
            !value.contains('\r') && !value.contains('\n') && !value.contains('\0'),
            "CR/LF/NUL survived in Content-Disposition: {value:?}"
        );
        assert!(
            !value.chars().any(char::is_control),
            "control character survived in Content-Disposition: {value:?}"
        );
        let expected_prefix = match kind {
            DispositionKind::Inline => "inline; filename=",
            DispositionKind::Attachment => "attachment; filename=",
            _ => unreachable!(),
        };
        assert!(
            value.starts_with(expected_prefix),
            "unexpected Content-Disposition prefix: {value:?}"
        );
    }
}

fn truncate_str(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

fuzz_target!(|data: &[u8]| {
    if data.len() > MAX_INPUT_BYTES {
        return;
    }

    let raw = String::from_utf8_lossy(data);

    // 1. Fuzz Content-Disposition filename sanitization and header-injection invariants.
    assert_safe_content_disposition(DispositionKind::Attachment, &raw);
    assert_safe_content_disposition(DispositionKind::Inline, &raw);

    // 2. Fuzz paper size names, orientations, and media type parsing.
    let orientation = match Orientation::parse(&raw) {
        Ok(parsed) => {
            assert_eq!(Orientation::parse(parsed.as_str()).ok(), Some(parsed));
            parsed
        }
        Err(_) => {
            if data.first().copied().unwrap_or(0) & 1 != 0 {
                Orientation::Landscape
            } else {
                Orientation::Portrait
            }
        }
    };

    if let Some(rect) = named_paper_rect(&raw) {
        assert!(rect.width().is_finite() && rect.width() > 0.0);
        assert!(rect.height().is_finite() && rect.height() > 0.0);
    }
    let resolved_named = PaperSize::named(raw.as_ref()).resolve(orientation);
    assert!(resolved_named.width().is_finite() && resolved_named.width() > 0.0);
    assert!(resolved_named.height().is_finite() && resolved_named.height() > 0.0);

    let _ = MediaType::parse(&raw);

    // 3. Fuzz custom paper rectangle bounds (including NaN, Inf, inverted, and huge coords).
    let x1 = read_f64(data, 0);
    let y1 = read_f64(data, 8);
    let x2 = read_f64(data, 16);
    let y2 = read_f64(data, 24);
    let _ = PaperRect::from_dimensions(x2, y2);
    if let Ok(rect) = PaperRect::new(x1, y1, x2, y2) {
        assert!(rect.x1.is_finite() && rect.y1.is_finite());
        assert!(rect.x2.is_finite() && rect.y2.is_finite());
        assert!(rect.x2 > rect.x1 && rect.y2 > rect.y1);
        let _ = rect.with_orientation(orientation);
    }

    // 4. Fuzz PDF Info metadata strings and serialize into a minimal PDF.
    let mut info = DocumentInfo::default();
    let short = truncate_str(&raw, MAX_INFO_FIELD_LEN);
    let (k, v) = match short.split_once(':') {
        Some((k, v)) => (k, v),
        None => (short, short),
    };
    let _ = info.set_field(k, v);

    let mut doc = Document::with_options(tight_options());
    doc.load_html("<p>Header and paper fuzz check.</p>")
        .set_paper(PaperSize::named(raw.as_ref()), orientation);

    for key in ["Title", "Author", "Subject", "Keywords", "Creator", "Producer"] {
        let _ = doc.add_info(key, short);
    }
    if let Ok(bytes) = doc.output_with_options(OutputOptions::with_compression(false)) {
        assert!(bytes.starts_with(b"%PDF-1.7"));
        assert!(bytes.trim_ascii_end().ends_with(b"%%EOF"));
    }

    if doc.set_paper_rect([x1, y1, x2, y2], orientation).is_ok()
        && let Ok(bytes) = doc.output_with_options(OutputOptions::with_compression(false))
    {
        assert!(bytes.starts_with(b"%PDF-1.7"));
        assert!(bytes.trim_ascii_end().ends_with(b"%%EOF"));
    }

    // 5. Fuzz security-sensitive option parsing, path confinement, and remote URL checks.
    let mut opts = tight_options();
    let _ = opts.apply_option(k, OptionValue::from(v));
    let _ = opts.apply_option("dpi", OptionValue::Float(x1));
    assert!(
        opts.apply_option("enable_php", OptionValue::Bool(true)).is_err(),
        "enable_php=true must always be rejected"
    );
    assert!(
        verify_confined_path(Path::new(raw.as_ref()), &[]).is_err(),
        "empty chroot must always deny local reads"
    );
    assert!(
        validate_remote_url(&raw, &opts).is_err(),
        "remote URLs must be rejected when enable_remote=false"
    );
});
