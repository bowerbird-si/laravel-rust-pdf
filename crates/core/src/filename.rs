//! RFC 6266 and RFC 8187 `Content-Disposition` filename validation and encoding.
//!
//! Corresponds to the filename safety behaviour of `download()` and `stream()` in
//! `barryvdh/laravel-dompdf`.

use unicode_normalization::UnicodeNormalization;

use crate::error::{PdfError, Result};

/// HTTP `Content-Disposition` type (`inline` or `attachment`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum DispositionKind {
    /// Display inline in the browser (`stream()` in PHP).
    Inline,
    /// Download as an attachment (`download()` in PHP).
    Attachment,
}

impl DispositionKind {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Inline => "inline",
            Self::Attachment => "attachment",
        }
    }
}

/// Validates `filename` and builds a safe RFC 6266 / RFC 8187 `Content-Disposition` header value.
///
/// Rejects empty names, dot path components (`.` and `..`), forward slashes (`/`),
/// backslashes (`\`), and ASCII control characters (including CR, LF, and NUL).
///
/// For valid names:
/// - Generates an ASCII fallback by transliterating Latin accents (NFD decomposition
///   with combining marks removed and common ligatures mapped) and stripping `%`.
/// - Emits a bare token when the fallback consists solely of legal HTTP token bytes,
///   or a quoted string escaping `"` and `\` otherwise.
/// - Appends `filename*=utf-8''...` percent-encoded per RFC 8187 whenever the original
///   filename differs from the ASCII fallback (for example non-ASCII characters or `%`).
///
/// ```
/// use laravel_rust_pdf_core::{DispositionKind, content_disposition};
///
/// assert_eq!(
///     content_disposition(DispositionKind::Attachment, "document.pdf").expect("valid"),
///     "attachment; filename=document.pdf"
/// );
/// assert_eq!(
///     content_disposition(DispositionKind::Inline, "Résumé été.pdf").expect("valid"),
///     "inline; filename=\"Resume ete.pdf\"; filename*=utf-8''R%C3%A9sum%C3%A9%20%C3%A9t%C3%A9.pdf"
/// );
/// assert!(content_disposition(DispositionKind::Attachment, "folder/report.pdf").is_err());
/// assert!(content_disposition(DispositionKind::Attachment, "bad\r\nname.pdf").is_err());
/// ```
pub fn content_disposition(kind: DispositionKind, filename: &str) -> Result<String> {
    validate_filename(filename)?;

    let fallback = ascii_fallback(filename);
    let needs_extended = fallback != filename;

    let mut out = String::with_capacity(filename.len() * 2 + 32);
    out.push_str(kind.as_str());
    out.push_str("; filename=");
    if is_http_token(&fallback) {
        out.push_str(&fallback);
    } else {
        out.push('"');
        for ch in fallback.chars() {
            if ch == '"' || ch == '\\' {
                out.push('\\');
            }
            out.push(ch);
        }
        out.push('"');
    }

    if needs_extended {
        out.push_str("; filename*=utf-8''");
        percent_encode_rfc8187(filename, &mut out);
    }

    Ok(out)
}

/// Validates a response filename, rejecting traversal, slashes, control characters, and dot names.
pub fn validate_filename(filename: &str) -> Result<()> {
    if filename.is_empty() || filename == "." || filename == ".." {
        return Err(PdfError::InvalidFilename(format!(
            "filename {filename:?} must not be empty or a dot path component"
        )));
    }
    if filename.contains('/') || filename.contains('\\') {
        return Err(PdfError::InvalidFilename(format!(
            "filename {filename:?} must not contain path separators"
        )));
    }
    if filename.chars().any(|c| c.is_control()) {
        return Err(PdfError::InvalidFilename(
            "filename must not contain control characters".to_owned(),
        ));
    }
    Ok(())
}

fn ascii_fallback(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '%' => continue,
            'ß' => out.push_str("ss"),
            'Æ' => out.push_str("AE"),
            'æ' => out.push_str("ae"),
            'Œ' => out.push_str("OE"),
            'œ' => out.push_str("oe"),
            'Ø' => out.push('O'),
            'ø' => out.push('o'),
            'Ł' => out.push('L'),
            'ł' => out.push('l'),
            'Đ' => out.push('D'),
            'đ' => out.push('d'),
            c if c.is_ascii() => out.push(c),
            other => {
                for decomposed in other.nfd() {
                    if decomposed.is_ascii() && !decomposed.is_control() && decomposed != '%' {
                        out.push(decomposed);
                    }
                }
            }
        }
    }
    if out.is_empty() || out.trim().is_empty() {
        "document.pdf".to_owned()
    } else {
        out
    }
}

fn is_http_token(s: &str) -> bool {
    !s.is_empty()
        && s.bytes().all(|b| {
            b.is_ascii_alphanumeric()
                || matches!(
                    b,
                    b'!' | b'#'
                        | b'$'
                        | b'&'
                        | b'\''
                        | b'*'
                        | b'+'
                        | b'-'
                        | b'.'
                        | b'^'
                        | b'_'
                        | b'`'
                        | b'|'
                        | b'~'
                )
        })
}

fn percent_encode_rfc8187(input: &str, out: &mut String) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    for &b in input.as_bytes() {
        // RFC 8187 attr-char
        let is_attr_char = b.is_ascii_alphanumeric()
            || matches!(
                b,
                b'!' | b'#' | b'$' | b'&' | b'+' | b'-' | b'.' | b'^' | b'_' | b'`' | b'|' | b'~'
            );
        if is_attr_char {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0f) as usize] as char);
        }
    }
}
