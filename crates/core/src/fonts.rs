//! Font resolution, Base 14 AFM metrics, and TrueType/OpenType Unicode embedding.
//!
//! Supports:
//! - Standards-based PDF Base 14 Type 1 fonts (Helvetica, Times-Roman, Courier + variants)
//!   using WinAnsiEncoding (`cp1252`).
//! - Caller-supplied and `@font-face` TrueType/OpenType fonts parsed with `read-fonts`,
//!   checking OS/2 `fsType` embedding permissions before embedding as PDF Type0 / CIDFontType2
//!   with `/ToUnicode` CMaps so UTF-8 text remains selectable and extractable.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use read_fonts::tables::os2::SelectionFlags;
use read_fonts::types::NameId;
use read_fonts::{FontRef, TableProvider};

use crate::error::{Diagnostic, DiagnosticKind};
use crate::options::FontRegistration;

/// Identifier of a font face used in laid-out runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum FontId {
    Base14(Base14Font),
    TrueType(usize),
}

/// Standard PDF Base 14 Type 1 font variants.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum Base14Font {
    Helvetica,
    HelveticaBold,
    HelveticaOblique,
    HelveticaBoldOblique,
    TimesRoman,
    TimesBold,
    TimesItalic,
    TimesBoldItalic,
    Courier,
    CourierBold,
    CourierOblique,
    CourierBoldOblique,
}

impl Base14Font {
    pub(crate) const fn pdf_name(self) -> &'static str {
        match self {
            Self::Helvetica => "Helvetica",
            Self::HelveticaBold => "Helvetica-Bold",
            Self::HelveticaOblique => "Helvetica-Oblique",
            Self::HelveticaBoldOblique => "Helvetica-BoldOblique",
            Self::TimesRoman => "Times-Roman",
            Self::TimesBold => "Times-Bold",
            Self::TimesItalic => "Times-Italic",
            Self::TimesBoldItalic => "Times-BoldItalic",
            Self::Courier => "Courier",
            Self::CourierBold => "Courier-Bold",
            Self::CourierOblique => "Courier-Oblique",
            Self::CourierBoldOblique => "Courier-BoldOblique",
        }
    }

    pub(crate) const fn resource_key(self) -> &'static str {
        match self {
            Self::Helvetica => "F1",
            Self::HelveticaBold => "F2",
            Self::HelveticaOblique => "F3",
            Self::HelveticaBoldOblique => "F4",
            Self::TimesRoman => "F5",
            Self::TimesBold => "F6",
            Self::TimesItalic => "F7",
            Self::TimesBoldItalic => "F8",
            Self::Courier => "F9",
            Self::CourierBold => "F10",
            Self::CourierOblique => "F11",
            Self::CourierBoldOblique => "F12",
        }
    }

    pub(crate) fn select(family: &str, bold: bool, italic: bool) -> Self {
        let lower = family.trim().to_ascii_lowercase();
        let is_mono = lower.contains("mono")
            || lower.contains("courier")
            || lower.contains("consolas")
            || lower.contains("menlo");
        let is_sans = lower.contains("sans")
            || lower.contains("helvetica")
            || lower.contains("arial")
            || lower.contains("inter")
            || lower.contains("system-ui");

        if is_mono {
            match (bold, italic) {
                (false, false) => Self::Courier,
                (true, false) => Self::CourierBold,
                (false, true) => Self::CourierOblique,
                (true, true) => Self::CourierBoldOblique,
            }
        } else if is_sans {
            match (bold, italic) {
                (false, false) => Self::Helvetica,
                (true, false) => Self::HelveticaBold,
                (false, true) => Self::HelveticaOblique,
                (true, true) => Self::HelveticaBoldOblique,
            }
        } else {
            match (bold, italic) {
                (false, false) => Self::TimesRoman,
                (true, false) => Self::TimesBold,
                (false, true) => Self::TimesItalic,
                (true, true) => Self::TimesBoldItalic,
            }
        }
    }

    /// Standard ascender ratio (em units / 1000) for top-down baseline placement.
    pub(crate) const fn ascender_ratio(self) -> f64 {
        match self {
            Self::Helvetica | Self::HelveticaBold | Self::HelveticaOblique | Self::HelveticaBoldOblique => {
                0.718
            }
            Self::TimesRoman | Self::TimesBold | Self::TimesItalic | Self::TimesBoldItalic => 0.683,
            Self::Courier | Self::CourierBold | Self::CourierOblique | Self::CourierBoldOblique => 0.629,
        }
    }

    /// Approximate advance width in 1/1000 em units for a WinAnsi byte.
    pub(crate) fn char_width_1000(self, winansi_byte: u8) -> f64 {
        match self {
            Self::Courier | Self::CourierBold | Self::CourierOblique | Self::CourierBoldOblique => 600.0,
            Self::Helvetica | Self::HelveticaBold | Self::HelveticaOblique | Self::HelveticaBoldOblique => {
                let base = helvetica_width(winansi_byte);
                if matches!(self, Self::HelveticaBold | Self::HelveticaBoldOblique) {
                    (base * 1.05).min(1000.0)
                } else {
                    base
                }
            }
            Self::TimesRoman | Self::TimesBold | Self::TimesItalic | Self::TimesBoldItalic => {
                let base = times_width(winansi_byte);
                if matches!(self, Self::TimesBold | Self::TimesBoldItalic) {
                    (base * 1.04).min(1000.0)
                } else {
                    base
                }
            }
        }
    }
}

/// Embedded TrueType font record stored in [`FontRegistry`].
#[derive(Debug, Clone)]
pub(crate) struct EmbeddedFont {
    pub(crate) family: String,
    pub(crate) postscript_name: String,
    pub(crate) bold: bool,
    pub(crate) italic: bool,
    pub(crate) data: Vec<u8>,
    pub(crate) units_per_em: u16,
    pub(crate) ascender: i16,
    pub(crate) descender: i16,
    pub(crate) cap_height: i16,
    pub(crate) bbox: [i16; 4],
    /// Map of Glyph ID -> (Unicode scalar, width in 1/1000 em units) for all glyphs used in the document.
    pub(crate) used_glyphs: BTreeMap<u16, (char, u16)>,
}

impl EmbeddedFont {
    pub(crate) fn ascender_ratio(&self) -> f64 {
        f64::from(self.ascender.max(0)) / f64::from(self.units_per_em.max(1))
    }

    pub(crate) fn resource_key(index: usize) -> String {
        format!("FT{}", index + 1)
    }
}

/// Document font registry tracking Base 14 and embedded TrueType fonts.
#[derive(Debug, Default)]
pub(crate) struct FontRegistry {
    pub(crate) embedded: Vec<EmbeddedFont>,
    pub(crate) used_base14: BTreeSet<Base14Font>,
    missing_glyph_warned: BTreeSet<char>,
}

impl FontRegistry {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Registers an explicit caller-supplied font face after verifying embedding permissions.
    pub(crate) fn register_face(&mut self, reg: &FontRegistration, diagnostics: &mut Vec<Diagnostic>) {
        self.register_raw(&reg.family, reg.bold, reg.italic, reg.data.clone(), diagnostics);
    }

    /// Registers raw TrueType/OpenType bytes under a family name.
    pub(crate) fn register_raw(
        &mut self,
        family: &str,
        bold: bool,
        italic: bool,
        data: Vec<u8>,
        diagnostics: &mut Vec<Diagnostic>,
    ) {
        let Ok(font) = FontRef::new(&data) else {
            diagnostics.push(Diagnostic::new(
                DiagnosticKind::Font,
                format!("font {family:?} could not be parsed as TrueType/OpenType"),
            ));
            return;
        };

        // Never embed a font whose OS/2 fsType forbids embedding (Restricted=0x0002 or Bitmap-only=0x0200).
        if let Ok(os2) = font.os2() {
            let fs_type = os2.fs_type();
            if (fs_type & 0x000F) == 0x0002 || (fs_type & 0x0200) != 0 {
                diagnostics.push(Diagnostic::new(
                    DiagnosticKind::Font,
                    format!("font {family:?} restricts embedding (OS/2 fsType)"),
                ));
                return;
            }
        }

        // Only TrueType outlines (`glyf`) are supported for CIDFontType2 /FontFile2
        if font.glyf().is_err() {
            diagnostics.push(Diagnostic::new(
                DiagnosticKind::Font,
                format!("font {family:?} has no TrueType glyf table for PDF CIDFontType2 embedding"),
            ));
            return;
        }

        let ps_name = read_name_string(&font, NameId::POSTSCRIPT_NAME)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| sanitize_ps_name(family));

        let head = font.head().ok();
        let hhea = font.hhea().ok();
        let os2 = font.os2().ok();

        let units_per_em = head.as_ref().map_or(1000, |h| h.units_per_em());
        let ascender = hhea.as_ref().map_or(800, |h| h.ascender().to_i16());
        let descender = hhea.as_ref().map_or(-200, |h| h.descender().to_i16());
        let cap_height = os2.as_ref().and_then(|o| o.s_cap_height()).unwrap_or(ascender);
        let bbox = head.as_ref().map_or([0, descender, 1000, ascender], |h| {
            [h.x_min(), h.y_min(), h.x_max(), h.y_max()]
        });

        self.embedded.push(EmbeddedFont {
            family: family.trim().to_owned(),
            postscript_name: sanitize_ps_name(&ps_name),
            bold,
            italic,
            data,
            units_per_em,
            ascender,
            descender,
            cap_height,
            bbox,
            used_glyphs: BTreeMap::new(),
        });
    }

    /// Scans a configured font directory for `.ttf` files and registers readable, embeddable faces.
    pub(crate) fn scan_font_dir(&mut self, dir: &Path, diagnostics: &mut Vec<Diagnostic>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        let mut paths: Vec<_> = entries.flatten().map(|e| e.path()).collect();
        paths.sort();
        for path in paths {
            let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
                continue;
            };
            if !ext.eq_ignore_ascii_case("ttf") {
                continue;
            }
            let Ok(bytes) = fs::read(&path) else {
                continue;
            };
            let Ok(font) = FontRef::new(&bytes) else {
                continue;
            };
            let family = read_name_string(&font, NameId::FAMILY_NAME).unwrap_or_else(|| {
                path.file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("Unknown")
                    .to_owned()
            });
            let (bold, italic) = font.os2().map_or((false, false), |os2| {
                let sel = os2.fs_selection();
                let is_bold = sel.contains(SelectionFlags::BOLD) || os2.us_weight_class() >= 600;
                let is_italic = sel.contains(SelectionFlags::ITALIC) || sel.contains(SelectionFlags::OBLIQUE);
                (is_bold, is_italic)
            });
            // Avoid duplicate family+weight+style registration
            if self
                .embedded
                .iter()
                .any(|f| f.family.eq_ignore_ascii_case(&family) && f.bold == bold && f.italic == italic)
            {
                continue;
            }
            self.register_raw(&family, bold, italic, bytes, diagnostics);
        }
    }

    /// Resolves a CSS font-family stack and style to a [`FontId`].
    pub(crate) fn resolve(
        &mut self,
        families: &[String],
        bold: bool,
        italic: bool,
        default_font: &str,
    ) -> FontId {
        for fam in families {
            if let Some(idx) = self.find_embedded(fam, bold, italic) {
                return FontId::TrueType(idx);
            }
            if is_explicit_base14_name(fam) {
                let b = Base14Font::select(fam, bold, italic);
                self.used_base14.insert(b);
                return FontId::Base14(b);
            }
        }
        if let Some(idx) = self.find_embedded(default_font, bold, italic) {
            return FontId::TrueType(idx);
        }
        let primary = families.first().map(String::as_str).unwrap_or(default_font);
        let b = Base14Font::select(primary, bold, italic);
        self.used_base14.insert(b);
        FontId::Base14(b)
    }

    fn find_embedded(&self, family: &str, bold: bool, italic: bool) -> Option<usize> {
        let needle = family.trim();
        // Exact weight & style match first
        if let Some(idx) = self
            .embedded
            .iter()
            .position(|f| f.family.eq_ignore_ascii_case(needle) && f.bold == bold && f.italic == italic)
        {
            return Some(idx);
        }
        // Fallback to any face in the same family
        self.embedded
            .iter()
            .position(|f| f.family.eq_ignore_ascii_case(needle))
    }

    /// Returns the ascender ratio (em units) for `font`.
    pub(crate) fn ascender_ratio(&self, font: FontId) -> f64 {
        match font {
            FontId::Base14(b) => b.ascender_ratio(),
            FontId::TrueType(idx) => self.embedded[idx].ascender_ratio(),
        }
    }

    /// Measures text width in PostScript points for `font` at `font_size` pt.
    ///
    /// Also records missing-glyph diagnostics when a character cannot be represented
    /// in the resolved font.
    pub(crate) fn measure_text(
        &mut self,
        font: FontId,
        font_size: f64,
        text: &str,
        diagnostics: &mut Vec<Diagnostic>,
    ) -> f64 {
        match font {
            FontId::Base14(b) => {
                self.used_base14.insert(b);
                let mut total = 0.0;
                for ch in text.chars() {
                    if let Some(byte) = char_to_winansi(ch) {
                        total += b.char_width_1000(byte);
                    } else {
                        self.warn_missing_glyph(ch, diagnostics);
                        total += b.char_width_1000(b'?');
                    }
                }
                total * font_size / 1000.0
            }
            FontId::TrueType(idx) => {
                let mut total = 0.0;
                let units_per_em = f64::from(self.embedded[idx].units_per_em.max(1));
                let mut missing = Vec::new();
                let mut found: Vec<(u16, char, u16)> = Vec::new();
                if let Ok(font) = FontRef::new(&self.embedded[idx].data)
                    && let Ok(cmap) = font.cmap()
                {
                    let hmtx = font.hmtx().ok();
                    for ch in text.chars() {
                        if let Some(gid) = cmap.map_codepoint(ch)
                            && let Ok(gid16) = u16::try_from(gid.to_u32())
                        {
                            let adv = hmtx.as_ref().and_then(|h| h.advance(gid)).unwrap_or(500);
                            let w1000 = ((f64::from(adv) * 1000.0) / units_per_em).round() as u16;
                            found.push((gid16, ch, w1000));
                            total += f64::from(adv) / units_per_em;
                        } else {
                            missing.push(ch);
                            total += 0.5;
                        }
                    }
                }
                for (gid, ch, w1000) in found {
                    self.embedded[idx].used_glyphs.entry(gid).or_insert((ch, w1000));
                }
                for ch in missing {
                    self.warn_missing_glyph(ch, diagnostics);
                }
                total * font_size
            }
        }
    }

    /// Encodes `text` into bytes suitable for PDF `Tj` with `font`, recording used glyphs.
    pub(crate) fn encode_for_pdf(
        &mut self,
        font: FontId,
        text: &str,
        diagnostics: &mut Vec<Diagnostic>,
    ) -> Vec<u8> {
        match font {
            FontId::Base14(b) => {
                self.used_base14.insert(b);
                let mut out = Vec::with_capacity(text.len());
                for ch in text.chars() {
                    if let Some(byte) = char_to_winansi(ch) {
                        out.push(byte);
                    } else {
                        self.warn_missing_glyph(ch, diagnostics);
                    }
                }
                out
            }
            FontId::TrueType(idx) => {
                let mut out = Vec::with_capacity(text.len() * 2);
                let units_per_em = f64::from(self.embedded[idx].units_per_em.max(1));
                let mut missing = Vec::new();
                let mut found: Vec<(u16, char, u16)> = Vec::new();
                if let Ok(font) = FontRef::new(&self.embedded[idx].data)
                    && let Ok(cmap) = font.cmap()
                {
                    let hmtx = font.hmtx().ok();
                    for ch in text.chars() {
                        if let Some(gid) = cmap.map_codepoint(ch)
                            && let Ok(gid16) = u16::try_from(gid.to_u32())
                        {
                            let adv = hmtx.as_ref().and_then(|h| h.advance(gid)).unwrap_or(500);
                            let w1000 = ((f64::from(adv) * 1000.0) / units_per_em).round() as u16;
                            found.push((gid16, ch, w1000));
                            out.extend_from_slice(&gid16.to_be_bytes());
                        } else {
                            missing.push(ch);
                        }
                    }
                }
                for (gid, ch, w1000) in found {
                    self.embedded[idx].used_glyphs.entry(gid).or_insert((ch, w1000));
                }
                for ch in missing {
                    self.warn_missing_glyph(ch, diagnostics);
                }
                out
            }
        }
    }

    fn warn_missing_glyph(&mut self, ch: char, diagnostics: &mut Vec<Diagnostic>) {
        if self.missing_glyph_warned.insert(ch) {
            diagnostics.push(Diagnostic::new(
                DiagnosticKind::MissingGlyph,
                format!("character U+{:04X} has no glyph in the active font", ch as u32),
            ));
        }
    }

    /// Finds an embedded Unicode font that supports `ch`, if any is registered.
    pub(crate) fn find_unicode_fallback(&self, ch: char, bold: bool, italic: bool) -> Option<FontId> {
        // Prefer matching bold/italic first
        for pass in 0..2 {
            for (idx, font) in self.embedded.iter().enumerate() {
                if pass == 0 && (font.bold != bold || font.italic != italic) {
                    continue;
                }
                if let Ok(font_ref) = FontRef::new(&font.data)
                    && let Ok(cmap) = font_ref.cmap()
                    && cmap.map_codepoint(ch).is_some()
                {
                    return Some(FontId::TrueType(idx));
                }
            }
        }
        None
    }
}

fn read_name_string(font: &FontRef<'_>, id: NameId) -> Option<String> {
    let name = font.name().ok()?;
    let data = name.string_data();
    for rec in name.name_record() {
        if rec.name_id() == id
            && let Ok(s) = rec.string(data)
        {
            let text = s.to_string();
            if !text.is_empty() {
                return Some(text);
            }
        }
    }
    None
}

fn is_explicit_base14_name(name: &str) -> bool {
    matches!(
        name.trim().to_ascii_lowercase().as_str(),
        "helvetica" | "times" | "times-roman" | "times new roman" | "courier" | "courier new" | "arial"
    )
}

fn sanitize_ps_name(name: &str) -> String {
    let mut out = String::new();
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
            out.push(ch);
        }
    }
    if out.is_empty() {
        "EmbeddedFont".to_owned()
    } else {
        out
    }
}

/// Maps a Unicode scalar to PDF WinAnsiEncoding (Windows-1252) byte, if representable.
pub(crate) fn char_to_winansi(ch: char) -> Option<u8> {
    let cp = ch as u32;
    if (0x20..=0x7E).contains(&cp) || (0xA0..=0xFF).contains(&cp) {
        return Some(cp as u8);
    }
    match ch {
        '\u{20AC}' => Some(0x80), // €
        '\u{201A}' => Some(0x82), // ‚
        '\u{0192}' => Some(0x83), // ƒ
        '\u{201E}' => Some(0x84), // „
        '\u{2026}' => Some(0x85), // …
        '\u{2020}' => Some(0x86), // †
        '\u{2021}' => Some(0x87), // ‡
        '\u{02C6}' => Some(0x88), // ˆ
        '\u{2030}' => Some(0x89), // ‰
        '\u{0160}' => Some(0x8A), // Š
        '\u{2039}' => Some(0x8B), // ‹
        '\u{0152}' => Some(0x8C), // Œ
        '\u{017D}' => Some(0x8E), // Ž
        '\u{2018}' => Some(0x91), // ‘
        '\u{2019}' => Some(0x92), // ’
        '\u{201C}' => Some(0x93), // “
        '\u{201D}' => Some(0x94), // ”
        '\u{2022}' => Some(0x95), // •
        '\u{2013}' => Some(0x96), // –
        '\u{2014}' => Some(0x97), // —
        '\u{02DC}' => Some(0x98), // ˜
        '\u{2122}' => Some(0x99), // ™
        '\u{0161}' => Some(0x9A), // š
        '\u{203A}' => Some(0x9B), // ›
        '\u{0153}' => Some(0x9C), // œ
        '\u{017E}' => Some(0x9E), // ž
        '\u{0178}' => Some(0x9F), // Ÿ
        _ => None,
    }
}

/// Standard Helvetica AFM advance widths (1/1000 em) for WinAnsi bytes.
fn helvetica_width(b: u8) -> f64 {
    match b {
        b' ' => 278.0,
        b'!' | b',' | b'.' | b':' | b';' | b'I' | b'i' | b'l' | b'/' | b'\\' | b'[' | b']' => 278.0,
        b'\'' => 191.0,
        b'"' | b'(' | b')' | b'-' | b'r' | b't' | b'f' => 333.0,
        b'j' => 222.0,
        b'J' | b'c' | b'k' | b's' | b'v' | b'x' | b'y' | b'z' => 500.0,
        b'0'..=b'9'
        | b'a'
        | b'b'
        | b'd'
        | b'e'
        | b'g'
        | b'h'
        | b'n'
        | b'o'
        | b'p'
        | b'q'
        | b'u'
        | b'$'
        | b'?'
        | 0x80
        | 0xA3 => 556.0,
        b'A' | b'B' | b'E' | b'K' | b'P' | b'S' | b'V' | b'X' | b'Y' => 667.0,
        b'C' | b'D' | b'H' | b'N' | b'R' | b'U' => 722.0,
        b'F' | b'T' | b'Z' | b'L' => 611.0,
        b'G' | b'O' | b'Q' => 778.0,
        b'M' | b'm' => 833.0,
        b'W' => 944.0,
        b'w' => 722.0,
        0x97 => 1000.0, // em-dash
        0x95 => 350.0,  // bullet
        _ => 556.0,
    }
}

/// Standard Times-Roman AFM advance widths (1/1000 em) for WinAnsi bytes.
fn times_width(b: u8) -> f64 {
    match b {
        b' ' | b',' | b'.' | b';' => 250.0,
        b'!' | b':' | b'(' | b')' | b'-' | b'I' | b'r' | b'[' | b']' => 333.0,
        b'\'' => 180.0,
        b'i' | b'j' | b'l' | b't' | b'/' | b'\\' => 278.0,
        b'a' | b'c' | b'e' | b'z' => 444.0,
        b's' => 389.0,
        b'0'..=b'9'
        | b'b'
        | b'd'
        | b'g'
        | b'h'
        | b'k'
        | b'n'
        | b'o'
        | b'p'
        | b'q'
        | b'u'
        | b'v'
        | b'x'
        | b'y'
        | b'$'
        | 0x80
        | 0xA3 => 500.0,
        b'f' => 333.0,
        b'm' => 778.0,
        b'w' => 722.0,
        b'A' | b'D' | b'G' | b'H' | b'K' | b'N' | b'O' | b'Q' | b'U' | b'V' | b'X' | b'Y' => 722.0,
        b'B' | b'C' | b'R' => 667.0,
        b'E' | b'L' | b'T' | b'Z' => 611.0,
        b'F' | b'P' | b'S' => 556.0,
        b'J' => 389.0,
        b'M' => 889.0,
        b'W' => 944.0,
        0x97 => 1000.0,
        0x95 => 350.0,
        _ => 500.0,
    }
}
