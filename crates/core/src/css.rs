//! CSS 2.1 and CSS Paged Media Level 3 parser, selector matcher, and style cascade.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::sync::{Arc, LazyLock};

use crate::error::{PdfError, Result};
use crate::html::{DomTree, NodeId, NodeKind};
use crate::options::{BaseContext, EngineOptions, MediaType};
use crate::paper::{Orientation, PaperRect, named_paper_rect};

/// sRGB color (0..=255 per channel).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Color {
    pub(crate) r: u8,
    pub(crate) g: u8,
    pub(crate) b: u8,
    pub(crate) a: u8,
}

impl Color {
    pub(crate) const BLACK: Self = Self {
        r: 0,
        g: 0,
        b: 0,
        a: 255,
    };
    pub(crate) const TRANSPARENT: Self = Self {
        r: 0,
        g: 0,
        b: 0,
        a: 0,
    };

    pub(crate) fn rgb_f32(self) -> [f32; 3] {
        [
            f32::from(self.r) / 255.0,
            f32::from(self.g) / 255.0,
            f32::from(self.b) / 255.0,
        ]
    }

    pub(crate) const fn is_visible(self) -> bool {
        self.a > 0
    }
}

/// Four-edge box lengths in PostScript points.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(crate) struct Edges {
    pub(crate) top: f64,
    pub(crate) right: f64,
    pub(crate) bottom: f64,
    pub(crate) left: f64,
}

/// Border styling for a single edge.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct BorderEdge {
    pub(crate) width: f64,
    pub(crate) color: Color,
    pub(crate) visible: bool,
}

impl Default for BorderEdge {
    fn default() -> Self {
        Self {
            width: 0.0,
            color: Color::BLACK,
            visible: false,
        }
    }
}

/// CSS `display` value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Display {
    #[default]
    Inline,
    Block,
    InlineBlock,
    ListItem,
    Table,
    TableHeaderGroup,
    TableRowGroup,
    TableFooterGroup,
    TableRow,
    TableCell,
    TableColumn,
    TableColumnGroup,
    None,
}

/// CSS `text-align` value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum TextAlign {
    #[default]
    Left,
    Center,
    Right,
    Justify,
}

/// CSS `white-space` value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum WhiteSpace {
    #[default]
    Normal,
    Pre,
    PreWrap,
    NoWrap,
}

/// CSS page break directive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum PageBreak {
    #[default]
    Auto,
    Always,
    Avoid,
}

/// CSS length value (fixed points or percentage of containing block).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Length {
    Auto,
    Pt(f64),
    Percent(f64),
}

/// A single background layer. The positioning area is resolved during layout.
#[derive(Debug, Clone)]
pub(crate) struct Background {
    pub(crate) image: Option<BackgroundImage>,
    pub(crate) repeat: BackgroundRepeat,
    pub(crate) position: [Length; 2],
    pub(crate) size: BackgroundSize,
}

#[derive(Debug, Clone)]
pub(crate) struct BackgroundImage {
    pub(crate) src: Arc<str>,
    pub(crate) base: Option<Arc<BaseContext>>,
}

impl Default for Background {
    fn default() -> Self {
        Self {
            image: None,
            repeat: BackgroundRepeat::Both,
            position: [Length::Percent(0.0); 2],
            size: BackgroundSize::Explicit([Length::Auto; 2]),
        }
    }
}

static DEFAULT_BACKGROUND: LazyLock<Arc<Background>> = LazyLock::new(Arc::default);

#[derive(Debug, Clone, Copy)]
pub(crate) enum BackgroundRepeat {
    Both,
    X,
    Y,
    Neither,
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum BackgroundSize {
    Explicit([Length; 2]),
    Cover,
    Contain,
}

/// CSS `list-style-type`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum ListStyleType {
    #[default]
    Disc,
    Circle,
    Square,
    Decimal,
    LowerAlpha,
    UpperAlpha,
    LowerRoman,
    UpperRoman,
    None,
}

/// Fully computed style for a DOM node.
#[derive(Debug, Clone)]
pub(crate) struct ComputedStyle {
    pub(crate) display: Display,
    pub(crate) margin: Edges,
    pub(crate) padding: Edges,
    pub(crate) border_top: BorderEdge,
    pub(crate) border_right: BorderEdge,
    pub(crate) border_bottom: BorderEdge,
    pub(crate) border_left: BorderEdge,
    pub(crate) border_collapse: bool,
    pub(crate) width: Length,
    pub(crate) height: Length,
    pub(crate) color: Color,
    pub(crate) background_color: Color,
    pub(crate) background: Arc<Background>,
    pub(crate) font_families: Vec<String>,
    pub(crate) font_size: f64,
    pub(crate) font_bold: bool,
    pub(crate) font_italic: bool,
    pub(crate) line_height: Option<f64>,
    pub(crate) text_align: TextAlign,
    pub(crate) underline: bool,
    pub(crate) line_through: bool,
    pub(crate) white_space: WhiteSpace,
    pub(crate) list_style_type: ListStyleType,
    pub(crate) page_break_before: PageBreak,
    pub(crate) page_break_after: PageBreak,
    pub(crate) page_break_inside: PageBreak,
}

impl ComputedStyle {
    pub(crate) fn root_default(default_font: &str) -> Self {
        Self {
            display: Display::Block,
            margin: Edges::default(),
            padding: Edges::default(),
            border_top: BorderEdge::default(),
            border_right: BorderEdge::default(),
            border_bottom: BorderEdge::default(),
            border_left: BorderEdge::default(),
            border_collapse: false,
            width: Length::Auto,
            height: Length::Auto,
            color: Color::BLACK,
            background_color: Color::TRANSPARENT,
            background: Arc::clone(&DEFAULT_BACKGROUND),
            font_families: vec![default_font.to_owned()],
            font_size: 12.0,
            font_bold: false,
            font_italic: false,
            line_height: None,
            text_align: TextAlign::Left,
            underline: false,
            line_through: false,
            white_space: WhiteSpace::Normal,
            list_style_type: ListStyleType::Disc,
            page_break_before: PageBreak::Auto,
            page_break_after: PageBreak::Auto,
            page_break_inside: PageBreak::Auto,
        }
    }

    pub(crate) fn inherit_from(parent: &Self) -> Self {
        Self {
            display: Display::Inline,
            margin: Edges::default(),
            padding: Edges::default(),
            border_top: BorderEdge::default(),
            border_right: BorderEdge::default(),
            border_bottom: BorderEdge::default(),
            border_left: BorderEdge::default(),
            border_collapse: parent.border_collapse,
            width: Length::Auto,
            height: Length::Auto,
            color: parent.color,
            background_color: Color::TRANSPARENT,
            background: Arc::clone(&DEFAULT_BACKGROUND),
            font_families: parent.font_families.clone(),
            font_size: parent.font_size,
            font_bold: parent.font_bold,
            font_italic: parent.font_italic,
            line_height: parent.line_height,
            text_align: parent.text_align,
            underline: parent.underline,
            line_through: parent.line_through,
            white_space: parent.white_space,
            list_style_type: parent.list_style_type,
            page_break_before: PageBreak::Auto,
            page_break_after: PageBreak::Auto,
            page_break_inside: PageBreak::Auto,
        }
    }

    pub(crate) fn effective_line_height(&self, font_height_ratio: f64) -> f64 {
        self.line_height
            .unwrap_or_else(|| self.font_size * font_height_ratio.max(1.0))
    }
}

/// Content token inside a `@page` margin box (`@bottom-center { content: ... }`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum MarginContentToken {
    Literal(String),
    PageCounter,
    PagesCounter,
}

/// Position of a CSS Paged Media margin box.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MarginBoxPosition {
    TopLeft,
    TopCenter,
    TopRight,
    BottomLeft,
    BottomCenter,
    BottomRight,
}

/// A parsed `@page` margin box rule.
#[derive(Debug, Clone)]
pub(crate) struct MarginBoxRule {
    pub(crate) position: MarginBoxPosition,
    pub(crate) content: Arc<[MarginContentToken]>,
    pub(crate) font_size: f64,
    pub(crate) font_family: Option<Arc<str>>,
    pub(crate) color: Color,
}

/// Pseudo-class selector on `@page`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PagePseudo {
    All,
    First,
    Left,
    Right,
}

/// A parsed `@page` rule.
#[derive(Debug, Clone)]
pub(crate) struct PageRule {
    pub(crate) pseudo: PagePseudo,
    pub(crate) size: Option<PaperRect>,
    pub(crate) margin_top: Option<f64>,
    pub(crate) margin_right: Option<f64>,
    pub(crate) margin_bottom: Option<f64>,
    pub(crate) margin_left: Option<f64>,
    pub(crate) margin_boxes: Vec<MarginBoxRule>,
}

/// Effective geometry and margin boxes for a specific page index (0-based).
#[derive(Debug, Clone)]
pub(crate) struct EffectivePageStyle {
    pub(crate) media_box: PaperRect,
    pub(crate) margin: Edges,
    pub(crate) margin_boxes: Vec<MarginBoxRule>,
}

/// A parsed `@font-face` rule.
#[derive(Debug, Clone)]
pub(crate) struct FontFaceRule {
    pub(crate) family: String,
    pub(crate) src_url: String,
    pub(crate) base: BaseContext,
    pub(crate) bold: bool,
    pub(crate) italic: bool,
}

#[derive(Debug, Clone)]
enum BackgroundDeclaration {
    Image(Option<Arc<str>>),
    Shorthand(Vec<BackgroundToken>),
}

#[derive(Debug, Clone)]
enum BackgroundToken {
    Image(Option<Arc<str>>),
    Repeat(BackgroundRepeat),
    Color(Color),
    Geometry(String),
    Slash,
}

/// A single CSS declaration (`property: value [!important]`).
#[derive(Debug, Clone)]
pub(crate) struct Declaration {
    pub(crate) property: String,
    pub(crate) value: String,
    pub(crate) important: bool,
    background: Option<BackgroundDeclaration>,
}

#[derive(Debug, Clone)]
struct SimpleSelector {
    tag: Option<String>,
    id: Option<String>,
    classes: Vec<String>,
    attrs: Vec<String>,
}

impl SimpleSelector {
    fn specificity(&self) -> (u16, u16, u16) {
        let a = u16::from(self.id.is_some());
        let b = (self.classes.len() + self.attrs.len()).min(u16::MAX as usize) as u16;
        let c = u16::from(self.tag.as_deref().is_some_and(|t| t != "*"));
        (a, b, c)
    }

    fn matches(&self, dom: &DomTree, node_id: NodeId, work: &SelectorWork) -> Result<bool> {
        let NodeKind::Element { tag, attrs, .. } = &dom.node(node_id).kind else {
            return Ok(false);
        };
        if let Some(ref req_tag) = self.tag
            && req_tag != "*"
            && !tag.eq_ignore_ascii_case(req_tag)
        {
            return Ok(false);
        }
        if let Some(ref req_id) = self.id {
            work.charge(attrs.len())?;
            let Some((_, id)) = attrs.iter().find(|(k, _)| k.eq_ignore_ascii_case("id")) else {
                return Ok(false);
            };
            work.charge(1 + id.len() / 16)?;
            if id.trim() != req_id {
                return Ok(false);
            }
        }
        if !self.classes.is_empty() {
            work.charge(attrs.len())?;
            let class_attr = attrs
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case("class"))
                .map(|(_, v)| v.as_str())
                .unwrap_or("");
            // Account for rescanning the class attribute for each required class.
            work.charge(self.classes.len().saturating_mul(1 + class_attr.len() / 16))?;
            for req_class in &self.classes {
                if !class_attr.split_ascii_whitespace().any(|c| c == req_class) {
                    return Ok(false);
                }
            }
        }
        if !self.attrs.is_empty() {
            work.charge(self.attrs.len().saturating_mul(1 + attrs.len()))?;
            for req_attr in &self.attrs {
                if !attrs.iter().any(|(k, _)| k.eq_ignore_ascii_case(req_attr)) {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Combinator {
    Descendant,
    Child,
}

#[derive(Debug, Clone)]
struct ComplexSelector {
    // Stored right-to-left: parts[0] is the target subject; combinators[i] sits between parts[i+1] and parts[i]
    parts: Vec<SimpleSelector>,
    combinators: Vec<Combinator>,
}

impl ComplexSelector {
    fn specificity(&self) -> (u16, u16, u16) {
        let mut total = (0u16, 0u16, 0u16);
        for p in &self.parts {
            let s = p.specificity();
            total.0 = total.0.saturating_add(s.0);
            total.1 = total.1.saturating_add(s.1);
            total.2 = total.2.saturating_add(s.2);
        }
        total
    }

    fn matches(&self, dom: &DomTree, node_id: NodeId, work: &SelectorWork) -> Result<bool> {
        work.charge(1)?;
        if self.parts.is_empty() || !self.parts[0].matches(dom, node_id, work)? {
            return Ok(false);
        }
        if self.parts.len() == 1 {
            return Ok(true);
        }

        let mut chain = vec![node_id];
        while let Some(parent) = dom.node(chain[chain.len() - 1]).parent {
            work.charge(1)?;
            chain.push(parent);
        }
        if self.parts.len() > chain.len() {
            return Ok(false);
        }

        // previous[j] means that the preceding part could match chain[j].
        // For descendants, a running prefix OR makes each transition O(1).
        let mut previous = vec![false; chain.len()];
        let mut current = previous.clone();
        previous[0] = true;
        for (i, part) in self.parts.iter().enumerate().skip(1) {
            work.charge(chain.len() - 1)?;
            let mut reachable = false;
            let mut any_match = false;
            for j in 1..chain.len() {
                reachable =
                    previous[j - 1] || (reachable && self.combinators[i - 1] == Combinator::Descendant);
                current[j] = reachable && part.matches(dom, chain[j], work)?;
                any_match |= current[j];
            }
            if !any_match {
                return Ok(false);
            }
            std::mem::swap(&mut previous, &mut current);
            // The recycled first row can no longer match the subject.
            current[0] = false;
        }
        Ok(true)
    }
}

/// Shared selector work budget and inline background URL cache for one layout.
pub(crate) struct SelectorWork {
    remaining: Cell<usize>,
    inline_urls: RefCell<BTreeMap<(NodeId, usize, usize), Arc<str>>>,
}

impl SelectorWork {
    pub(crate) fn new() -> Self {
        Self {
            remaining: Cell::new(10_000_000),
            inline_urls: RefCell::default(),
        }
    }

    fn charge(&self, count: usize) -> Result<()> {
        let remaining =
            self.remaining.get().checked_sub(count).ok_or_else(|| {
                PdfError::LimitExceeded("CSS selector matching work exceeded limit".to_owned())
            })?;
        self.remaining.set(remaining);
        Ok(())
    }
}

#[derive(Debug, Clone)]
struct StyleRule {
    selectors: Vec<ComplexSelector>,
    declarations: Vec<Declaration>,
    order: usize,
    base: Arc<BaseContext>,
}

/// Collected stylesheet rules for a document.
#[derive(Debug, Default, Clone)]
pub(crate) struct Stylesheet {
    rules: Vec<StyleRule>,
    pub(crate) page_rules: Vec<PageRule>,
    pub(crate) font_faces: Vec<FontFaceRule>,
    rule_count: usize,
    source_bytes: usize,
}

impl Stylesheet {
    /// Parses CSS in cascade order, resolving imports at the point where they appear.
    pub(crate) fn parse_into(
        &mut self,
        css: &str,
        options: &EngineOptions,
        base: &BaseContext,
        mut load_import: impl FnMut(&mut Self, &str) -> Result<()>,
    ) -> Result<()> {
        self.source_bytes = self
            .source_bytes
            .checked_add(css.len())
            .filter(|&total| total <= options.limits.max_css_bytes)
            .ok_or_else(|| PdfError::LimitExceeded("aggregate CSS bytes exceeded limit".to_owned()))?;
        let cleaned = strip_css_comments(css);
        self.parse_block(&cleaned, options, &Arc::new(base.clone()), 0, &mut load_import)
    }

    fn charge_rule(&mut self, max_rules: usize) -> Result<()> {
        if self.rule_count >= max_rules {
            return Err(PdfError::LimitExceeded(
                "CSS rule count exceeded limit".to_owned(),
            ));
        }
        self.rule_count += 1;
        Ok(())
    }

    fn parse_block(
        &mut self,
        input: &str,
        options: &EngineOptions,
        base: &Arc<BaseContext>,
        depth: usize,
        load_import: &mut impl FnMut(&mut Self, &str) -> Result<()>,
    ) -> Result<()> {
        let max_depth = options.limits.max_css_depth.min(64);
        let max_rules = options.limits.max_css_rules;
        let dpi = options.dpi;
        let bytes = input.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            skip_ws(bytes, &mut i);
            if i >= bytes.len() {
                break;
            }
            self.charge_rule(max_rules)?;
            if bytes[i] == b'@' {
                let start = i;
                while i < bytes.len() && bytes[i] != b'{' && bytes[i] != b';' {
                    i += 1;
                }
                let prelude = input[start..i].trim();
                if i < bytes.len() && bytes[i] == b';' {
                    i += 1;
                    if depth == 0
                        && let Some((url, media)) = parse_import_prelude(prelude)
                        && (media.is_empty() || media_matches(media, options.default_media_type))
                    {
                        load_import(self, url)?;
                    }
                    continue;
                }
                if i < bytes.len() && bytes[i] == b'{' {
                    let body = extract_braced_block(input, &mut i, max_depth - depth)?;
                    let lower = prelude.to_ascii_lowercase();
                    if lower.starts_with("@media") {
                        let query = prelude[6..].trim();
                        if media_matches(query, options.default_media_type) {
                            self.parse_block(body, options, base, depth + 1, load_import)?;
                        }
                    } else if lower.starts_with("@page") {
                        let pseudo = parse_page_pseudo(prelude[5..].trim());
                        let rule = parse_page_rule(pseudo, body, dpi, || self.charge_rule(max_rules))?;
                        self.page_rules.push(rule);
                    } else if lower.starts_with("@font-face")
                        && let Some(ff) = parse_font_face(body, base)
                    {
                        self.font_faces.push(ff);
                    }
                }
            } else {
                let sel_start = i;
                while i < bytes.len() && bytes[i] != b'{' {
                    i += 1;
                }
                if i >= bytes.len() {
                    break;
                }
                let selector_text = input[sel_start..i].trim();
                let body = extract_braced_block(input, &mut i, max_depth - depth)?;
                let selectors = parse_selector_list(selector_text);
                let declarations = parse_declarations(body);
                if !selectors.is_empty() && !declarations.is_empty() {
                    let order = self.rules.len();
                    self.rules.push(StyleRule {
                        selectors,
                        declarations,
                        order,
                        base: Arc::clone(base),
                    });
                }
            }
        }
        Ok(())
    }

    /// Computes effective page MediaBox, margins, and margin boxes for 0-based `page_index`.
    pub(crate) fn effective_page_style(&self, api_rect: PaperRect, page_index: usize) -> EffectivePageStyle {
        let mut media_box = api_rect;
        // Standard default page margin: 36pt (0.5 in) unless overridden by @page
        let mut margin = Edges {
            top: 36.0,
            right: 36.0,
            bottom: 36.0,
            left: 36.0,
        };
        let mut margin_boxes: Vec<MarginBoxRule> = Vec::new();

        for rule in &self.page_rules {
            let applies = match rule.pseudo {
                PagePseudo::All => true,
                PagePseudo::First => page_index == 0,
                PagePseudo::Right => page_index.is_multiple_of(2),
                PagePseudo::Left => page_index % 2 == 1,
            };
            if !applies {
                continue;
            }
            if let Some(sz) = rule.size {
                media_box = sz;
            }
            if let Some(v) = rule.margin_top {
                margin.top = v;
            }
            if let Some(v) = rule.margin_right {
                margin.right = v;
            }
            if let Some(v) = rule.margin_bottom {
                margin.bottom = v;
            }
            if let Some(v) = rule.margin_left {
                margin.left = v;
            }
            for mb in &rule.margin_boxes {
                margin_boxes.retain(|existing| existing.position != mb.position);
                margin_boxes.push(mb.clone());
            }
        }

        EffectivePageStyle {
            media_box,
            margin,
            margin_boxes,
        }
    }

    /// Resolves the [`ComputedStyle`] for an element node given its parent style.
    pub(crate) fn compute_style(
        &self,
        dom: &DomTree,
        node_id: NodeId,
        parent: &ComputedStyle,
        dpi: f64,
        root_font_size: f64,
        work: &SelectorWork,
    ) -> Result<ComputedStyle> {
        let mut style = ComputedStyle::inherit_from(parent);
        if let Some(tag) = dom.tag_name(node_id) {
            apply_ua_defaults(tag, &mut style);
            apply_presentational_attrs(dom, node_id, &mut style, dpi);
        }

        // Gather matching declarations sorted by (important, origin_inline, specificity, order)
        type MatchedDecl<'a> = (
            bool,
            u8,
            (u16, u16, u16),
            usize,
            &'a Declaration,
            Option<&'a Arc<BaseContext>>,
        );
        let mut matched: Vec<MatchedDecl<'_>> = Vec::new();
        for rule in &self.rules {
            let mut best_spec: Option<(u16, u16, u16)> = None;
            for sel in &rule.selectors {
                if sel.matches(dom, node_id, work)? {
                    let spec = sel.specificity();
                    if best_spec.is_none_or(|b| spec > b) {
                        best_spec = Some(spec);
                    }
                }
            }
            if let Some(spec) = best_spec {
                for decl in &rule.declarations {
                    matched.push((decl.important, 0, spec, rule.order, decl, Some(&rule.base)));
                }
            }
        }

        let inline_decls = dom.attr(node_id, "style").map(|style| {
            let mut urls = work.inline_urls.borrow_mut();
            parse_declarations_with_urls(&strip_css_comments(style), |decl, token, value| {
                // Node style text is immutable during layout. Each declaration/token
                // position names one URL, including in the background shorthand.
                let key = (node_id, decl, token);
                if let Some(src) = urls.get(&key) {
                    return Some(Some(Arc::clone(src)));
                }
                let image = background_image(value)?;
                if let Some(src) = &image {
                    urls.insert(key, Arc::clone(src));
                }
                Some(image)
            })
        });
        for (idx, decl) in inline_decls.as_deref().unwrap_or_default().iter().enumerate() {
            matched.push((decl.important, 1, (u16::MAX, 0, 0), idx, decl, None));
        }

        matched.sort_by_key(|(imp, origin, spec, order, _, _)| (*imp, *origin, *spec, *order));

        // Apply font-size first so `em` units in other properties use the resolved font-size
        for (_, _, _, _, decl, base) in &matched {
            if decl.property == "font-size" {
                apply_declaration(decl, &mut style, parent.font_size, root_font_size, dpi, *base);
            } else if decl.property == "font" {
                apply_font_shorthand(&decl.value, &mut style, parent.font_size, root_font_size, dpi);
            }
        }
        let current_em = style.font_size;
        for (_, _, _, _, decl, base) in &matched {
            if decl.property != "font-size" && decl.property != "font" {
                apply_declaration(decl, &mut style, current_em, root_font_size, dpi, *base);
            }
        }

        Ok(style)
    }
}

fn apply_ua_defaults(tag: &str, style: &mut ComputedStyle) {
    match tag {
        "html" => {
            style.display = Display::Block;
        }
        "body" => {
            style.display = Display::Block;
            style.margin = Edges {
                top: 6.0,
                right: 6.0,
                bottom: 6.0,
                left: 6.0,
            };
        }
        "div" | "section" | "article" | "header" | "footer" | "main" | "nav" | "aside" | "figure"
        | "figcaption" | "address" => {
            style.display = Display::Block;
        }
        "p" => {
            style.display = Display::Block;
            style.margin.top = 6.0;
            style.margin.bottom = 6.0;
        }
        "h1" => {
            style.display = Display::Block;
            style.font_size = 24.0;
            style.font_bold = true;
            style.margin.top = 12.0;
            style.margin.bottom = 8.0;
        }
        "h2" => {
            style.display = Display::Block;
            style.font_size = 18.0;
            style.font_bold = true;
            style.margin.top = 10.0;
            style.margin.bottom = 6.0;
        }
        "h3" => {
            style.display = Display::Block;
            style.font_size = 14.0;
            style.font_bold = true;
            style.margin.top = 8.0;
            style.margin.bottom = 5.0;
        }
        "h4" => {
            style.display = Display::Block;
            style.font_size = 12.0;
            style.font_bold = true;
            style.margin.top = 6.0;
            style.margin.bottom = 4.0;
        }
        "h5" => {
            style.display = Display::Block;
            style.font_size = 10.0;
            style.font_bold = true;
            style.margin.top = 5.0;
            style.margin.bottom = 4.0;
        }
        "h6" => {
            style.display = Display::Block;
            style.font_size = 9.0;
            style.font_bold = true;
            style.margin.top = 4.0;
            style.margin.bottom = 4.0;
        }
        "strong" | "b" => {
            style.font_bold = true;
        }
        "em" | "i" | "cite" | "var" => {
            style.font_italic = true;
        }
        "u" | "ins" => {
            style.underline = true;
        }
        "s" | "strike" | "del" => {
            style.line_through = true;
        }
        "code" | "tt" | "kbd" | "samp" => {
            style.font_families = vec!["monospace".to_owned()];
        }
        "pre" => {
            style.display = Display::Block;
            style.font_families = vec!["monospace".to_owned()];
            style.white_space = WhiteSpace::Pre;
            style.margin.top = 6.0;
            style.margin.bottom = 6.0;
        }
        "blockquote" => {
            style.display = Display::Block;
            style.margin = Edges {
                top: 8.0,
                right: 24.0,
                bottom: 8.0,
                left: 24.0,
            };
        }
        "hr" => {
            style.display = Display::Block;
            style.margin.top = 6.0;
            style.margin.bottom = 6.0;
            style.border_top = BorderEdge {
                width: 0.75,
                color: Color {
                    r: 128,
                    g: 128,
                    b: 128,
                    a: 255,
                },
                visible: true,
            };
        }
        "ul" => {
            style.display = Display::Block;
            style.margin.top = 4.0;
            style.margin.bottom = 4.0;
            style.padding.left = 20.0;
            style.list_style_type = ListStyleType::Disc;
        }
        "ol" => {
            style.display = Display::Block;
            style.margin.top = 4.0;
            style.margin.bottom = 4.0;
            style.padding.left = 20.0;
            style.list_style_type = ListStyleType::Decimal;
        }
        "li" => {
            style.display = Display::ListItem;
            style.margin.bottom = 2.0;
        }
        "table" => {
            style.display = Display::Table;
            style.margin.top = 4.0;
            style.margin.bottom = 4.0;
        }
        "thead" => style.display = Display::TableHeaderGroup,
        "tbody" => style.display = Display::TableRowGroup,
        "tfoot" => style.display = Display::TableFooterGroup,
        "tr" => style.display = Display::TableRow,
        "colgroup" => style.display = Display::TableColumnGroup,
        "col" => style.display = Display::TableColumn,
        "th" => {
            style.display = Display::TableCell;
            style.font_bold = true;
            style.padding = Edges {
                top: 2.0,
                right: 4.0,
                bottom: 2.0,
                left: 4.0,
            };
        }
        "td" => {
            style.display = Display::TableCell;
            style.padding = Edges {
                top: 2.0,
                right: 4.0,
                bottom: 2.0,
                left: 4.0,
            };
        }
        "a" => {
            style.color = Color {
                r: 0,
                g: 0,
                b: 238,
                a: 255,
            };
            style.underline = true;
        }
        "head" | "title" | "meta" | "link" | "style" | "script" | "noscript" | "template" => {
            style.display = Display::None;
        }
        _ => {}
    }
}

fn apply_presentational_attrs(dom: &DomTree, node_id: NodeId, style: &mut ComputedStyle, dpi: f64) {
    if let Some(w) = dom.attr(node_id, "width")
        && let Some(len) = parse_length_or_px(w, style.font_size, 12.0, dpi)
    {
        style.width = len;
    }
    if let Some(h) = dom.attr(node_id, "height")
        && let Some(len) = parse_length_or_px(h, style.font_size, 12.0, dpi)
    {
        style.height = len;
    }
    if let Some(align) = dom.attr(node_id, "align") {
        match align.trim().to_ascii_lowercase().as_str() {
            "center" => style.text_align = TextAlign::Center,
            "right" => style.text_align = TextAlign::Right,
            "justify" => style.text_align = TextAlign::Justify,
            "left" => style.text_align = TextAlign::Left,
            _ => {}
        }
    }
}

fn apply_font_shorthand(value: &str, style: &mut ComputedStyle, em_pt: f64, rem_pt: f64, dpi: f64) {
    let tokens: Vec<&str> = value.split_ascii_whitespace().collect();
    let mut size_idx = None;
    for (idx, tok) in tokens.iter().enumerate() {
        let lower = tok.to_ascii_lowercase();
        if lower == "bold" || lower == "bolder" {
            style.font_bold = true;
            continue;
        }
        if lower == "italic" || lower == "oblique" {
            style.font_italic = true;
            continue;
        }
        if lower == "normal" {
            continue;
        }
        let (size_part, lh_part) = tok.split_once('/').map_or((*tok, None), |(s, l)| (s, Some(l)));
        if let Some(Length::Pt(pt)) = parse_length(size_part, em_pt, rem_pt, dpi) {
            style.font_size = pt.max(1.0);
            if let Some(lh) = lh_part {
                apply_line_height(lh, style, rem_pt, dpi);
            }
            size_idx = Some(idx);
            break;
        }
    }
    if let Some(idx) = size_idx
        && idx + 1 < tokens.len()
    {
        let fam_str = tokens[idx + 1..].join(" ");
        let fams = parse_font_families(&fam_str);
        if !fams.is_empty() {
            style.font_families = fams;
        }
    }
}

fn apply_declaration(
    decl: &Declaration,
    style: &mut ComputedStyle,
    em_pt: f64,
    rem_pt: f64,
    dpi: f64,
    base: Option<&Arc<BaseContext>>,
) {
    let length = |word: &str| parse_length(word, em_pt, rem_pt, dpi);
    let val = decl.value.trim();
    match decl.property.as_str() {
        "display" => match val.to_ascii_lowercase().as_str() {
            "none" => style.display = Display::None,
            "block" => style.display = Display::Block,
            "inline" => style.display = Display::Inline,
            "inline-block" => style.display = Display::InlineBlock,
            "list-item" => style.display = Display::ListItem,
            "table" => style.display = Display::Table,
            "table-header-group" => style.display = Display::TableHeaderGroup,
            "table-row-group" => style.display = Display::TableRowGroup,
            "table-footer-group" => style.display = Display::TableFooterGroup,
            "table-row" => style.display = Display::TableRow,
            "table-cell" => style.display = Display::TableCell,
            "table-column" => style.display = Display::TableColumn,
            "table-column-group" => style.display = Display::TableColumnGroup,
            _ => {}
        },
        "margin" => {
            if let Some(e) = parse_edges(val, em_pt, rem_pt, dpi) {
                style.margin = e;
            }
        }
        "margin-top" => {
            if let Some(v) = parse_pt_only(val, em_pt, rem_pt, dpi) {
                style.margin.top = v;
            }
        }
        "margin-right" => {
            if let Some(v) = parse_pt_only(val, em_pt, rem_pt, dpi) {
                style.margin.right = v;
            }
        }
        "margin-bottom" => {
            if let Some(v) = parse_pt_only(val, em_pt, rem_pt, dpi) {
                style.margin.bottom = v;
            }
        }
        "margin-left" => {
            if let Some(v) = parse_pt_only(val, em_pt, rem_pt, dpi) {
                style.margin.left = v;
            }
        }
        "padding" => {
            if let Some(e) = parse_edges(val, em_pt, rem_pt, dpi) {
                style.padding = e;
            }
        }
        "padding-top" => {
            if let Some(v) = parse_pt_only(val, em_pt, rem_pt, dpi) {
                style.padding.top = v.max(0.0);
            }
        }
        "padding-right" => {
            if let Some(v) = parse_pt_only(val, em_pt, rem_pt, dpi) {
                style.padding.right = v.max(0.0);
            }
        }
        "padding-bottom" => {
            if let Some(v) = parse_pt_only(val, em_pt, rem_pt, dpi) {
                style.padding.bottom = v.max(0.0);
            }
        }
        "padding-left" => {
            if let Some(v) = parse_pt_only(val, em_pt, rem_pt, dpi) {
                style.padding.left = v.max(0.0);
            }
        }
        "border" => {
            let edge = parse_border_shorthand(val, style.color, em_pt, rem_pt, dpi);
            style.border_top = edge;
            style.border_right = edge;
            style.border_bottom = edge;
            style.border_left = edge;
        }
        "border-top" => {
            style.border_top = parse_border_shorthand(val, style.color, em_pt, rem_pt, dpi);
        }
        "border-right" => {
            style.border_right = parse_border_shorthand(val, style.color, em_pt, rem_pt, dpi);
        }
        "border-bottom" => {
            style.border_bottom = parse_border_shorthand(val, style.color, em_pt, rem_pt, dpi);
        }
        "border-left" => {
            style.border_left = parse_border_shorthand(val, style.color, em_pt, rem_pt, dpi);
        }
        "border-width" => {
            if let Some(w) = parse_pt_only(val, em_pt, rem_pt, dpi) {
                let w = w.max(0.0);
                style.border_top.width = w;
                style.border_right.width = w;
                style.border_bottom.width = w;
                style.border_left.width = w;
            }
        }
        "border-color" => {
            if let Some(c) = parse_color(val) {
                style.border_top.color = c;
                style.border_right.color = c;
                style.border_bottom.color = c;
                style.border_left.color = c;
            }
        }
        "border-style" => {
            let vis = !val.eq_ignore_ascii_case("none") && !val.eq_ignore_ascii_case("hidden");
            style.border_top.visible = vis;
            style.border_right.visible = vis;
            style.border_bottom.visible = vis;
            style.border_left.visible = vis;
        }
        "border-collapse" => {
            style.border_collapse = val.eq_ignore_ascii_case("collapse");
        }
        "width" => {
            if let Some(len) = parse_length(val, em_pt, rem_pt, dpi) {
                style.width = len;
            }
        }
        "height" => {
            if let Some(len) = parse_length(val, em_pt, rem_pt, dpi) {
                style.height = len;
            }
        }
        "color" => {
            if let Some(c) = parse_color(val) {
                style.color = c;
            }
        }
        "background-color" => {
            if let Some(c) = parse_color(val) {
                style.background_color = c;
            }
        }
        "background-image" => {
            if let Some(BackgroundDeclaration::Image(src)) = &decl.background {
                Arc::make_mut(&mut style.background).image = src.as_ref().map(|src| BackgroundImage {
                    src: Arc::clone(src),
                    base: base.cloned(),
                });
            }
        }
        "background-repeat" => {
            if let Some(repeat) = background_repeat(val) {
                Arc::make_mut(&mut style.background).repeat = repeat;
            }
        }
        "background-position" => {
            let words: Vec<_> = val.split_ascii_whitespace().take(3).collect();
            if let Some(position) = background_position(&words, length) {
                Arc::make_mut(&mut style.background).position = position;
            }
        }
        "background-size" => {
            let words: Vec<_> = val.split_ascii_whitespace().take(3).collect();
            if let Some(size) = background_size(&words, length) {
                Arc::make_mut(&mut style.background).size = size;
            }
        }
        "background" => {
            if let Some(BackgroundDeclaration::Shorthand(tokens)) = &decl.background
                && let Some((background, color)) = background_shorthand(tokens, length, base)
            {
                style.background = Arc::new(background);
                style.background_color = color;
            }
        }
        "font-family" => {
            let fams = parse_font_families(val);
            if !fams.is_empty() {
                style.font_families = fams;
            }
        }
        "font-size" => {
            let lower = val.to_ascii_lowercase();
            let resolved = match lower.as_str() {
                "xx-small" => Some(7.0),
                "x-small" => Some(8.0),
                "small" => Some(10.0),
                "medium" => Some(12.0),
                "large" => Some(14.0),
                "x-large" => Some(18.0),
                "xx-large" => Some(24.0),
                "smaller" => Some((em_pt * 0.85).max(1.0)),
                "larger" => Some(em_pt * 1.2),
                _ => match parse_length(val, em_pt, rem_pt, dpi) {
                    Some(Length::Pt(pt)) => Some(pt.max(1.0)),
                    Some(Length::Percent(pct)) => Some((em_pt * pct / 100.0).max(1.0)),
                    _ => None,
                },
            };
            if let Some(pt) = resolved {
                style.font_size = pt;
            }
        }
        "font-weight" => {
            let lower = val.to_ascii_lowercase();
            if lower == "bold" || lower == "bolder" {
                style.font_bold = true;
            } else if lower == "normal" || lower == "lighter" {
                style.font_bold = false;
            } else if let Ok(num) = lower.parse::<u32>() {
                style.font_bold = num >= 600;
            }
        }
        "font-style" => {
            let lower = val.to_ascii_lowercase();
            style.font_italic = lower == "italic" || lower == "oblique";
        }
        "line-height" => {
            apply_line_height(val, style, rem_pt, dpi);
        }
        "text-align" => match val.to_ascii_lowercase().as_str() {
            "left" | "start" => style.text_align = TextAlign::Left,
            "center" => style.text_align = TextAlign::Center,
            "right" | "end" => style.text_align = TextAlign::Right,
            "justify" => style.text_align = TextAlign::Justify,
            _ => {}
        },
        "text-decoration" | "text-decoration-line" => {
            let lower = val.to_ascii_lowercase();
            if lower == "none" {
                style.underline = false;
                style.line_through = false;
            } else {
                if lower.contains("underline") {
                    style.underline = true;
                }
                if lower.contains("line-through") {
                    style.line_through = true;
                }
            }
        }
        "white-space" => match val.to_ascii_lowercase().as_str() {
            "normal" => style.white_space = WhiteSpace::Normal,
            "pre" => style.white_space = WhiteSpace::Pre,
            "pre-wrap" | "pre-line" => style.white_space = WhiteSpace::PreWrap,
            "nowrap" => style.white_space = WhiteSpace::NoWrap,
            _ => {}
        },
        "list-style-type" | "list-style" => {
            let lower = val.to_ascii_lowercase();
            if lower.contains("none") {
                style.list_style_type = ListStyleType::None;
            } else if lower.contains("decimal") {
                style.list_style_type = ListStyleType::Decimal;
            } else if lower.contains("lower-alpha") || lower.contains("lower-latin") {
                style.list_style_type = ListStyleType::LowerAlpha;
            } else if lower.contains("upper-alpha") || lower.contains("upper-latin") {
                style.list_style_type = ListStyleType::UpperAlpha;
            } else if lower.contains("lower-roman") {
                style.list_style_type = ListStyleType::LowerRoman;
            } else if lower.contains("upper-roman") {
                style.list_style_type = ListStyleType::UpperRoman;
            } else if lower.contains("circle") {
                style.list_style_type = ListStyleType::Circle;
            } else if lower.contains("square") {
                style.list_style_type = ListStyleType::Square;
            } else if lower.contains("disc") {
                style.list_style_type = ListStyleType::Disc;
            }
        }
        "page-break-before" | "break-before" => {
            style.page_break_before = parse_page_break(val);
        }
        "page-break-after" | "break-after" => {
            style.page_break_after = parse_page_break(val);
        }
        "page-break-inside" | "break-inside" => {
            style.page_break_inside = parse_page_break(val);
        }
        _ => {}
    }
}

/// Parse a single URL, leaving unsupported layers and functions untouched in the cascade.
fn background_image(value: &str) -> Option<Option<Arc<str>>> {
    if value.eq_ignore_ascii_case("none") {
        return Some(None);
    }
    let raw = value
        .get(..4)
        .filter(|prefix| prefix.eq_ignore_ascii_case("url("))
        .and_then(|_| value[4..].strip_suffix(')'))?
        .trim_ascii();
    let mut chars = raw.chars().peekable();
    let quote = chars.next_if(|&c| matches!(c, '\'' | '"'));
    let mut decoded = String::new();
    while let Some(c) = chars.next() {
        if Some(c) == quote {
            return (chars.next().is_none() && !decoded.is_empty()).then(|| Some(Arc::from(decoded)));
        }
        if c == '\\' {
            let first = chars.next()?;
            if first.is_ascii_hexdigit() {
                let mut scalar = first.to_digit(16)?;
                for _ in 1..6 {
                    let Some(next) = chars.next_if(char::is_ascii_hexdigit) else {
                        break;
                    };
                    scalar = scalar * 16 + next.to_digit(16)?;
                }
                if chars.next_if(|c| c.is_ascii_whitespace()) == Some('\r') {
                    chars.next_if_eq(&'\n');
                }
                decoded.push(
                    char::from_u32(scalar)
                        .filter(|&ch| ch != '\0')
                        .unwrap_or('\u{fffd}'),
                );
            } else if is_css_newline(first) {
                quote?;
                if first == '\r' {
                    chars.next_if_eq(&'\n');
                }
            } else {
                decoded.push(first);
            }
        } else {
            if matches!(c, '\0' | '\n' | '\r' | '\x0c')
                || (quote.is_none() && (c.is_ascii_whitespace() || matches!(c, '(' | ')' | '\'' | '"')))
            {
                return None;
            }
            decoded.push(c);
        }
    }
    (quote.is_none() && !decoded.is_empty()).then(|| Some(Arc::from(decoded)))
}

fn background_repeat(value: &str) -> Option<BackgroundRepeat> {
    match value.to_ascii_lowercase().as_str() {
        "repeat" => Some(BackgroundRepeat::Both),
        "repeat-x" => Some(BackgroundRepeat::X),
        "repeat-y" => Some(BackgroundRepeat::Y),
        "no-repeat" => Some(BackgroundRepeat::Neither),
        _ => None,
    }
}

fn background_position(words: &[&str], length: impl Fn(&str) -> Option<Length>) -> Option<[Length; 2]> {
    fn axis(word: &str) -> Option<usize> {
        match word {
            "left" | "right" => Some(0),
            "top" | "bottom" => Some(1),
            _ => None,
        }
    }

    let (a, b) = match words {
        [a] => (a.to_ascii_lowercase(), "center".to_owned()),
        [a, b] => (a.to_ascii_lowercase(), b.to_ascii_lowercase()),
        _ => return None,
    };
    let parse = |word: &str| match word {
        "left" | "top" => Some(Length::Percent(0.0)),
        "center" => Some(Length::Percent(50.0)),
        "right" | "bottom" => Some(Length::Percent(100.0)),
        _ => length(word).filter(|v| *v != Length::Auto),
    };
    let aa = axis(&a);
    let bb = axis(&b);
    if aa.is_some() && aa == bb {
        return None;
    }
    let (first, second) = (parse(&a)?, parse(&b)?);
    let reversed = aa == Some(1) || bb == Some(0);
    if reversed && words.len() == 2 && [a.as_str(), b.as_str()].iter().any(|w| length(w).is_some()) {
        return None;
    }
    Some(if reversed {
        [second, first]
    } else {
        [first, second]
    })
}

fn background_size(words: &[&str], length: impl Fn(&str) -> Option<Length>) -> Option<BackgroundSize> {
    let size = |word| match length(word)? {
        Length::Auto => Some(Length::Auto),
        v @ (Length::Pt(n) | Length::Percent(n)) if n >= 0.0 => Some(v),
        _ => None,
    };
    match words {
        [word] if word.eq_ignore_ascii_case("cover") => Some(BackgroundSize::Cover),
        [word] if word.eq_ignore_ascii_case("contain") => Some(BackgroundSize::Contain),
        [w] => Some(BackgroundSize::Explicit([size(w)?, Length::Auto])),
        [w, h] => Some(BackgroundSize::Explicit([size(w)?, size(h)?])),
        _ => None,
    }
}

/// Split the shorthand without breaking quoted strings or function arguments.
fn background_words(value: &str) -> Option<Vec<&str>> {
    let mut words = Vec::new();
    let (mut quote, mut depth, mut start) = (None, 0usize, 0);
    let mut chars = value.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        if c == '\\' {
            let end = i + css_escape_len(value.as_bytes(), i);
            if end == i + 1 {
                return None;
            }
            while chars.next_if(|&(offset, _)| offset < end).is_some() {}
        } else if let Some(q) = quote {
            if is_css_newline(c) {
                return None;
            }
            if c == q {
                quote = None;
            }
        } else {
            match c {
                '\'' | '"' => quote = Some(c),
                '(' => depth += 1,
                ')' => depth = depth.checked_sub(1)?,
                c if depth == 0 && (c.is_ascii_whitespace() || c == '/') => {
                    if start < i {
                        words.push(&value[start..i]);
                    }
                    if c == '/' {
                        words.push("/");
                    }
                    if words.len() > 8 {
                        return None;
                    }
                    start = i + 1;
                }
                _ => {}
            }
        }
    }
    if start < value.len() {
        words.push(&value[start..]);
    }
    (depth == 0 && quote.is_none() && words.len() <= 8).then_some(words)
}

fn background_tokens(
    value: &str,
    mut image_url: impl FnMut(usize, &str) -> Option<Option<Arc<str>>>,
) -> Option<Vec<BackgroundToken>> {
    background_words(value)?
        .into_iter()
        .enumerate()
        .map(|(index, word)| {
            if let Some(image) = image_url(index, word) {
                Some(BackgroundToken::Image(image))
            } else if let Some(repeat) = background_repeat(word) {
                Some(BackgroundToken::Repeat(repeat))
            } else if let Some(color) = parse_color(word) {
                Some(BackgroundToken::Color(color))
            } else if word == "/" {
                Some(BackgroundToken::Slash)
            } else if word.len() <= 128 {
                // Position/size keywords or a dimensional token. Any unsupported token
                // will be rejected when computing the style, including unknown functions.
                Some(BackgroundToken::Geometry(word.to_owned()))
            } else {
                None
            }
        })
        .collect()
}

fn background_shorthand(
    tokens: &[BackgroundToken],
    length: impl Fn(&str) -> Option<Length> + Copy,
    base: Option<&Arc<BaseContext>>,
) -> Option<(Background, Color)> {
    let (mut image, mut repeat, mut color, mut position, mut size) = (None, None, None, None, None);
    let mut tokens = tokens;
    while let [token, rest @ ..] = tokens {
        tokens = rest;
        match token {
            BackgroundToken::Image(src) if image.is_none() => image = Some(src),
            BackgroundToken::Repeat(v) if repeat.is_none() => repeat = Some(*v),
            BackgroundToken::Color(v) if color.is_none() => color = Some(*v),
            BackgroundToken::Geometry(word) if position.is_none() => {
                if let [BackgroundToken::Geometry(next), tail @ ..] = tokens
                    && let Some(v) = background_position(&[word, next], length)
                {
                    position = Some(v);
                    tokens = tail;
                } else {
                    position = Some(background_position(&[word], length)?);
                }
                if let [
                    BackgroundToken::Slash,
                    BackgroundToken::Geometry(first),
                    tail @ ..,
                ] = tokens
                {
                    tokens = tail;
                    if let [BackgroundToken::Geometry(second), rest @ ..] = tail
                        && let Some(v) = background_size(&[first, second], length)
                    {
                        size = Some(v);
                        tokens = rest;
                    } else {
                        size = Some(background_size(&[first], length)?);
                    }
                }
            }
            _ => return None,
        }
    }

    let defaults = Background::default();
    let background = Background {
        image: image.and_then(|src| src.as_ref()).map(|src| BackgroundImage {
            src: Arc::clone(src),
            base: base.cloned(),
        }),
        repeat: repeat.unwrap_or(defaults.repeat),
        position: position.unwrap_or(defaults.position),
        size: size.unwrap_or(defaults.size),
    };
    Some((background, color.unwrap_or(Color::TRANSPARENT)))
}

fn apply_line_height(val: &str, style: &mut ComputedStyle, rem_pt: f64, dpi: f64) {
    let trimmed = val.trim();
    if trimmed.eq_ignore_ascii_case("normal") {
        style.line_height = None;
    } else if let Ok(mult) = trimmed.parse::<f64>()
        && mult.is_finite()
        && mult > 0.0
    {
        style.line_height = Some(style.font_size * mult);
    } else if let Some(len) = parse_length(trimmed, style.font_size, rem_pt, dpi) {
        match len {
            Length::Pt(pt) if pt > 0.0 => style.line_height = Some(pt),
            Length::Percent(pct) if pct > 0.0 => {
                style.line_height = Some(style.font_size * pct / 100.0);
            }
            _ => {}
        }
    }
}

fn parse_page_break(val: &str) -> PageBreak {
    match val.trim().to_ascii_lowercase().as_str() {
        "always" | "page" | "left" | "right" => PageBreak::Always,
        "avoid" | "avoid-page" => PageBreak::Avoid,
        _ => PageBreak::Auto,
    }
}

fn parse_border_shorthand(val: &str, default_color: Color, em_pt: f64, rem_pt: f64, dpi: f64) -> BorderEdge {
    let lower = val.trim().to_ascii_lowercase();
    if lower == "none" || lower == "0" {
        return BorderEdge::default();
    }
    let mut edge = BorderEdge {
        width: 0.75,
        color: default_color,
        visible: true,
    };
    for tok in val.split_ascii_whitespace() {
        let tl = tok.to_ascii_lowercase();
        if tl == "none" || tl == "hidden" {
            edge.visible = false;
            edge.width = 0.0;
            continue;
        }
        if matches!(
            tl.as_str(),
            "solid" | "dashed" | "dotted" | "double" | "groove" | "ridge" | "inset" | "outset"
        ) {
            edge.visible = true;
            continue;
        }
        if tl == "thin" {
            edge.width = 0.75;
            continue;
        }
        if tl == "medium" {
            edge.width = 1.5;
            continue;
        }
        if tl == "thick" {
            edge.width = 2.25;
            continue;
        }
        if let Some(w) = parse_pt_only(tok, em_pt, rem_pt, dpi) {
            edge.width = w.max(0.0);
            continue;
        }
        if let Some(c) = parse_color(tok) {
            edge.color = c;
        }
    }
    if edge.width <= 0.0 {
        edge.visible = false;
    }
    edge
}

fn parse_font_families(val: &str) -> Vec<String> {
    val.split(',')
        .map(|s| s.trim().trim_matches(['"', '\'']).trim().to_owned())
        .filter(|s| !s.is_empty())
        .collect()
}

fn parse_edges(val: &str, em_pt: f64, rem_pt: f64, dpi: f64) -> Option<Edges> {
    let parts: Vec<f64> = val
        .split_ascii_whitespace()
        .filter_map(|t| {
            if t.eq_ignore_ascii_case("auto") {
                Some(0.0)
            } else {
                parse_pt_only(t, em_pt, rem_pt, dpi)
            }
        })
        .collect();
    match parts.as_slice() {
        [a] => Some(Edges {
            top: *a,
            right: *a,
            bottom: *a,
            left: *a,
        }),
        [v, h] => Some(Edges {
            top: *v,
            right: *h,
            bottom: *v,
            left: *h,
        }),
        [t, h, b] => Some(Edges {
            top: *t,
            right: *h,
            bottom: *b,
            left: *h,
        }),
        [t, r, b, l] => Some(Edges {
            top: *t,
            right: *r,
            bottom: *b,
            left: *l,
        }),
        _ => None,
    }
}

pub(crate) fn parse_length(val: &str, em_pt: f64, rem_pt: f64, dpi: f64) -> Option<Length> {
    let t = val.trim().to_ascii_lowercase();
    if t == "auto" {
        return Some(Length::Auto);
    }
    if t == "0" {
        return Some(Length::Pt(0.0));
    }
    if let Some(n) = t.strip_suffix('%') {
        return n
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite())
            .map(Length::Percent);
    }
    parse_pt_only(&t, em_pt, rem_pt, dpi).map(Length::Pt)
}

fn parse_length_or_px(val: &str, em_pt: f64, rem_pt: f64, dpi: f64) -> Option<Length> {
    let t = val.trim();
    if let Ok(raw) = t.parse::<f64>()
        && raw.is_finite()
    {
        return Some(Length::Pt(raw * 72.0 / dpi.max(1.0)));
    }
    parse_length(t, em_pt, rem_pt, dpi)
}

pub(crate) fn parse_pt_only(val: &str, em_pt: f64, rem_pt: f64, dpi: f64) -> Option<f64> {
    let t = val.trim().to_ascii_lowercase();
    if t == "0" {
        return Some(0.0);
    }
    if let Some(n) = t.strip_suffix("pt") {
        n.trim().parse::<f64>().ok().filter(|v| v.is_finite())
    } else if let Some(n) = t.strip_suffix("px") {
        n.trim()
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite())
            .map(|v| v * 72.0 / dpi.max(1.0))
    } else if let Some(n) = t.strip_suffix("in") {
        n.trim()
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite())
            .map(|v| v * 72.0)
    } else if let Some(n) = t.strip_suffix("cm") {
        n.trim()
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite())
            .map(|v| v * 72.0 / 2.54)
    } else if let Some(n) = t.strip_suffix("mm") {
        n.trim()
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite())
            .map(|v| v * 72.0 / 25.4)
    } else if let Some(n) = t.strip_suffix("pc") {
        n.trim()
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite())
            .map(|v| v * 12.0)
    } else if let Some(n) = t.strip_suffix("rem") {
        n.trim()
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite())
            .map(|v| v * rem_pt)
    } else if let Some(n) = t.strip_suffix("em") {
        n.trim()
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite())
            .map(|v| v * em_pt)
    } else {
        None
    }
}

/// Parses CSS hex, `rgb()`, `rgba()`, and CSS named colors.
pub(crate) fn parse_color(raw: &str) -> Option<Color> {
    let t = raw.trim().to_ascii_lowercase();
    if t == "transparent" {
        return Some(Color::TRANSPARENT);
    }
    if let Some(hex) = t.strip_prefix('#') {
        return parse_hex_color(hex);
    }
    if let Some(inner) = t.strip_prefix("rgb(").and_then(|s| s.strip_suffix(')')) {
        let parts: Vec<&str> = inner.split([',', ' ']).filter(|s| !s.is_empty()).collect();
        if parts.len() >= 3 {
            let r = parse_rgb_component(parts[0])?;
            let g = parse_rgb_component(parts[1])?;
            let b = parse_rgb_component(parts[2])?;
            return Some(Color { r, g, b, a: 255 });
        }
        return None;
    }
    if let Some(inner) = t.strip_prefix("rgba(").and_then(|s| s.strip_suffix(')')) {
        let parts: Vec<&str> = inner.split([',', ' ']).filter(|s| !s.is_empty()).collect();
        if parts.len() >= 4 {
            let r = parse_rgb_component(parts[0])?;
            let g = parse_rgb_component(parts[1])?;
            let b = parse_rgb_component(parts[2])?;
            let alpha = parts[3].parse::<f64>().ok()?.clamp(0.0, 1.0);
            return Some(Color {
                r,
                g,
                b,
                a: (alpha * 255.0).round() as u8,
            });
        }
        return None;
    }
    named_color(&t)
}

fn parse_rgb_component(s: &str) -> Option<u8> {
    let t = s.trim();
    if let Some(p) = t.strip_suffix('%') {
        let pct = p.parse::<f64>().ok()?.clamp(0.0, 100.0);
        Some((pct * 2.55).round() as u8)
    } else {
        let v = t.parse::<f64>().ok()?.clamp(0.0, 255.0);
        Some(v.round() as u8)
    }
}

fn parse_hex_color(hex: &str) -> Option<Color> {
    let bytes = hex.as_bytes();
    match bytes.len() {
        3 => {
            let r = hex_digit(bytes[0])? * 17;
            let g = hex_digit(bytes[1])? * 17;
            let b = hex_digit(bytes[2])? * 17;
            Some(Color { r, g, b, a: 255 })
        }
        4 => {
            let r = hex_digit(bytes[0])? * 17;
            let g = hex_digit(bytes[1])? * 17;
            let b = hex_digit(bytes[2])? * 17;
            let a = hex_digit(bytes[3])? * 17;
            Some(Color { r, g, b, a })
        }
        6 => {
            let r = (hex_digit(bytes[0])? << 4) | hex_digit(bytes[1])?;
            let g = (hex_digit(bytes[2])? << 4) | hex_digit(bytes[3])?;
            let b = (hex_digit(bytes[4])? << 4) | hex_digit(bytes[5])?;
            Some(Color { r, g, b, a: 255 })
        }
        8 => {
            let r = (hex_digit(bytes[0])? << 4) | hex_digit(bytes[1])?;
            let g = (hex_digit(bytes[2])? << 4) | hex_digit(bytes[3])?;
            let b = (hex_digit(bytes[4])? << 4) | hex_digit(bytes[5])?;
            let a = (hex_digit(bytes[6])? << 4) | hex_digit(bytes[7])?;
            Some(Color { r, g, b, a })
        }
        _ => None,
    }
}

const fn hex_digit(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn named_color(name: &str) -> Option<Color> {
    let rgb = match name {
        "black" => (0, 0, 0),
        "silver" => (192, 192, 192),
        "gray" | "grey" => (128, 128, 128),
        "white" => (255, 255, 255),
        "maroon" => (128, 0, 0),
        "red" => (255, 0, 0),
        "purple" => (128, 0, 128),
        "fuchsia" | "magenta" => (255, 0, 255),
        "green" => (0, 128, 0),
        "lime" => (0, 255, 0),
        "olive" => (128, 128, 0),
        "yellow" => (255, 255, 0),
        "navy" => (0, 0, 128),
        "blue" => (0, 0, 255),
        "teal" => (0, 128, 128),
        "aqua" | "cyan" => (0, 255, 255),
        "orange" => (255, 165, 0),
        "lightgray" | "lightgrey" => (211, 211, 211),
        "darkgray" | "darkgrey" => (169, 169, 169),
        "dimgray" | "dimgrey" => (105, 105, 105),
        "whitesmoke" => (245, 245, 245),
        "steelblue" => (70, 130, 180),
        "royalblue" => (65, 105, 225),
        "crimson" => (220, 20, 60),
        "darkgreen" => (0, 100, 0),
        "darkblue" => (0, 0, 139),
        "darkred" => (139, 0, 0),
        "gold" => (255, 215, 0),
        "indigo" => (75, 0, 130),
        "violet" => (238, 130, 238),
        "pink" => (255, 192, 203),
        "brown" => (165, 42, 42),
        "beige" => (245, 245, 220),
        "ivory" => (255, 255, 240),
        "coral" => (255, 127, 80),
        "tomato" => (255, 99, 71),
        "slategray" | "slategrey" => (112, 128, 144),
        "midnightblue" => (25, 25, 112),
        _ => return None,
    };
    Some(Color {
        r: rgb.0,
        g: rgb.1,
        b: rgb.2,
        a: 255,
    })
}

const fn is_css_newline(c: char) -> bool {
    matches!(c, '\r' | '\n' | '\x0c')
}

/// Length from the backslash through the complete CSS escape, including one
/// optional whitespace after a hexadecimal escape. CRLF counts as one newline.
fn css_escape_len(bytes: &[u8], slash: usize) -> usize {
    let start = slash + 1;
    let Some(&first) = bytes.get(start) else {
        return 1;
    };
    let hex = bytes[start..]
        .iter()
        .take(6)
        .take_while(|b| b.is_ascii_hexdigit())
        .count();
    let end = start + hex;
    if bytes.get(end..end + 2) == Some(b"\r\n") {
        1 + hex + 2
    } else if hex == 0 {
        1 + utf8_char_len(first)
    } else {
        1 + hex + usize::from(bytes.get(end).is_some_and(u8::is_ascii_whitespace))
    }
}

fn strip_css_comments(css: &str) -> String {
    let mut out = String::with_capacity(css.len());
    let mut chars = css.char_indices().peekable();
    let mut quote = None;
    let mut unquoted_url = false;
    while let Some((i, c)) = chars.next() {
        if c == '\\' {
            let end = i + css_escape_len(css.as_bytes(), i);
            out.push_str(&css[i..end]);
            while chars.next_if(|&(offset, _)| offset < end).is_some() {}
        } else if let Some(q) = quote {
            if q == c || is_css_newline(c) {
                quote = None;
            }
            out.push(c);
        } else if unquoted_url {
            if c == ')' {
                unquoted_url = false;
            }
            out.push(c);
        } else if c == '/' && chars.next_if(|&(_, c)| c == '*').is_some() {
            // Do not join the tokens on either side of a removed comment.
            out.push(' ');
            while let Some((_, inner)) = chars.next() {
                if inner == '*' && chars.next_if(|&(_, c)| c == '/').is_some() {
                    break;
                }
            }
        } else {
            if matches!(c, '\'' | '"') {
                quote = Some(c);
            }
            if c == '('
                && let Some(prefix) = out.len().checked_sub(3).and_then(|i| out.get(..i))
                && out[prefix.len()..].eq_ignore_ascii_case("url")
                && !prefix.ends_with(|ch: char| {
                    ch.is_alphanumeric() || matches!(ch, '-' | '_' | '\\') || !ch.is_ascii()
                })
                && !matches!(
                    chars.clone().find(|&(_, ch)| !ch.is_ascii_whitespace()),
                    Some((_, '\'' | '"'))
                )
            {
                unquoted_url = true;
            }
            out.push(c);
        }
    }
    out
}

const fn utf8_char_len(first: u8) -> usize {
    if first < 0x80 {
        1
    } else if first < 0xE0 {
        2
    } else if first < 0xF0 {
        3
    } else {
        4
    }
}

fn skip_ws(bytes: &[u8], i: &mut usize) {
    while *i < bytes.len() && bytes[*i].is_ascii_whitespace() {
        *i += 1;
    }
}

fn extract_braced_block<'a>(input: &'a str, i: &mut usize, max_depth: usize) -> Result<&'a str> {
    let bytes = input.as_bytes();
    if *i >= bytes.len() || bytes[*i] != b'{' {
        return Ok("");
    }
    if max_depth == 0 {
        return Err(PdfError::LimitExceeded(
            "CSS block nesting depth exceeded limit".to_owned(),
        ));
    }
    *i += 1;
    let start = *i;
    let mut depth = 1usize;
    let mut quote: Option<u8> = None;
    while *i < bytes.len() && depth > 0 {
        let b = bytes[*i];
        if b == b'\\' {
            *i += css_escape_len(bytes, *i);
            continue;
        }
        if let Some(q) = quote {
            if b == q || is_css_newline(char::from(b)) {
                quote = None;
            }
        } else {
            match b {
                b'\'' | b'"' => quote = Some(b),
                b'{' => {
                    if depth == max_depth {
                        return Err(PdfError::LimitExceeded(
                            "CSS block nesting depth exceeded limit".to_owned(),
                        ));
                    }
                    depth += 1;
                }
                b'}' => {
                    depth -= 1;
                    if depth == 0 {
                        let body = &input[start..*i];
                        *i += 1;
                        return Ok(body);
                    }
                }
                _ => {}
            }
        }
        *i += 1;
    }
    Ok(&input[start..*i])
}

fn media_matches(query: &str, media_type: MediaType) -> bool {
    let target = media_type.as_str();
    for item in query.split(',') {
        let lower = item.trim().to_ascii_lowercase();
        let tokens: Vec<&str> = lower.split_ascii_whitespace().collect();
        if tokens.is_empty() {
            return true;
        }
        let negated = tokens.first().is_some_and(|t| *t == "not");
        let first_media = tokens
            .iter()
            .find(|t| !matches!(**t, "only" | "not"))
            .copied()
            .unwrap_or("all");
        let matched = first_media == "all" || first_media == target || first_media.starts_with('(');
        if if negated { !matched } else { matched } {
            return true;
        }
    }
    false
}

fn parse_import_prelude(prelude: &str) -> Option<(&str, &str)> {
    if !prelude.get(..7)?.eq_ignore_ascii_case("@import") {
        return None;
    }
    let rest = prelude[7..].trim();
    let (url, media) = if rest
        .get(..4)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("url("))
    {
        rest[4..].split_once(')')?
    } else {
        let quote = rest.chars().next()?;
        if !matches!(quote, '\'' | '"') {
            return None;
        }
        rest[1..].split_once(quote)?
    };
    let url = url.trim().trim_matches(['"', '\'']).trim();
    (!url.is_empty()).then_some((url, media.trim()))
}

fn parse_page_pseudo(prelude: &str) -> PagePseudo {
    let lower = prelude.trim().to_ascii_lowercase();
    if lower.contains(":first") {
        PagePseudo::First
    } else if lower.contains(":left") {
        PagePseudo::Left
    } else if lower.contains(":right") {
        PagePseudo::Right
    } else {
        PagePseudo::All
    }
}

fn parse_page_rule(
    pseudo: PagePseudo,
    body: &str,
    dpi: f64,
    mut charge_rule: impl FnMut() -> Result<()>,
) -> Result<PageRule> {
    let mut rule = PageRule {
        pseudo,
        size: None,
        margin_top: None,
        margin_right: None,
        margin_bottom: None,
        margin_left: None,
        margin_boxes: Vec::new(),
    };

    // Split top-level declarations from nested @margin-box blocks
    let bytes = body.as_bytes();
    let mut i = 0;
    let mut decl_buf = String::new();
    while i < bytes.len() {
        skip_ws(bytes, &mut i);
        if i >= bytes.len() {
            break;
        }
        if bytes[i] == b'@' {
            let start = i;
            while i < bytes.len() && bytes[i] != b'{' && bytes[i] != b';' {
                i += 1;
            }
            let at_name = body[start..i].trim().to_ascii_lowercase();
            if i < bytes.len() && bytes[i] == b'{' {
                charge_rule()?;
                let mb_body = extract_braced_block(body, &mut i, usize::MAX)?;
                if let Some(pos) = parse_margin_box_pos(&at_name)
                    && let Some(mb) = parse_margin_box_rule(pos, mb_body, dpi)
                {
                    rule.margin_boxes.push(mb);
                }
            } else if i < bytes.len() {
                i += 1;
            }
        } else {
            let start = i;
            while i < bytes.len() && bytes[i] != b';' && bytes[i] != b'@' {
                i += 1;
            }
            decl_buf.push_str(&body[start..i]);
            decl_buf.push(';');
            if i < bytes.len() && bytes[i] == b';' {
                i += 1;
            }
        }
    }

    for decl in parse_declarations(&decl_buf) {
        match decl.property.as_str() {
            "size" => {
                if let Some(rect) = parse_page_size(&decl.value, dpi) {
                    rule.size = Some(rect);
                }
            }
            "margin" => {
                if let Some(e) = parse_edges(&decl.value, 12.0, 12.0, dpi) {
                    rule.margin_top = Some(e.top);
                    rule.margin_right = Some(e.right);
                    rule.margin_bottom = Some(e.bottom);
                    rule.margin_left = Some(e.left);
                }
            }
            "margin-top" => {
                if let Some(v) = parse_pt_only(&decl.value, 12.0, 12.0, dpi) {
                    rule.margin_top = Some(v);
                }
            }
            "margin-right" => {
                if let Some(v) = parse_pt_only(&decl.value, 12.0, 12.0, dpi) {
                    rule.margin_right = Some(v);
                }
            }
            "margin-bottom" => {
                if let Some(v) = parse_pt_only(&decl.value, 12.0, 12.0, dpi) {
                    rule.margin_bottom = Some(v);
                }
            }
            "margin-left" => {
                if let Some(v) = parse_pt_only(&decl.value, 12.0, 12.0, dpi) {
                    rule.margin_left = Some(v);
                }
            }
            _ => {}
        }
    }

    Ok(rule)
}

fn parse_margin_box_pos(at_name: &str) -> Option<MarginBoxPosition> {
    match at_name {
        "@top-left" => Some(MarginBoxPosition::TopLeft),
        "@top-center" => Some(MarginBoxPosition::TopCenter),
        "@top-right" => Some(MarginBoxPosition::TopRight),
        "@bottom-left" => Some(MarginBoxPosition::BottomLeft),
        "@bottom-center" => Some(MarginBoxPosition::BottomCenter),
        "@bottom-right" => Some(MarginBoxPosition::BottomRight),
        _ => None,
    }
}

fn parse_margin_box_rule(position: MarginBoxPosition, body: &str, dpi: f64) -> Option<MarginBoxRule> {
    let decls = parse_declarations(body);
    let mut content = Vec::new();
    let mut font_size = 10.0;
    let mut font_family = None;
    let mut color = Color::BLACK;

    for decl in decls {
        match decl.property.as_str() {
            "content" => {
                content = parse_margin_content(&decl.value);
            }
            "font-size" => {
                if let Some(pt) = parse_pt_only(&decl.value, 10.0, 12.0, dpi) {
                    font_size = pt.max(1.0);
                }
            }
            "font-family" => {
                font_family = parse_font_families(&decl.value).into_iter().next().map(Arc::from);
            }
            "color" => {
                if let Some(c) = parse_color(&decl.value) {
                    color = c;
                }
            }
            _ => {}
        }
    }

    if content.is_empty() {
        return None;
    }

    Some(MarginBoxRule {
        position,
        content: content.into(),
        font_size,
        font_family,
        color,
    })
}

fn parse_margin_content(val: &str) -> Vec<MarginContentToken> {
    let mut tokens = Vec::new();
    let bytes = val.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        skip_ws(bytes, &mut i);
        if i >= bytes.len() {
            break;
        }
        if bytes[i] == b'\'' || bytes[i] == b'"' {
            let q = bytes[i];
            i += 1;
            let mut s = String::new();
            while i < bytes.len() && bytes[i] != q {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    i += 1;
                }
                let ch_len = utf8_char_len(bytes[i]);
                let end = (i + ch_len).min(bytes.len());
                if let Ok(part) = std::str::from_utf8(&bytes[i..end]) {
                    s.push_str(part);
                }
                i = end;
            }
            if i < bytes.len() {
                i += 1;
            }
            tokens.push(MarginContentToken::Literal(s));
        } else {
            let start = i;
            while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
                if bytes[i] == b'(' {
                    while i < bytes.len() && bytes[i] != b')' {
                        i += 1;
                    }
                    if i < bytes.len() {
                        i += 1;
                    }
                    break;
                }
                i += 1;
            }
            let tok = val[start..i].trim().to_ascii_lowercase();
            if tok == "counter(page)" {
                tokens.push(MarginContentToken::PageCounter);
            } else if tok == "counter(pages)" {
                tokens.push(MarginContentToken::PagesCounter);
            }
        }
    }
    tokens
}

fn parse_page_size(val: &str, dpi: f64) -> Option<PaperRect> {
    let parts: Vec<&str> = val.split_ascii_whitespace().collect();
    match parts.as_slice() {
        [a] => {
            if let Some(r) = named_paper_rect(a) {
                return Some(r);
            }
            let len = parse_pt_only(a, 12.0, 12.0, dpi)?;
            PaperRect::from_dimensions(len, len).ok()
        }
        [a, b] => {
            if let Some(r) = named_paper_rect(a)
                && let Ok(orient) = Orientation::parse(b)
            {
                return Some(r.with_orientation(orient));
            }
            if let Some(r) = named_paper_rect(b)
                && let Ok(orient) = Orientation::parse(a)
            {
                return Some(r.with_orientation(orient));
            }
            let w = parse_pt_only(a, 12.0, 12.0, dpi)?;
            let h = parse_pt_only(b, 12.0, 12.0, dpi)?;
            PaperRect::from_dimensions(w, h).ok()
        }
        _ => None,
    }
}

fn parse_font_face(body: &str, base: &BaseContext) -> Option<FontFaceRule> {
    let decls = parse_declarations(body);
    let mut family = None;
    let mut src_url = None;
    let mut bold = false;
    let mut italic = false;

    for decl in decls {
        match decl.property.as_str() {
            "font-family" => {
                family = parse_font_families(&decl.value).into_iter().next();
            }
            "src" => {
                if let Some(pos) = decl.value.to_ascii_lowercase().find("url(") {
                    let rest = &decl.value[pos + 4..];
                    if let Some(end) = rest.find(')') {
                        let url = rest[..end].trim().trim_matches(['"', '\'']).trim();
                        if !url.is_empty() {
                            src_url = Some(url.to_owned());
                        }
                    }
                }
            }
            "font-weight" => {
                let lower = decl.value.trim().to_ascii_lowercase();
                bold = lower == "bold" || lower.parse::<u32>().is_ok_and(|n| n >= 600);
            }
            "font-style" => {
                let lower = decl.value.trim().to_ascii_lowercase();
                italic = lower == "italic" || lower == "oblique";
            }
            _ => {}
        }
    }

    Some(FontFaceRule {
        base: base.clone(),
        family: family?,
        src_url: src_url?,
        bold,
        italic,
    })
}

fn parse_selector_list(input: &str) -> Vec<ComplexSelector> {
    input
        .split(',')
        .filter_map(|part| parse_complex_selector(part.trim()))
        .collect()
}

fn parse_complex_selector(input: &str) -> Option<ComplexSelector> {
    if input.is_empty() {
        return None;
    }
    // Tokenize into simple selectors and combinators (`>` or whitespace)
    let mut simple_list = Vec::new();
    let mut combs = Vec::new();

    let mut cur = String::new();
    let mut pending_comb: Option<Combinator> = None;
    let mut in_bracket = false;

    for ch in input.chars() {
        if ch == '[' {
            in_bracket = true;
            cur.push(ch);
            continue;
        }
        if ch == ']' {
            in_bracket = false;
            cur.push(ch);
            continue;
        }
        if in_bracket {
            cur.push(ch);
            continue;
        }
        if ch == '>' {
            if !cur.is_empty() {
                if !simple_list.is_empty() {
                    combs.push(pending_comb.unwrap_or(Combinator::Descendant));
                }
                simple_list.push(parse_simple_selector(&cur)?);
                cur.clear();
            }
            pending_comb = Some(Combinator::Child);
        } else if ch.is_ascii_whitespace() {
            if !cur.is_empty() {
                if !simple_list.is_empty() {
                    combs.push(pending_comb.unwrap_or(Combinator::Descendant));
                }
                simple_list.push(parse_simple_selector(&cur)?);
                cur.clear();
                pending_comb = Some(Combinator::Descendant);
            }
        } else {
            cur.push(ch);
        }
    }
    if !cur.is_empty() {
        if !simple_list.is_empty() {
            combs.push(pending_comb.unwrap_or(Combinator::Descendant));
        }
        simple_list.push(parse_simple_selector(&cur)?);
    }
    if simple_list.is_empty() {
        return None;
    }
    simple_list.reverse();
    combs.reverse();
    Some(ComplexSelector {
        parts: simple_list,
        combinators: combs,
    })
}

fn parse_simple_selector(raw: &str) -> Option<SimpleSelector> {
    // Strip unsupported pseudo-elements/classes for graceful degradation
    let input = raw.split(':').next().unwrap_or(raw).trim();
    if input.is_empty() {
        return None;
    }
    let mut sel = SimpleSelector {
        tag: None,
        id: None,
        classes: Vec::new(),
        attrs: Vec::new(),
    };
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'.' => {
                i += 1;
                let start = i;
                while i < bytes.len() && !matches!(bytes[i], b'.' | b'#' | b'[') {
                    i += 1;
                }
                if i > start {
                    sel.classes.push(input[start..i].to_owned());
                }
            }
            b'#' => {
                i += 1;
                let start = i;
                while i < bytes.len() && !matches!(bytes[i], b'.' | b'#' | b'[') {
                    i += 1;
                }
                if i > start {
                    sel.id = Some(input[start..i].to_owned());
                }
            }
            b'[' => {
                i += 1;
                let start = i;
                while i < bytes.len() && bytes[i] != b']' {
                    i += 1;
                }
                let attr_expr = &input[start..i];
                let attr_name = attr_expr.split('=').next().unwrap_or("").trim();
                if !attr_name.is_empty() {
                    sel.attrs.push(attr_name.to_owned());
                }
                if i < bytes.len() {
                    i += 1;
                }
            }
            _ => {
                let start = i;
                while i < bytes.len() && !matches!(bytes[i], b'.' | b'#' | b'[') {
                    i += 1;
                }
                if i > start {
                    sel.tag = Some(input[start..i].to_ascii_lowercase());
                }
            }
        }
    }
    Some(sel)
}

pub(crate) fn parse_declarations(body: &str) -> Vec<Declaration> {
    parse_declarations_with_urls(body, |_, _, value| background_image(value))
}

fn parse_declarations_with_urls(
    body: &str,
    mut image_url: impl FnMut(usize, usize, &str) -> Option<Option<Arc<str>>>,
) -> Vec<Declaration> {
    let mut out = Vec::new();
    for (index, raw_decl) in split_declarations(body).into_iter().enumerate() {
        let trimmed = raw_decl.trim();
        let Some((prop, val_raw)) = trimmed.split_once(':') else {
            continue;
        };
        let property = prop.trim().to_ascii_lowercase();
        if property.is_empty() {
            continue;
        }
        let mut value = val_raw.trim().to_owned();
        let mut important = false;
        let lower = value.to_ascii_lowercase();
        if let Some(prefix) = lower.strip_suffix("important")
            && let Some(prefix) = prefix.trim_end().strip_suffix('!')
        {
            important = true;
            value.truncate(prefix.len());
            value = value.trim().to_owned();
        }
        if !value.is_empty() {
            // Parse the URL only once per declaration. Repeated matches of a
            // stylesheet rule share even large data URLs instead of decoding
            // the CSS string again for every matching element.
            let background = match property.as_str() {
                "background-image" => image_url(index, 0, &value).map(BackgroundDeclaration::Image),
                "background" => background_tokens(&value, |token, word| image_url(index, token, word))
                    .map(BackgroundDeclaration::Shorthand),
                _ => None,
            };
            out.push(Declaration {
                property,
                value,
                important,
                background,
            });
        }
    }
    out
}

fn split_declarations(body: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let bytes = body.as_bytes();
    let mut start = 0;
    let mut quote: Option<u8> = None;
    let mut paren = 0usize;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if b == b'\\' && i + 1 < bytes.len() {
                i += css_escape_len(bytes, i);
                continue;
            }
            if b == q || is_css_newline(char::from(b)) {
                quote = None;
            }
        } else {
            match b {
                b'\\' if i + 1 < bytes.len() => i += css_escape_len(bytes, i) - 1,
                b'\'' | b'"' => quote = Some(b),
                b'(' => paren += 1,
                b')' => paren = paren.saturating_sub(1),
                b';' if paren == 0 => {
                    out.push(&body[start..i]);
                    start = i + 1;
                }
                _ => {}
            }
        }
        i += 1;
    }
    if start < body.len() {
        out.push(&body[start..]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::html::parse_html;

    #[test]
    fn escaped_unquoted_delimiters_do_not_end_stylesheet_rules() -> Result<()> {
        let options = EngineOptions::default();
        let dom = parse_html("<div>Header</div>", &options.limits, false)?;
        let node = (0..dom.nodes.len())
            .find(|&node| dom.tag_name(node) == Some("div"))
            .ok_or_else(|| PdfError::Render("missing div".to_owned()))?;
        for delimiter in [r"\}", r"\{", r#"\""#, r"\'", r"\/\*"] {
            let css = format!(
                "div {{ --marker: {delimiter}; /* comment */ color: blue; background-image: url(safe.png) }}"
            );
            let mut sheet = Stylesheet::default();
            sheet.parse_into(&css, &options, &BaseContext::default(), |_, _| Ok(()))?;
            let style = sheet.compute_style(
                &dom,
                node,
                &ComputedStyle::root_default("serif"),
                96.0,
                12.0,
                &SelectorWork::new(),
            )?;
            assert_eq!(Some(style.color), parse_color("blue"), "{delimiter}");
            assert_eq!(
                style.background.image.as_ref().map(|img| img.src.as_ref()),
                Some("safe.png"),
                "{delimiter}"
            );
        }
        Ok(())
    }

    #[test]
    fn inline_url_cache_retains_only_background_urls() -> Result<()> {
        let options = EngineOptions::default();
        let dom = parse_html(
            r#"<div style="width: 20pt; --unknown: unrelated; background: red; background-image: none"></div>
            <p style="color: red; background: url(outer.png) no-repeat"></p>"#,
            &options.limits,
            false,
        )?;
        let root = ComputedStyle::root_default("serif");
        let sheet = Stylesheet::default();
        let work = SelectorWork::new();
        for (tag, count) in [("div", 0), ("p", 1)] {
            let node = (0..dom.nodes.len())
                .find(|&node| dom.tag_name(node) == Some(tag))
                .ok_or_else(|| PdfError::Render(format!("missing {tag}")))?;
            for _ in 0..2 {
                sheet.compute_style(&dom, node, &root, 96.0, 12.0, &work)?;
                assert_eq!(work.inline_urls.borrow().len(), count);
            }
        }
        Ok(())
    }

    #[test]
    fn background_url_css_strings_and_declaration_boundaries() {
        let cases = [
            (
                r#"URL( "data:image/png;base64,abc);def!important" )"#,
                "data:image/png;base64,abc);def!important",
            ),
            (r#"url( image\).png )"#, "image).png"),
            (r#"url('fo\6f \'bar.png')"#, "foo'bar.png"),
            (r#"url(relative.png)"#, "relative.png"),
            (
                r#"url("nested/*literal*/asset.png")"#,
                "nested/*literal*/asset.png",
            ),
        ];
        for (raw, expected) in cases {
            assert_eq!(background_image(raw).flatten().as_deref(), Some(expected));
            let css = strip_css_comments(&format!("background-image: {raw}; color: red"));
            let declarations = parse_declarations(&css);
            assert_eq!(declarations.len(), 2, "{css}");
            assert_eq!(declarations[1].property, "color");
            assert!(!declarations[0].important, "{css}");
        }
        let declarations = parse_declarations("background-image: url(test.png) ! IMPORTANT");
        assert!(declarations[0].important);
        for bad in [
            "url()",
            "url(a b)",
            "url('a'x)",
            "url(a), url(b)",
            "linear-gradient(red, blue)",
        ] {
            assert!(background_image(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn escaped_css_newlines_keep_background_urls_in_the_same_string() {
        for newline in ["\n", "\r", "\r\n", "\x0c"] {
            let url = format!("url('asset\\{newline}.png')");
            let css = strip_css_comments(&format!("background: {url} no-repeat; color: red"));
            let declarations = parse_declarations(&css);
            assert_eq!(declarations.len(), 2);
            assert!(matches!(
                &declarations[0].background,
                Some(BackgroundDeclaration::Shorthand(tokens))
                    if matches!(&tokens[0], BackgroundToken::Image(Some(src)) if src.as_ref() == "asset.png")
            ));
        }
    }

    #[test]
    fn background_cascade_resets_only_for_valid_shorthands() -> Result<()> {
        let options = EngineOptions::default();
        let base = BaseContext {
            path: Some("assets".to_owned()),
            ..BaseContext::default()
        };
        let mut sheet = Stylesheet::default();
        sheet.parse_into(
            "div { background-image: url(lower.png) } #banner { background: red URL('hero.png') repeat-y top right / 50% auto }",
            &options,
            &base,
            |_, _| Ok(()),
        )?;
        let root = ComputedStyle::root_default("serif");
        let from_inline = |inline: &str| {
            let dom = parse_html(
                &format!(r#"<div id="banner" style="{inline}">Header</div>"#),
                &options.limits,
                false,
            )?;
            let node = (0..dom.nodes.len())
                .find(|&id| dom.tag_name(id) == Some("div"))
                .ok_or_else(|| PdfError::Render("missing test div".to_owned()))?;
            sheet.compute_style(&dom, node, &root, 96.0, 12.0, &SelectorWork::new())
        };

        let invalid = from_inline("background: linear-gradient(red,blue); color: blue")?;
        assert_eq!(
            invalid.background.image.as_ref().map(|img| img.src.as_ref()),
            Some("hero.png")
        );
        assert_eq!(
            invalid
                .background
                .image
                .as_ref()
                .and_then(|img| img.base.as_deref()),
            Some(&base)
        );
        assert_eq!(
            invalid.background.position,
            [Length::Percent(100.0), Length::Percent(0.0)]
        );
        assert!(matches!(invalid.background.repeat, BackgroundRepeat::Y));
        assert!(matches!(
            invalid.background.size,
            BackgroundSize::Explicit([Length::Percent(50.0), Length::Auto])
        ));

        let override_image = from_inline("background-image: url(inline.png); background-color: #fff")?;
        assert_eq!(
            override_image
                .background
                .image
                .as_ref()
                .map(|img| img.src.as_ref()),
            Some("inline.png")
        );
        assert!(matches!(override_image.background.repeat, BackgroundRepeat::Y));

        let reset = from_inline("background: #fff")?;
        assert_eq!(Some(reset.background_color), parse_color("white"));
        assert!(reset.background.image.is_none());
        assert_eq!(reset.background.position, [Length::Percent(0.0); 2]);
        assert!(matches!(reset.background.repeat, BackgroundRepeat::Both));
        assert!(matches!(
            reset.background.size,
            BackgroundSize::Explicit([Length::Auto, Length::Auto])
        ));
        Ok(())
    }

    #[test]
    fn selector_work_is_charged_for_each_state() -> Result<()> {
        let options = EngineOptions::default();
        let ancestors = "div ".repeat(20);
        let html = format!(
            "<article>{}<span></span>{}</article>",
            "<div>".repeat(36),
            "</div>".repeat(36),
        );
        let dom = parse_html(&html, &options.limits, false)?;
        let span = (0..dom.nodes.len())
            .find(|&id| dom.tag_name(id) == Some("span"))
            .ok_or_else(|| PdfError::Render("missing test span".to_owned()))?;
        let selectors = parse_selector_list(&format!("section > {ancestors}span, article > {ancestors}span"));
        assert_eq!(selectors.len(), 2);

        // A budget sized to the DP state space, far below the number of paths.
        let work = SelectorWork {
            remaining: Cell::new(1_000),
            ..SelectorWork::new()
        };
        assert!(!selectors[0].matches(&dom, span, &work)?);
        assert!(selectors[1].matches(
            &dom,
            span,
            &SelectorWork {
                remaining: Cell::new(1_000),
                ..SelectorWork::new()
            }
        )?);
        assert!(matches!(
            selectors[0].matches(&dom, span, &work),
            Err(PdfError::LimitExceeded(ref msg)) if msg.contains("CSS selector matching")
        ));
        Ok(())
    }
}
