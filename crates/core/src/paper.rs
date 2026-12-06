//! Paper sizes, custom rectangles, and page orientations.
//!
//! Corresponds to `setPaper`, `getPaperSize`, and `getPaperOrientation` in
//! `barryvdh/laravel-dompdf`. Standard dimensions follow ISO 216 (A and B),
//! ISO 269 (C), ISO 217 (RA and SRA), and North American inch standards
//! converted to PostScript points (72 pt = 1 in = 25.4 mm).

use crate::error::{PdfError, Result};

/// Page orientation (`portrait` or `landscape`).
///
/// Corresponds to the orientation parameter of PHP's `Pdf::setPaper`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum Orientation {
    /// Preserves the paper axes as defined, even for naturally wide sizes like Ledger.
    #[default]
    Portrait,
    /// Rotates the page by swapping width and height once about the retained origin.
    Landscape,
}

impl Orientation {
    /// Parses a case-insensitive orientation name (`"portrait"` or `"landscape"`).
    ///
    /// ```
    /// use laravel_rust_pdf_core::Orientation;
    ///
    /// assert_eq!(Orientation::parse("LANDSCAPE").ok(), Some(Orientation::Landscape));
    /// assert_eq!(Orientation::parse("portrait").ok(), Some(Orientation::Portrait));
    /// assert!(Orientation::parse("diagonal").is_err());
    /// ```
    pub fn parse(name: &str) -> Result<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "portrait" => Ok(Self::Portrait),
            "landscape" => Ok(Self::Landscape),
            other => Err(PdfError::InvalidConfig(format!(
                "unsupported orientation {other:?}; expected \"portrait\" or \"landscape\""
            ))),
        }
    }

    /// Returns the lowercase canonical name (`"portrait"` or `"landscape"`).
    ///
    /// ```
    /// use laravel_rust_pdf_core::Orientation;
    ///
    /// assert_eq!(Orientation::Portrait.as_str(), "portrait");
    /// assert_eq!(Orientation::Landscape.as_str(), "landscape");
    /// ```
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Portrait => "portrait",
            Self::Landscape => "landscape",
        }
    }
}

/// A PDF rectangle in PostScript points `[x1, y1, x2, y2]` (lower-left and upper-right corners).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PaperRect {
    /// Lower-left X coordinate in points.
    pub x1: f64,
    /// Lower-left Y coordinate in points.
    pub y1: f64,
    /// Upper-right X coordinate in points.
    pub x2: f64,
    /// Upper-right Y coordinate in points.
    pub y2: f64,
}

impl PaperRect {
    /// Creates and validates a rectangle `[x1, y1, x2, y2]`.
    ///
    /// Rejects non-finite, zero-size, or inverted coordinates.
    ///
    /// ```
    /// use laravel_rust_pdf_core::PaperRect;
    ///
    /// let rect = PaperRect::new(0.0, 0.0, 595.28, 841.89).expect("valid A4 rect");
    /// assert!((rect.width() - 595.28).abs() < 1e-6);
    /// assert!(PaperRect::new(10.0, 0.0, 10.0, 100.0).is_err());
    /// ```
    pub fn new(x1: f64, y1: f64, x2: f64, y2: f64) -> Result<Self> {
        if !x1.is_finite() || !y1.is_finite() || !x2.is_finite() || !y2.is_finite() {
            return Err(PdfError::InvalidConfig(
                "paper rectangle coordinates must be finite numbers".to_owned(),
            ));
        }
        if x2 <= x1 || y2 <= y1 {
            return Err(PdfError::InvalidConfig(format!(
                "paper rectangle must have positive width and height, got [{x1}, {y1}, {x2}, {y2}]"
            )));
        }
        Ok(Self { x1, y1, x2, y2 })
    }

    /// Creates a rectangle starting at the origin `[0, 0, width, height]`.
    ///
    /// ```
    /// use laravel_rust_pdf_core::PaperRect;
    ///
    /// let rect = PaperRect::from_dimensions(612.0, 792.0).expect("valid letter");
    /// assert_eq!(rect.as_array(), [0.0, 0.0, 612.0, 792.0]);
    /// ```
    pub fn from_dimensions(width: f64, height: f64) -> Result<Self> {
        Self::new(0.0, 0.0, width, height)
    }

    /// Width of the rectangle in PostScript points (`x2 - x1`).
    pub fn width(self) -> f64 {
        self.x2 - self.x1
    }

    /// Height of the rectangle in PostScript points (`y2 - y1`).
    pub fn height(self) -> f64 {
        self.y2 - self.y1
    }

    /// Applies an [`Orientation`].
    ///
    /// In `Portrait`, preserves the rectangle unchanged. In `Landscape`, swaps
    /// width and height about the retained lower-left origin `(x1, y1)`.
    ///
    /// ```
    /// use laravel_rust_pdf_core::{Orientation, PaperRect};
    ///
    /// let rect = PaperRect::new(12.0, 24.0, 312.0, 424.0).expect("valid");
    /// let rotated = rect.with_orientation(Orientation::Landscape);
    /// assert_eq!(rotated.as_array(), [12.0, 24.0, 412.0, 324.0]);
    /// ```
    pub fn with_orientation(self, orientation: Orientation) -> Self {
        match orientation {
            Orientation::Portrait => self,
            Orientation::Landscape => Self {
                x1: self.x1,
                y1: self.y1,
                x2: self.x1 + self.height(),
                y2: self.y1 + self.width(),
            },
        }
    }

    /// Returns the coordinates as `[x1, y1, x2, y2]`.
    pub const fn as_array(self) -> [f64; 4] {
        [self.x1, self.y1, self.x2, self.y2]
    }
}

/// Paper specification accepted by `setPaper` (named size or custom rectangle).
///
/// Corresponds to the first parameter of PHP's `Pdf::setPaper`.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum PaperSize {
    /// A case-insensitive paper name (such as `"a4"`, `"letter"`, `"legal"`, `"statement"`).
    Named(String),
    /// A custom rectangle in PostScript points `[x1, y1, x2, y2]`.
    Custom(PaperRect),
}

impl Default for PaperSize {
    fn default() -> Self {
        Self::Named("letter".to_owned())
    }
}

impl From<&str> for PaperSize {
    fn from(name: &str) -> Self {
        Self::Named(name.to_owned())
    }
}

impl From<String> for PaperSize {
    fn from(name: String) -> Self {
        Self::Named(name)
    }
}

impl From<PaperRect> for PaperSize {
    fn from(rect: PaperRect) -> Self {
        Self::Custom(rect)
    }
}

impl PaperSize {
    /// Creates a named paper specification.
    ///
    /// ```
    /// use laravel_rust_pdf_core::PaperSize;
    ///
    /// let paper = PaperSize::named("a4");
    /// assert_eq!(paper.name(), Some("a4"));
    /// ```
    pub fn named(name: impl Into<String>) -> Self {
        Self::Named(name.into())
    }

    /// Creates a custom paper rectangle from `[x1, y1, x2, y2]` in points.
    ///
    /// ```
    /// use laravel_rust_pdf_core::PaperSize;
    ///
    /// let paper = PaperSize::custom([0.0, 0.0, 300.0, 400.0]).expect("valid rect");
    /// assert!(paper.name().is_none());
    /// ```
    pub fn custom(coords: [f64; 4]) -> Result<Self> {
        Ok(Self::Custom(PaperRect::new(
            coords[0], coords[1], coords[2], coords[3],
        )?))
    }

    /// Returns the requested name if this is a [`PaperSize::Named`] value.
    pub fn name(&self) -> Option<&str> {
        match self {
            Self::Named(name) => Some(name.as_str()),
            Self::Custom(_) => None,
        }
    }

    /// Resolves the paper size and orientation to a concrete [`PaperRect`] in points.
    ///
    /// Unknown named sizes fall back to US Letter (`612 x 792 pt`).
    ///
    /// ```
    /// use laravel_rust_pdf_core::{Orientation, PaperSize};
    ///
    /// let rect = PaperSize::named("a4").resolve(Orientation::Portrait);
    /// assert!((rect.width() - 595.28).abs() < 0.02);
    /// assert!((rect.height() - 841.89).abs() < 0.02);
    /// ```
    pub fn resolve(&self, orientation: Orientation) -> PaperRect {
        let base = match self {
            Self::Named(name) => named_paper_rect(name).unwrap_or(LETTER_RECT),
            Self::Custom(rect) => *rect,
        };
        base.with_orientation(orientation)
    }
}

const LETTER_RECT: PaperRect = PaperRect {
    x1: 0.0,
    y1: 0.0,
    x2: 612.0,
    y2: 792.0,
};

const fn mm_to_pt(mm: f64) -> f64 {
    mm * 72.0 / 25.4
}

const fn pt_rect(w: f64, h: f64) -> PaperRect {
    PaperRect {
        x1: 0.0,
        y1: 0.0,
        x2: w,
        y2: h,
    }
}

const fn mm_rect(w_mm: f64, h_mm: f64) -> PaperRect {
    pt_rect(mm_to_pt(w_mm), mm_to_pt(h_mm))
}

/// Resolves a standard named paper size (case-insensitive) to its portrait rectangle in points.
///
/// Returns `None` for unrecognized names so callers can apply fallback or error handling.
///
/// ```
/// use laravel_rust_pdf_core::named_paper_rect;
///
/// let a4 = named_paper_rect("A4").expect("A4 exists");
/// assert!((a4.width() - 595.28).abs() < 0.02);
/// assert!((a4.height() - 841.89).abs() < 0.02);
/// assert!(named_paper_rect("unknown-size").is_none());
/// ```
pub fn named_paper_rect(name: &str) -> Option<PaperRect> {
    let key = name.trim().to_ascii_lowercase();
    match key.as_str() {
        // ISO 216 A series (including 4A0 and 2A0)
        "4a0" => Some(mm_rect(1682.0, 2378.0)),
        "2a0" => Some(mm_rect(1189.0, 1682.0)),
        "a0" => Some(mm_rect(841.0, 1189.0)),
        "a1" => Some(mm_rect(594.0, 841.0)),
        "a2" => Some(mm_rect(420.0, 594.0)),
        "a3" => Some(mm_rect(297.0, 420.0)),
        "a4" => Some(mm_rect(210.0, 297.0)),
        "a5" => Some(mm_rect(148.0, 210.0)),
        "a6" => Some(mm_rect(105.0, 148.0)),
        "a7" => Some(mm_rect(74.0, 105.0)),
        "a8" => Some(mm_rect(52.0, 74.0)),
        "a9" => Some(mm_rect(37.0, 52.0)),
        "a10" => Some(mm_rect(26.0, 37.0)),

        // ISO 216 B series
        "b0" => Some(mm_rect(1000.0, 1414.0)),
        "b1" => Some(mm_rect(707.0, 1000.0)),
        "b2" => Some(mm_rect(500.0, 707.0)),
        "b3" => Some(mm_rect(353.0, 500.0)),
        "b4" => Some(mm_rect(250.0, 353.0)),
        "b5" => Some(mm_rect(176.0, 250.0)),
        "b6" => Some(mm_rect(125.0, 176.0)),
        "b7" => Some(mm_rect(88.0, 125.0)),
        "b8" => Some(mm_rect(62.0, 88.0)),
        "b9" => Some(mm_rect(44.0, 62.0)),
        "b10" => Some(mm_rect(31.0, 44.0)),

        // ISO 269 C series
        "c0" => Some(mm_rect(917.0, 1297.0)),
        "c1" => Some(mm_rect(648.0, 917.0)),
        "c2" => Some(mm_rect(458.0, 648.0)),
        "c3" => Some(mm_rect(324.0, 458.0)),
        "c4" => Some(mm_rect(229.0, 324.0)),
        "c5" => Some(mm_rect(162.0, 229.0)),
        "c6" => Some(mm_rect(114.0, 162.0)),
        "c7" => Some(mm_rect(81.0, 114.0)),
        "c8" => Some(mm_rect(57.0, 81.0)),
        "c9" => Some(mm_rect(40.0, 57.0)),
        "c10" => Some(mm_rect(28.0, 40.0)),

        // ISO 217 RA and SRA series
        "ra0" => Some(mm_rect(860.0, 1220.0)),
        "ra1" => Some(mm_rect(610.0, 860.0)),
        "ra2" => Some(mm_rect(430.0, 610.0)),
        "ra3" => Some(mm_rect(305.0, 430.0)),
        "ra4" => Some(mm_rect(215.0, 305.0)),
        "sra0" => Some(mm_rect(900.0, 1280.0)),
        "sra1" => Some(mm_rect(640.0, 900.0)),
        "sra2" => Some(mm_rect(450.0, 640.0)),
        "sra3" => Some(mm_rect(320.0, 450.0)),
        "sra4" => Some(mm_rect(225.0, 320.0)),

        // North American and envelope sizes
        "letter" | "8.5x11" => Some(pt_rect(612.0, 792.0)),
        "legal" | "8.5x14" => Some(pt_rect(612.0, 1008.0)),
        "ledger" => Some(pt_rect(1224.0, 792.0)),
        "tabloid" | "11x17" => Some(pt_rect(792.0, 1224.0)),
        // Observed PHP compatibility width for Executive (521.86 x 756 pt)
        "executive" => Some(pt_rect(521.86, 756.0)),
        "folio" => Some(pt_rect(612.0, 936.0)),
        // Statement / half-letter (5.5 x 8.5 in)
        "half-letter" | "statement" => Some(pt_rect(396.0, 612.0)),
        // Commercial #10 envelope (9.5 x 4.125 in)
        "commercial #10 envelope" => Some(pt_rect(684.0, 297.0)),
        // Catalog #10 1/2 envelope (9 x 12 in)
        "catalog #10 1/2 envelope" => Some(pt_rect(648.0, 864.0)),

        _ => None,
    }
}
