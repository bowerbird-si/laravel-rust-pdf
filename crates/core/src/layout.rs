//! Paginated CSS 2.1 block, inline, list, table, image, SVG, link, and outline layout engine.

use std::collections::BTreeMap;
use std::sync::Arc;

use crate::css::{
    Color, ComputedStyle, Display, EffectivePageStyle, Length, ListStyleType, MarginBoxPosition,
    MarginContentToken, PageBreak, Stylesheet, TextAlign, WhiteSpace,
};
use crate::error::{Diagnostic, DiagnosticKind, PdfError, Result};
use crate::fonts::{FontId, FontRegistry, char_to_winansi};
use crate::html::{AuthorSheet, DomTree, NodeId, NodeKind};
use crate::images::{DecodedImage, decode_raster_image};
use crate::options::{BaseContext, EngineOptions};
use crate::paper::PaperRect;
use crate::resource::{ResourceBudget, ResourceResolver, stylesheet_base};
use crate::svg::{ParsedSvg, parse_svg};

/// A laid-out text run on a page (top-down CSS coordinates relative to page top-left).
#[derive(Debug, Clone)]
pub(crate) struct TextOp {
    pub(crate) x: f64,
    pub(crate) baseline_y: f64,
    pub(crate) font: FontId,
    pub(crate) font_size: f64,
    pub(crate) color: Color,
    pub(crate) text: String,
    pub(crate) width: f64,
    pub(crate) underline: bool,
    pub(crate) line_through: bool,
}

/// A filled rectangle on a page.
#[derive(Debug, Clone)]
pub(crate) struct RectOp {
    pub(crate) x: f64,
    pub(crate) y: f64,
    pub(crate) w: f64,
    pub(crate) h: f64,
    pub(crate) color: Color,
}

/// A stroked line segment on a page (for borders and horizontal rules).
#[derive(Debug, Clone)]
pub(crate) struct LineOp {
    pub(crate) x1: f64,
    pub(crate) y1: f64,
    pub(crate) x2: f64,
    pub(crate) y2: f64,
    pub(crate) width: f64,
    pub(crate) color: Color,
}

/// A placed raster image referencing an index in [`LaidOutDocument::images`].
#[derive(Debug, Clone)]
pub(crate) struct ImageOp {
    pub(crate) image_index: usize,
    pub(crate) x: f64,
    pub(crate) y: f64,
    pub(crate) w: f64,
    pub(crate) h: f64,
}

/// A placed inline or external SVG graphic.
#[derive(Debug, Clone)]
pub(crate) struct SvgOp {
    pub(crate) svg: Arc<ParsedSvg>,
    pub(crate) x: f64,
    pub(crate) y: f64,
    pub(crate) w: f64,
    pub(crate) h: f64,
}

/// A drawing primitive recorded on a single page in paint order.
#[derive(Debug, Clone)]
pub(crate) enum PaintOp {
    Rect(RectOp),
    Line(LineOp),
    Image(ImageOp),
    Svg(SvgOp),
    Text(TextOp),
}

/// Link annotation rectangle in top-down page coordinates.
#[derive(Debug, Clone)]
pub(crate) struct LinkAnnotation {
    pub(crate) x: f64,
    pub(crate) y: f64,
    pub(crate) w: f64,
    pub(crate) h: f64,
    pub(crate) target: LinkTarget,
}

/// Link destination: either an external URI or an internal `#id` anchor.
#[derive(Debug, Clone)]
pub(crate) enum LinkTarget {
    ExternalUri(Arc<str>),
    InternalAnchor(Arc<str>),
}

/// Heading entry recorded for optional PDF outline generation.
#[derive(Debug, Clone)]
pub(crate) struct OutlineEntry {
    pub(crate) level: u8,
    pub(crate) title: String,
    pub(crate) page_index: usize,
    pub(crate) y_top: f64,
}

/// A single paginated PDF page.
#[derive(Debug, Clone)]
pub(crate) struct LaidOutPage {
    pub(crate) style: EffectivePageStyle,
    pub(crate) ops: Vec<PaintOp>,
    pub(crate) links: Vec<LinkAnnotation>,
}

/// Complete output of the layout engine, ready for PDF serialization.
#[derive(Debug)]
pub(crate) struct LaidOutDocument {
    pub(crate) pages: Vec<LaidOutPage>,
    pub(crate) images: Vec<DecodedImage>,
    pub(crate) anchors: BTreeMap<String, (usize, f64)>,
    pub(crate) outlines: Vec<OutlineEntry>,
    pub(crate) fonts: FontRegistry,
    pub(crate) diagnostics: Vec<Diagnostic>,
}

/// Inputs bundled for [`layout_document`].
pub(crate) struct LayoutInputs<'a> {
    pub(crate) dom: &'a DomTree,
    pub(crate) stylesheet: &'a Stylesheet,
    pub(crate) api_rect: PaperRect,
    pub(crate) options: &'a EngineOptions,
    pub(crate) base: &'a BaseContext,
    pub(crate) resolver: &'a dyn ResourceResolver,
}

/// Runs CSS cascade, asset loading, and paginated layout on a parsed HTML5 DOM.
pub(crate) fn layout_document(
    inputs: LayoutInputs<'_>,
    mut fonts: FontRegistry,
    mut budget: ResourceBudget,
    mut diagnostics: Vec<Diagnostic>,
) -> Result<LaidOutDocument> {
    let mut engine = LayoutEngine {
        dom: inputs.dom,
        stylesheet: inputs.stylesheet,
        api_rect: inputs.api_rect,
        options: inputs.options,
        base: inputs.base,
        resolver: inputs.resolver,
        fonts: &mut fonts,
        budget: &mut budget,
        diagnostics: &mut diagnostics,
        pages: Vec::new(),
        images: Vec::new(),
        image_cache: BTreeMap::new(),
        svg_cache: BTreeMap::new(),
        anchors: BTreeMap::new(),
        outlines: Vec::new(),
        cur_page: 0,
        cur_y: 0.0,
        page_has_content: false,
        pending_break_after: false,
        draw_ops: 0,
        draw_text_bytes: 0,
    };

    engine.init_first_page()?;

    let root_style = ComputedStyle::root_default(&inputs.options.default_font);
    let body_id = inputs.dom.body_or_root();
    let body_style = if inputs.dom.tag_name(body_id) == Some("body") {
        inputs
            .stylesheet
            .compute_style(inputs.dom, body_id, &root_style, inputs.options.dpi, 12.0)
    } else {
        root_style.clone()
    };

    if body_style.display != Display::None {
        let content_x = engine.page_margin_left() + body_style.margin.left + body_style.padding.left;
        let content_w = (engine.page_content_width()
            - body_style.margin.left
            - body_style.margin.right
            - body_style.padding.left
            - body_style.padding.right)
            .max(1.0);
        engine.cur_y += body_style.margin.top + body_style.padding.top;
        engine.layout_children(body_id, &body_style, content_x, content_w, None)?;
    }

    engine.render_margin_boxes()?;

    let LaidOutParts {
        pages,
        images,
        anchors,
        outlines,
    } = engine.into_parts();

    Ok(LaidOutDocument {
        pages,
        images,
        anchors,
        outlines,
        fonts,
        diagnostics,
    })
}

struct LaidOutParts {
    pages: Vec<LaidOutPage>,
    images: Vec<DecodedImage>,
    anchors: BTreeMap<String, (usize, f64)>,
    outlines: Vec<OutlineEntry>,
}

/// Active list context for ordered/unordered marker numbering.
#[derive(Debug, Clone)]
struct ListContext {
    ordered: bool,
    style: ListStyleType,
    next_index: i64,
    depth: usize,
}

#[derive(Debug, Clone)]
enum InlineItem {
    Text {
        text: String,
        font: FontId,
        font_size: f64,
        color: Color,
        background: Color,
        underline: bool,
        line_through: bool,
        white_space: WhiteSpace,
        link: Option<Arc<str>>,
        line_height: f64,
    },
    LineBreak {
        line_height: f64,
    },
    Image {
        image_index: usize,
        w: f64,
        h: f64,
        link: Option<Arc<str>>,
    },
    Svg {
        svg: Arc<ParsedSvg>,
        w: f64,
        h: f64,
        link: Option<Arc<str>>,
    },
}

struct LayoutEngine<'a> {
    dom: &'a DomTree,
    stylesheet: &'a Stylesheet,
    api_rect: PaperRect,
    options: &'a EngineOptions,
    base: &'a BaseContext,
    resolver: &'a dyn ResourceResolver,
    fonts: &'a mut FontRegistry,
    budget: &'a mut ResourceBudget,
    diagnostics: &'a mut Vec<Diagnostic>,
    pages: Vec<LaidOutPage>,
    images: Vec<DecodedImage>,
    image_cache: BTreeMap<String, Option<usize>>,
    svg_cache: BTreeMap<String, Option<Arc<ParsedSvg>>>,
    anchors: BTreeMap<String, (usize, f64)>,
    outlines: Vec<OutlineEntry>,
    cur_page: usize,
    cur_y: f64,
    page_has_content: bool,
    pending_break_after: bool,
    draw_ops: usize,
    draw_text_bytes: usize,
}

impl LayoutEngine<'_> {
    fn into_parts(self) -> LaidOutParts {
        LaidOutParts {
            pages: self.pages,
            images: self.images,
            anchors: self.anchors,
            outlines: self.outlines,
        }
    }

    fn init_first_page(&mut self) -> Result<()> {
        if self.options.limits.max_pages == 0 {
            return Err(PdfError::LimitExceeded(
                "document page count exceeded limit of 0".to_owned(),
            ));
        }
        let style = self.stylesheet.effective_page_style(self.api_rect, 0);
        let top = style.margin.top;
        self.pages.push(LaidOutPage {
            style,
            ops: Vec::new(),
            links: Vec::new(),
        });
        self.cur_page = 0;
        self.cur_y = top;
        self.page_has_content = false;
        Ok(())
    }

    fn new_page(&mut self) -> Result<()> {
        if self.pages.len() >= self.options.limits.max_pages {
            return Err(PdfError::LimitExceeded(format!(
                "document page count exceeded limit of {}",
                self.options.limits.max_pages
            )));
        }
        let next_idx = self.pages.len();
        let style = self.stylesheet.effective_page_style(self.api_rect, next_idx);
        let top = style.margin.top;
        self.pages.push(LaidOutPage {
            style,
            ops: Vec::new(),
            links: Vec::new(),
        });
        self.cur_page = next_idx;
        self.cur_y = top;
        self.page_has_content = false;
        self.pending_break_after = false;
        Ok(())
    }

    fn current_page_style(&self) -> &EffectivePageStyle {
        &self.pages[self.cur_page].style
    }

    fn page_margin_left(&self) -> f64 {
        self.current_page_style().margin.left
    }

    fn page_content_width(&self) -> f64 {
        let s = self.current_page_style();
        (s.media_box.width() - s.margin.left - s.margin.right).max(1.0)
    }

    fn page_content_bottom(&self) -> f64 {
        let s = self.current_page_style();
        (s.media_box.height() - s.margin.bottom).max(s.margin.top + 1.0)
    }

    fn fresh_page_content_height(&self) -> f64 {
        let s = self.current_page_style();
        (s.media_box.height() - s.margin.top - s.margin.bottom).max(1.0)
    }

    fn remaining_height(&self) -> f64 {
        (self.page_content_bottom() - self.cur_y).max(0.0)
    }

    fn flush_pending_break(&mut self) -> Result<()> {
        if self.pending_break_after {
            self.pending_break_after = false;
            if self.page_has_content {
                self.new_page()?;
            }
        }
        Ok(())
    }

    fn charge_draw_ops(&mut self, count: usize) -> Result<()> {
        self.draw_ops = self
            .draw_ops
            .checked_add(count)
            .filter(|&total| total <= self.options.limits.max_draw_ops)
            .ok_or_else(|| PdfError::LimitExceeded("drawing operation count exceeded limit".to_owned()))?;
        Ok(())
    }

    fn charge_draw_text(&mut self, text_bytes: usize) -> Result<()> {
        self.draw_text_bytes = self
            .draw_text_bytes
            .checked_add(text_bytes)
            .filter(|&total| total <= self.options.limits.max_output_bytes)
            .ok_or_else(|| PdfError::LimitExceeded("layout text bytes exceeded output limit".to_owned()))?;
        Ok(())
    }

    fn push_op(&mut self, op: PaintOp) -> Result<()> {
        let cost = match &op {
            PaintOp::Svg(svg) => 1usize
                .saturating_add(svg.svg.commands.len())
                .saturating_add(svg.svg.path_ops),
            PaintOp::Text(text) => {
                self.charge_draw_text(text.text.len())?;
                1 + usize::from(text.underline) + usize::from(text.line_through)
            }
            _ => 1,
        };
        self.charge_draw_ops(cost)?;
        self.pages[self.cur_page].ops.push(op);
        self.page_has_content = true;
        Ok(())
    }

    fn push_link(&mut self, link: LinkAnnotation) -> Result<()> {
        self.charge_draw_ops(1)?;
        self.pages[self.cur_page].links.push(link);
        Ok(())
    }

    fn record_anchor(&mut self, node_id: NodeId) {
        if let Some(id) = self.dom.attr(node_id, "id") {
            let trimmed = id.trim();
            if !trimmed.is_empty() {
                self.anchors
                    .entry(trimmed.to_owned())
                    .or_insert((self.cur_page, self.cur_y));
            }
        } else if self.dom.tag_name(node_id) == Some("a")
            && let Some(name) = self.dom.attr(node_id, "name")
        {
            let trimmed = name.trim();
            if !trimmed.is_empty() {
                self.anchors
                    .entry(trimmed.to_owned())
                    .or_insert((self.cur_page, self.cur_y));
            }
        }
    }

    fn layout_children(
        &mut self,
        parent_id: NodeId,
        parent_style: &ComputedStyle,
        x: f64,
        avail_w: f64,
        mut list_ctx: Option<ListContext>,
    ) -> Result<()> {
        let children = self.dom.node(parent_id).children.clone();
        let mut inline_buf: Vec<InlineItem> = Vec::new();
        let mut active_link: Option<Arc<str>> = None;

        for child_id in children {
            match &self.dom.node(child_id).kind {
                NodeKind::Comment | NodeKind::Document => {}
                NodeKind::Text(text) => {
                    if !text.is_empty() {
                        self.push_text_inline(text, parent_style, active_link.clone(), &mut inline_buf);
                    }
                }
                NodeKind::Element { tag, .. } => {
                    let style = self.stylesheet.compute_style(
                        self.dom,
                        child_id,
                        parent_style,
                        self.options.dpi,
                        12.0,
                    );
                    if style.display == Display::None {
                        continue;
                    }
                    if tag == "svg" {
                        self.collect_inline_svg(child_id, &style, active_link.clone(), &mut inline_buf)?;
                        continue;
                    }
                    if is_block_level(style.display) {
                        if !inline_buf.is_empty() {
                            self.flush_inline_items(&mut inline_buf, parent_style, x, avail_w)?;
                        }
                        self.layout_block(child_id, &style, x, avail_w, list_ctx.as_mut())?;
                    } else {
                        self.record_anchor(child_id);
                        let prev_link = active_link.clone();
                        if tag == "a"
                            && let Some(href) = self.dom.attr(child_id, "href")
                        {
                            active_link = Some(Arc::from(href.trim()));
                        }
                        self.collect_inline_element(child_id, &style, active_link.clone(), &mut inline_buf)?;
                        active_link = prev_link;
                    }
                }
            }
        }

        if !inline_buf.is_empty() {
            self.flush_inline_items(&mut inline_buf, parent_style, x, avail_w)?;
        }
        Ok(())
    }

    fn layout_block(
        &mut self,
        node_id: NodeId,
        style: &ComputedStyle,
        x: f64,
        avail_w: f64,
        mut list_ctx: Option<&mut ListContext>,
    ) -> Result<()> {
        self.flush_pending_break()?;

        if style.page_break_before == PageBreak::Always && self.page_has_content {
            self.new_page()?;
        }

        // If break-inside: avoid, estimate block height and move to next page if it fits there
        if style.page_break_inside == PageBreak::Avoid && self.page_has_content {
            let needed = self.estimate_block_height(node_id, style, avail_w);
            let remaining = self.remaining_height();
            let fresh = self.fresh_page_content_height();
            if needed > remaining + 0.5 && needed <= fresh + 0.5 {
                self.new_page()?;
            }
        }

        let tag = self.dom.tag_name(node_id).unwrap_or("");
        let block_x = x + style.margin.left;
        let max_w = (avail_w - style.margin.left - style.margin.right).max(1.0);
        let box_w = resolve_width(style.width, max_w);

        self.cur_y += style.margin.top;
        self.record_anchor(node_id);

        // Record outline heading if h1..h6 with non-empty text
        if let Some(level) = heading_level(tag) {
            let title = normalize_ws(&self.dom.text_content(node_id));
            if !title.is_empty() {
                self.outlines.push(OutlineEntry {
                    level,
                    title,
                    page_index: self.cur_page,
                    y_top: self.cur_y,
                });
            }
        }

        if style.display == Display::Table {
            self.layout_table(node_id, style, block_x, box_w)?;
            self.cur_y += style.margin.bottom;
            if style.page_break_after == PageBreak::Always {
                self.pending_break_after = true;
            }
            return Ok(());
        }

        if tag == "hr" {
            if self.remaining_height() < 2.0 && self.page_has_content {
                self.new_page()?;
            }
            let y = self.cur_y;
            let width = if style.border_top.visible {
                style.border_top.width.max(0.5)
            } else {
                0.75
            };
            self.push_op(PaintOp::Line(LineOp {
                x1: block_x,
                y1: y,
                x2: block_x + box_w,
                y2: y,
                width,
                color: style.border_top.color,
            }))?;
            self.cur_y += width + style.margin.bottom;
            if style.page_break_after == PageBreak::Always {
                self.pending_break_after = true;
            }
            return Ok(());
        }

        let start_page = self.cur_page;
        let start_y = self.cur_y;
        let bg_op_idx = if style.background_color.is_visible() {
            self.charge_draw_ops(1)?;
            let idx = self.pages[start_page].ops.len();
            self.pages[start_page].ops.push(PaintOp::Rect(RectOp {
                x: block_x,
                y: start_y,
                w: box_w,
                h: 0.0,
                color: style.background_color,
            }));
            self.page_has_content = true;
            Some(idx)
        } else {
            None
        };

        let inner_x = block_x + style.border_left.width + style.padding.left;
        let inner_w = (box_w
            - style.border_left.width
            - style.border_right.width
            - style.padding.left
            - style.padding.right)
            .max(1.0);
        self.cur_y += style.border_top.width + style.padding.top;

        // List marker prefix for <li>
        let mut list_marker: Option<String> = None;
        if style.display == Display::ListItem
            && let Some(ctx) = list_ctx.as_deref_mut()
        {
            list_marker = Some(format_list_marker(ctx));
            ctx.next_index += 1;
        }

        let child_list_ctx = if tag == "ol" {
            let start = self
                .dom
                .attr(node_id, "start")
                .and_then(|s| s.trim().parse::<i64>().ok())
                .unwrap_or(1);
            let depth = list_ctx.as_deref().map_or(0, |c| c.depth + 1);
            Some(ListContext {
                ordered: true,
                style: style.list_style_type,
                next_index: start,
                depth,
            })
        } else if tag == "ul" {
            let depth = list_ctx.as_deref().map_or(0, |c| c.depth + 1);
            Some(ListContext {
                ordered: false,
                style: style.list_style_type,
                next_index: 1,
                depth,
            })
        } else {
            None
        };

        if let Some(marker) = list_marker {
            self.layout_list_item(node_id, style, inner_x, inner_w, &marker)?;
        } else {
            self.layout_children(node_id, style, inner_x, inner_w, child_list_ctx)?;
        }

        self.cur_y += style.padding.bottom + style.border_bottom.width;

        // Enforce explicit height if specified
        if let Length::Pt(explicit_h) = style.height {
            let total_min_h = explicit_h
                + style.padding.top
                + style.padding.bottom
                + style.border_top.width
                + style.border_bottom.width;
            if self.cur_page == start_page {
                let target_y = start_y + total_min_h;
                if target_y > self.cur_y {
                    self.cur_y = target_y;
                }
            }
        }

        // Back-patch background rect and draw borders when on a single page
        if self.cur_page == start_page {
            let total_h = (self.cur_y - start_y).max(0.0);
            if let Some(idx) = bg_op_idx
                && let PaintOp::Rect(ref mut r) = self.pages[start_page].ops[idx]
            {
                r.h = total_h;
            }
            self.draw_box_borders(block_x, start_y, box_w, total_h, style)?;
        }

        self.cur_y += style.margin.bottom;

        if style.page_break_after == PageBreak::Always {
            self.pending_break_after = true;
        }
        Ok(())
    }

    fn layout_list_item(
        &mut self,
        node_id: NodeId,
        style: &ComputedStyle,
        x: f64,
        avail_w: f64,
        marker: &str,
    ) -> Result<()> {
        let children = self.dom.node(node_id).children.clone();
        let mut inline_buf = Vec::new();
        let mut marker_emitted = false;

        if !marker.is_empty() {
            let font = self.fonts.resolve(
                &style.font_families,
                style.font_bold,
                style.font_italic,
                &self.options.default_font,
            );
            inline_buf.push(InlineItem::Text {
                text: marker.to_owned(),
                font,
                font_size: style.font_size,
                color: style.color,
                background: Color::TRANSPARENT,
                underline: false,
                line_through: false,
                white_space: WhiteSpace::Pre,
                link: None,
                line_height: style.effective_line_height(self.options.font_height_ratio),
            });
            marker_emitted = true;
        }

        for child_id in children {
            match &self.dom.node(child_id).kind {
                NodeKind::Comment | NodeKind::Document => {}
                NodeKind::Text(t) => {
                    if !t.is_empty() {
                        self.push_text_inline(t, style, None, &mut inline_buf);
                    }
                }
                NodeKind::Element { tag, .. } => {
                    let child_style =
                        self.stylesheet
                            .compute_style(self.dom, child_id, style, self.options.dpi, 12.0);
                    if child_style.display == Display::None {
                        continue;
                    }
                    if tag == "svg" {
                        self.collect_inline_svg(child_id, &child_style, None, &mut inline_buf)?;
                    } else if is_block_level(child_style.display) {
                        if !inline_buf.is_empty() {
                            self.flush_inline_items(&mut inline_buf, style, x, avail_w)?;
                        }
                        self.layout_block(child_id, &child_style, x, avail_w, None)?;
                    } else {
                        let link = if tag == "a" {
                            self.dom.attr(child_id, "href").map(|h| Arc::from(h.trim()))
                        } else {
                            None
                        };
                        self.collect_inline_element(child_id, &child_style, link, &mut inline_buf)?;
                    }
                }
            }
        }

        if !inline_buf.is_empty() || !marker_emitted {
            self.flush_inline_items(&mut inline_buf, style, x, avail_w)?;
        }
        Ok(())
    }

    fn collect_inline_element(
        &mut self,
        node_id: NodeId,
        style: &ComputedStyle,
        link: Option<Arc<str>>,
        out: &mut Vec<InlineItem>,
    ) -> Result<()> {
        let tag = self.dom.tag_name(node_id).unwrap_or("");
        if tag == "br" {
            out.push(InlineItem::LineBreak {
                line_height: style.effective_line_height(self.options.font_height_ratio),
            });
            return Ok(());
        }
        if tag == "img" {
            self.collect_image(node_id, style, link, out)?;
            return Ok(());
        }
        if tag == "svg" {
            self.collect_inline_svg(node_id, style, link, out)?;
            return Ok(());
        }

        let children = self.dom.node(node_id).children.clone();
        for child_id in children {
            match &self.dom.node(child_id).kind {
                NodeKind::Comment | NodeKind::Document => {}
                NodeKind::Text(t) => {
                    if !t.is_empty() {
                        self.push_text_inline(t, style, link.clone(), out);
                    }
                }
                NodeKind::Element { tag: ctag, .. } => {
                    let cstyle =
                        self.stylesheet
                            .compute_style(self.dom, child_id, style, self.options.dpi, 12.0);
                    if cstyle.display == Display::None {
                        continue;
                    }
                    self.record_anchor(child_id);
                    let child_link = if ctag == "a" {
                        self.dom
                            .attr(child_id, "href")
                            .map(|h| Arc::from(h.trim()))
                            .or_else(|| link.clone())
                    } else {
                        link.clone()
                    };
                    self.collect_inline_element(child_id, &cstyle, child_link, out)?;
                }
            }
        }
        Ok(())
    }

    fn collect_image(
        &mut self,
        node_id: NodeId,
        style: &ComputedStyle,
        link: Option<Arc<str>>,
        out: &mut Vec<InlineItem>,
    ) -> Result<()> {
        let Some(src) = self.dom.attr(node_id, "src").map(str::trim) else {
            return Ok(());
        };
        if src.is_empty() {
            return Ok(());
        }

        // Check SVG cache first
        if let Some(cached_svg) = self.svg_cache.get(src).cloned() {
            if let Some(svg) = cached_svg {
                let (w, h) = resolve_replaced_size(
                    svg.width_pt,
                    svg.height_pt,
                    style.width,
                    style.height,
                    self.page_content_width(),
                );
                out.push(InlineItem::Svg { svg, w, h, link });
            }
            return Ok(());
        }

        // Check raster image cache
        if let Some(cached_idx) = self.image_cache.get(src).copied() {
            if let Some(image_index) = cached_idx {
                let img = &self.images[image_index];
                let px_to_pt = 72.0 / self.options.dpi.max(1.0);
                let (w, h) = resolve_replaced_size(
                    f64::from(img.width) * px_to_pt,
                    f64::from(img.height) * px_to_pt,
                    style.width,
                    style.height,
                    self.page_content_width(),
                );
                out.push(InlineItem::Image {
                    image_index,
                    w,
                    h,
                    link,
                });
            }
            return Ok(());
        }

        // Charge request budget — propagate LimitExceeded immediately
        self.budget.charge_request()?;

        let resolved = match self.resolver.resolve(src, self.base, self.options) {
            Ok(r) => r,
            Err(PdfError::LimitExceeded(msg)) => return Err(PdfError::LimitExceeded(msg)),
            Err(err) => {
                self.diagnostics.push(Diagnostic::new(
                    DiagnosticKind::Resource,
                    format!("failed to load image {src:?}: {err}"),
                ));
                self.image_cache.insert(src.to_owned(), None);
                if let Some(alt) = self.dom.attr(node_id, "alt")
                    && !alt.trim().is_empty()
                {
                    self.push_text_inline(alt, style, link, out);
                }
                return Ok(());
            }
        };

        self.budget.check_asset_size(resolved.bytes.len())?;

        let is_svg = resolved.mime_type.as_deref().is_some_and(|m| m.contains("svg"))
            || src
                .split(['?', '#'])
                .next()
                .is_some_and(|p| p.to_ascii_lowercase().ends_with(".svg"))
            || looks_like_svg(&resolved.bytes);

        if is_svg {
            match parse_svg(&resolved.bytes, self.options.dpi, &self.options.limits) {
                Ok(svg) => {
                    let svg = Arc::new(svg);
                    let (w, h) = resolve_replaced_size(
                        svg.width_pt,
                        svg.height_pt,
                        style.width,
                        style.height,
                        self.page_content_width(),
                    );
                    self.svg_cache.insert(src.to_owned(), Some(svg.clone()));
                    out.push(InlineItem::Svg { svg, w, h, link });
                }
                Err(PdfError::LimitExceeded(msg)) => return Err(PdfError::LimitExceeded(msg)),
                Err(err) => {
                    self.diagnostics.push(Diagnostic::new(
                        DiagnosticKind::Resource,
                        format!("failed to parse SVG {src:?}: {err}"),
                    ));
                    self.svg_cache.insert(src.to_owned(), None);
                    if let Some(alt) = self.dom.attr(node_id, "alt")
                        && !alt.trim().is_empty()
                    {
                        self.push_text_inline(alt, style, link, out);
                    }
                }
            }
            return Ok(());
        }

        match decode_raster_image(&resolved.bytes, self.budget) {
            Ok(decoded) => {
                let px_to_pt = 72.0 / self.options.dpi.max(1.0);
                let (w, h) = resolve_replaced_size(
                    f64::from(decoded.width) * px_to_pt,
                    f64::from(decoded.height) * px_to_pt,
                    style.width,
                    style.height,
                    self.page_content_width(),
                );
                let idx = self.images.len();
                self.images.push(decoded);
                self.image_cache.insert(src.to_owned(), Some(idx));
                out.push(InlineItem::Image {
                    image_index: idx,
                    w,
                    h,
                    link,
                });
            }
            Err(PdfError::LimitExceeded(msg)) => return Err(PdfError::LimitExceeded(msg)),
            Err(err) => {
                self.diagnostics.push(Diagnostic::new(
                    DiagnosticKind::Resource,
                    format!("failed to decode image {src:?}: {err}"),
                ));
                self.image_cache.insert(src.to_owned(), None);
                if let Some(alt) = self.dom.attr(node_id, "alt")
                    && !alt.trim().is_empty()
                {
                    self.push_text_inline(alt, style, link, out);
                }
            }
        }
        Ok(())
    }

    fn collect_inline_svg(
        &mut self,
        node_id: NodeId,
        style: &ComputedStyle,
        link: Option<Arc<str>>,
        out: &mut Vec<InlineItem>,
    ) -> Result<()> {
        let xml = self.dom.serialize_xml(node_id);
        match parse_svg(xml.as_bytes(), self.options.dpi, &self.options.limits) {
            Ok(svg) => {
                let svg = Arc::new(svg);
                let (w, h) = resolve_replaced_size(
                    svg.width_pt,
                    svg.height_pt,
                    style.width,
                    style.height,
                    self.page_content_width(),
                );
                out.push(InlineItem::Svg { svg, w, h, link });
            }
            Err(PdfError::LimitExceeded(msg)) => return Err(PdfError::LimitExceeded(msg)),
            Err(err) => {
                self.diagnostics.push(Diagnostic::new(
                    DiagnosticKind::Layout,
                    format!("failed to parse inline <svg>: {err}"),
                ));
            }
        }
        Ok(())
    }

    fn push_text_inline(
        &mut self,
        text: &str,
        style: &ComputedStyle,
        link: Option<Arc<str>>,
        out: &mut Vec<InlineItem>,
    ) {
        let primary = self.fonts.resolve(
            &style.font_families,
            style.font_bold,
            style.font_italic,
            &self.options.default_font,
        );
        let line_height = style.effective_line_height(self.options.font_height_ratio);

        // If using Base 14 and some characters are outside WinAnsi, split and use embedded Unicode fallback when available
        if matches!(primary, FontId::Base14(_))
            && text
                .chars()
                .any(|c| !c.is_control() && char_to_winansi(c).is_none())
        {
            let mut seg = String::new();
            let mut seg_font = primary;
            for ch in text.chars() {
                let chosen = if ch.is_control() || char_to_winansi(ch).is_some() {
                    primary
                } else {
                    self.fonts
                        .find_unicode_fallback(ch, style.font_bold, style.font_italic)
                        .unwrap_or(primary)
                };
                if chosen != seg_font && !seg.is_empty() {
                    out.push(InlineItem::Text {
                        text: std::mem::take(&mut seg),
                        font: seg_font,
                        font_size: style.font_size,
                        color: style.color,
                        background: style.background_color,
                        underline: style.underline,
                        line_through: style.line_through,
                        white_space: style.white_space,
                        link: link.clone(),
                        line_height,
                    });
                }
                seg_font = chosen;
                seg.push(ch);
            }
            if !seg.is_empty() {
                out.push(InlineItem::Text {
                    text: seg,
                    font: seg_font,
                    font_size: style.font_size,
                    color: style.color,
                    background: style.background_color,
                    underline: style.underline,
                    line_through: style.line_through,
                    white_space: style.white_space,
                    link,
                    line_height,
                });
            }
            return;
        }

        out.push(InlineItem::Text {
            text: text.to_owned(),
            font: primary,
            font_size: style.font_size,
            color: style.color,
            background: style.background_color,
            underline: style.underline,
            line_through: style.line_through,
            white_space: style.white_space,
            link,
            line_height,
        });
    }

    fn flush_inline_items(
        &mut self,
        items: &mut Vec<InlineItem>,
        block_style: &ComputedStyle,
        x: f64,
        avail_w: f64,
    ) -> Result<()> {
        let taken = std::mem::take(items);
        let lines = self.wrap_inline_items(&taken, avail_w);
        for line in lines {
            if line.items.is_empty() && !line.explicit_break {
                continue;
            }
            let line_h = line.height.max(1.0);
            if self.cur_y + line_h > self.page_content_bottom() + 0.5 && self.page_has_content {
                self.new_page()?;
            }

            let offset_x = match block_style.text_align {
                TextAlign::Center => ((avail_w - line.width) / 2.0).max(0.0),
                TextAlign::Right => (avail_w - line.width).max(0.0),
                TextAlign::Left | TextAlign::Justify => 0.0,
            };

            let mut pen_x = x + offset_x;
            let line_top = self.cur_y;
            let baseline_y = line_top + line.ascent;

            for placed in line.items {
                match placed {
                    PlacedInline::Text {
                        text,
                        font,
                        font_size,
                        color,
                        background,
                        underline,
                        line_through,
                        width,
                        link,
                    } => {
                        if background.is_visible() {
                            self.push_op(PaintOp::Rect(RectOp {
                                x: pen_x,
                                y: line_top,
                                w: width,
                                h: line_h,
                                color: background,
                            }))?;
                        }
                        self.push_op(PaintOp::Text(TextOp {
                            x: pen_x,
                            baseline_y,
                            font,
                            font_size,
                            color,
                            text,
                            width,
                            underline,
                            line_through,
                        }))?;
                        if let Some(href) = link {
                            self.emit_link_rect(pen_x, line_top, width, line_h, &href)?;
                        }
                        pen_x += width;
                    }
                    PlacedInline::Image {
                        image_index,
                        w,
                        h,
                        link,
                    } => {
                        let img_y = line_top + (line_h - h).max(0.0);
                        self.push_op(PaintOp::Image(ImageOp {
                            image_index,
                            x: pen_x,
                            y: img_y,
                            w,
                            h,
                        }))?;
                        if let Some(href) = link {
                            self.emit_link_rect(pen_x, img_y, w, h, &href)?;
                        }
                        pen_x += w;
                    }
                    PlacedInline::Svg { svg, w, h, link } => {
                        let svg_y = line_top + (line_h - h).max(0.0);
                        self.push_op(PaintOp::Svg(SvgOp {
                            svg,
                            x: pen_x,
                            y: svg_y,
                            w,
                            h,
                        }))?;
                        if let Some(href) = link {
                            self.emit_link_rect(pen_x, svg_y, w, h, &href)?;
                        }
                        pen_x += w;
                    }
                }
            }

            self.cur_y += line_h;
        }
        Ok(())
    }

    fn emit_link_rect(&mut self, x: f64, y: f64, w: f64, h: f64, href: &Arc<str>) -> Result<()> {
        if let Some(frag) = href.strip_prefix('#') {
            let trimmed = frag.trim();
            if !trimmed.is_empty() {
                self.push_link(LinkAnnotation {
                    x,
                    y,
                    w,
                    h,
                    target: LinkTarget::InternalAnchor(Arc::clone(href)),
                })?;
            }
        } else if is_safe_link_uri(href) {
            self.push_link(LinkAnnotation {
                x,
                y,
                w,
                h,
                target: LinkTarget::ExternalUri(Arc::clone(href)),
            })?;
        }
        Ok(())
    }

    fn wrap_inline_items(&mut self, items: &[InlineItem], max_w: f64) -> Vec<WrappedLine> {
        let mut lines: Vec<WrappedLine> = Vec::new();
        let mut cur = WrappedLine::empty();
        let mut prev_ended_space = true;

        for item in items {
            match item {
                InlineItem::LineBreak { line_height } => {
                    cur.height = cur.height.max(*line_height);
                    cur.ascent = cur.ascent.max(*line_height * 0.78);
                    cur.explicit_break = true;
                    lines.push(cur);
                    cur = WrappedLine::empty();
                    prev_ended_space = true;
                }
                InlineItem::Image {
                    image_index,
                    w,
                    h,
                    link,
                } => {
                    if cur.width > 0.0 && cur.width + *w > max_w + 0.5 {
                        lines.push(cur);
                        cur = WrappedLine::empty();
                    }
                    cur.width += *w;
                    cur.height = cur.height.max(*h);
                    cur.ascent = cur.ascent.max(*h);
                    cur.items.push(PlacedInline::Image {
                        image_index: *image_index,
                        w: *w,
                        h: *h,
                        link: link.clone(),
                    });
                    prev_ended_space = false;
                }
                InlineItem::Svg { svg, w, h, link } => {
                    if cur.width > 0.0 && cur.width + *w > max_w + 0.5 {
                        lines.push(cur);
                        cur = WrappedLine::empty();
                    }
                    cur.width += *w;
                    cur.height = cur.height.max(*h);
                    cur.ascent = cur.ascent.max(*h);
                    cur.items.push(PlacedInline::Svg {
                        svg: svg.clone(),
                        w: *w,
                        h: *h,
                        link: link.clone(),
                    });
                    prev_ended_space = false;
                }
                InlineItem::Text {
                    text,
                    font,
                    font_size,
                    color,
                    background,
                    underline,
                    line_through,
                    white_space,
                    link,
                    line_height,
                } => {
                    let ascent = self.fonts.ascender_ratio(*font) * *font_size
                        + ((*line_height - *font_size).max(0.0) / 2.0);
                    match white_space {
                        WhiteSpace::Pre | WhiteSpace::PreWrap => {
                            let pre_lines: Vec<&str> = text.split('\n').collect();
                            for (idx, part) in pre_lines.iter().enumerate() {
                                if idx > 0 {
                                    cur.height = cur.height.max(*line_height);
                                    cur.ascent = cur.ascent.max(ascent);
                                    cur.explicit_break = true;
                                    lines.push(cur);
                                    cur = WrappedLine::empty();
                                }
                                let clean = part.trim_end_matches('\r');
                                if !clean.is_empty() {
                                    let w =
                                        self.fonts
                                            .measure_text(*font, *font_size, clean, self.diagnostics);
                                    cur.width += w;
                                    cur.height = cur.height.max(*line_height);
                                    cur.ascent = cur.ascent.max(ascent);
                                    cur.items.push(PlacedInline::Text {
                                        text: clean.to_owned(),
                                        font: *font,
                                        font_size: *font_size,
                                        color: *color,
                                        background: *background,
                                        underline: *underline,
                                        line_through: *line_through,
                                        width: w,
                                        link: link.clone(),
                                    });
                                }
                            }
                            prev_ended_space = text.ends_with('\n') || text.ends_with(' ');
                        }
                        WhiteSpace::Normal | WhiteSpace::NoWrap => {
                            let tokens = tokenize_normal_ws(text, prev_ended_space);
                            if let Some(last) = tokens.last() {
                                prev_ended_space = last == " ";
                            }
                            for tok in tokens {
                                if tok == " " && cur.items.is_empty() {
                                    continue;
                                }
                                let w = self.fonts.measure_text(*font, *font_size, &tok, self.diagnostics);
                                if *white_space == WhiteSpace::Normal
                                    && tok != " "
                                    && !cur.items.is_empty()
                                    && cur.width + w > max_w + 0.5
                                {
                                    trim_trailing_space(&mut cur);
                                    lines.push(cur);
                                    cur = WrappedLine::empty();
                                }
                                // Merge adjacent text runs with identical style on the same line
                                let merged = if let Some(PlacedInline::Text {
                                    text: prev_text,
                                    font: pf,
                                    font_size: pfs,
                                    color: pc,
                                    background: pbg,
                                    underline: pu,
                                    line_through: plt,
                                    width: pw,
                                    link: pl,
                                }) = cur.items.last_mut()
                                    && *pf == *font
                                    && (*pfs - *font_size).abs() < 1e-4
                                    && *pc == *color
                                    && *pbg == *background
                                    && *pu == *underline
                                    && *plt == *line_through
                                    && *pl == *link
                                {
                                    prev_text.push_str(&tok);
                                    *pw += w;
                                    true
                                } else {
                                    false
                                };

                                if !merged {
                                    cur.items.push(PlacedInline::Text {
                                        text: tok,
                                        font: *font,
                                        font_size: *font_size,
                                        color: *color,
                                        background: *background,
                                        underline: *underline,
                                        line_through: *line_through,
                                        width: w,
                                        link: link.clone(),
                                    });
                                }
                                cur.width += w;
                                cur.height = cur.height.max(*line_height);
                                cur.ascent = cur.ascent.max(ascent);
                            }
                        }
                    }
                }
            }
        }

        if !cur.items.is_empty() || cur.explicit_break {
            trim_trailing_space(&mut cur);
            if !cur.items.is_empty() || cur.explicit_break {
                lines.push(cur);
            }
        }
        lines
    }

    fn estimate_block_height(&mut self, node_id: NodeId, style: &ComputedStyle, avail_w: f64) -> f64 {
        if let Length::Pt(h) = style.height {
            return h
                + style.margin.top
                + style.margin.bottom
                + style.padding.top
                + style.padding.bottom
                + style.border_top.width
                + style.border_bottom.width;
        }
        let inner_w = (resolve_width(
            style.width,
            (avail_w - style.margin.left - style.margin.right).max(1.0),
        ) - style.padding.left
            - style.padding.right
            - style.border_left.width
            - style.border_right.width)
            .max(1.0);
        let mut h = style.margin.top
            + style.border_top.width
            + style.padding.top
            + style.padding.bottom
            + style.border_bottom.width
            + style.margin.bottom;
        let children = self.dom.node(node_id).children.clone();
        let mut inline_buf = Vec::new();
        for child_id in children {
            match &self.dom.node(child_id).kind {
                NodeKind::Text(t) if !t.is_empty() => {
                    self.push_text_inline(t, style, None, &mut inline_buf);
                }
                NodeKind::Element { .. } => {
                    let cstyle =
                        self.stylesheet
                            .compute_style(self.dom, child_id, style, self.options.dpi, 12.0);
                    if cstyle.display == Display::None {
                        continue;
                    }
                    if is_block_level(cstyle.display) {
                        if !inline_buf.is_empty() {
                            let lines = self.wrap_inline_items(&inline_buf, inner_w);
                            h += lines.iter().map(|l| l.height).sum::<f64>();
                            inline_buf.clear();
                        }
                        h += self.estimate_block_height(child_id, &cstyle, inner_w);
                    } else {
                        let _ = self.collect_inline_element(child_id, &cstyle, None, &mut inline_buf);
                    }
                }
                _ => {}
            }
        }
        if !inline_buf.is_empty() {
            let lines = self.wrap_inline_items(&inline_buf, inner_w);
            h += lines.iter().map(|l| l.height).sum::<f64>();
        }
        h
    }

    fn layout_table(
        &mut self,
        table_id: NodeId,
        table_style: &ComputedStyle,
        table_x: f64,
        table_w: f64,
    ) -> Result<()> {
        let mut col_specs: Vec<Length> = Vec::new();
        let mut header_rows: Vec<(NodeId, ComputedStyle)> = Vec::new();
        let mut body_rows: Vec<(NodeId, ComputedStyle)> = Vec::new();
        let mut footer_rows: Vec<(NodeId, ComputedStyle)> = Vec::new();

        for &child_id in &self.dom.node(table_id).children {
            let Some(tag) = self.dom.tag_name(child_id) else {
                continue;
            };
            let cstyle =
                self.stylesheet
                    .compute_style(self.dom, child_id, table_style, self.options.dpi, 12.0);
            if cstyle.display == Display::None {
                continue;
            }
            match tag {
                "colgroup" => {
                    for &col_id in &self.dom.node(child_id).children {
                        if self.dom.tag_name(col_id) == Some("col") {
                            let col_style = self.stylesheet.compute_style(
                                self.dom,
                                col_id,
                                &cstyle,
                                self.options.dpi,
                                12.0,
                            );
                            let span = table_span(self.dom, col_id, "span")?;
                            let cols = table_add(col_specs.len(), span, MAX_TABLE_COLUMNS)?;
                            col_specs.resize(cols, col_style.width);
                        }
                    }
                }
                "col" => {
                    let span = table_span(self.dom, child_id, "span")?;
                    let cols = table_add(col_specs.len(), span, MAX_TABLE_COLUMNS)?;
                    col_specs.resize(cols, cstyle.width);
                }
                "thead" => collect_rows(
                    self.dom,
                    self.stylesheet,
                    child_id,
                    &cstyle,
                    self.options.dpi,
                    &mut header_rows,
                ),
                "tbody" => collect_rows(
                    self.dom,
                    self.stylesheet,
                    child_id,
                    &cstyle,
                    self.options.dpi,
                    &mut body_rows,
                ),
                "tfoot" => collect_rows(
                    self.dom,
                    self.stylesheet,
                    child_id,
                    &cstyle,
                    self.options.dpi,
                    &mut footer_rows,
                ),
                "tr" => body_rows.push((child_id, cstyle)),
                _ => {}
            }
        }

        // Determine total column count
        let mut num_cols = col_specs.len();
        let mut expanded_cells = 0usize;
        let mut rows = 0usize;
        for (row_id, _) in header_rows
            .iter()
            .chain(body_rows.iter())
            .chain(footer_rows.iter())
        {
            let count = count_row_columns(self.dom, *row_id, &mut expanded_cells)?;
            rows = table_add(rows, 1, MAX_TABLE_CELLS)?;
            num_cols = num_cols.max(count);
        }
        table_area(rows, num_cols)?;
        if num_cols == 0 {
            return Ok(());
        }

        // Compute concrete column widths summing to table_w
        let col_widths = compute_column_widths(&col_specs, num_cols, table_w);

        // Pre-measure header height for repeat checks
        let header_total_h: f64 = header_rows
            .iter()
            .map(|(rid, rstyle)| {
                self.measure_table_row(*rid, rstyle, &col_widths, table_style.border_collapse)
            })
            .sum();

        // Render initial header rows
        if !header_rows.is_empty() {
            if self.cur_y + header_total_h > self.page_content_bottom() + 0.5 && self.page_has_content {
                self.new_page()?;
            }
            for (rid, rstyle) in &header_rows {
                self.render_table_row(*rid, rstyle, table_x, &col_widths, table_style.border_collapse)?;
            }
        }

        // Render body rows, repeating thead on each continuation page when room permits
        for (rid, rstyle) in &body_rows {
            let row_h = self.measure_table_row(*rid, rstyle, &col_widths, table_style.border_collapse);
            if self.cur_y + row_h > self.page_content_bottom() + 0.5 && self.page_has_content {
                self.new_page()?;
                let fresh_h = self.fresh_page_content_height();
                if !header_rows.is_empty() && header_total_h + row_h <= fresh_h + 0.5 {
                    for (hrid, hrstyle) in &header_rows {
                        self.render_table_row(
                            *hrid,
                            hrstyle,
                            table_x,
                            &col_widths,
                            table_style.border_collapse,
                        )?;
                    }
                }
            }
            self.render_table_row(*rid, rstyle, table_x, &col_widths, table_style.border_collapse)?;
        }

        // Render footer rows
        for (rid, rstyle) in &footer_rows {
            let row_h = self.measure_table_row(*rid, rstyle, &col_widths, table_style.border_collapse);
            if self.cur_y + row_h > self.page_content_bottom() + 0.5 && self.page_has_content {
                self.new_page()?;
            }
            self.render_table_row(*rid, rstyle, table_x, &col_widths, table_style.border_collapse)?;
        }

        Ok(())
    }

    fn measure_table_row(
        &mut self,
        row_id: NodeId,
        row_style: &ComputedStyle,
        col_widths: &[f64],
        border_collapse: bool,
    ) -> f64 {
        let mut max_h = match row_style.height {
            Length::Pt(h) => h,
            _ => 0.0,
        };
        let mut col_idx = 0usize;
        let children = self.dom.node(row_id).children.clone();
        for cell_id in children {
            let Some(tag) = self.dom.tag_name(cell_id) else {
                continue;
            };
            if tag != "td" && tag != "th" {
                continue;
            }
            let cstyle = self
                .stylesheet
                .compute_style(self.dom, cell_id, row_style, self.options.dpi, 12.0);
            let colspan = self
                .dom
                .attr(cell_id, "colspan")
                .and_then(|s| s.trim().parse::<usize>().ok())
                .unwrap_or(1)
                .max(1);
            let cell_w: f64 = col_widths
                .iter()
                .skip(col_idx)
                .take(colspan)
                .sum::<f64>()
                .max(1.0);
            col_idx += colspan;

            let border_v = if border_collapse {
                cstyle.border_top.width.max(cstyle.border_bottom.width)
            } else {
                cstyle.border_top.width + cstyle.border_bottom.width
            };
            let border_h = cstyle.border_left.width + cstyle.border_right.width;
            let inner_w = (cell_w - cstyle.padding.left - cstyle.padding.right - border_h).max(1.0);
            let content_h = self.measure_cell_content(cell_id, &cstyle, inner_w);
            let explicit_h = match cstyle.height {
                Length::Pt(h) => h,
                _ => 0.0,
            };
            let cell_total =
                content_h.max(explicit_h) + cstyle.padding.top + cstyle.padding.bottom + border_v;
            max_h = max_h.max(cell_total);
        }
        max_h.max(12.0)
    }

    fn measure_cell_content(&mut self, cell_id: NodeId, cell_style: &ComputedStyle, inner_w: f64) -> f64 {
        let mut inline_buf = Vec::new();
        let mut total_h = 0.0;
        let children = self.dom.node(cell_id).children.clone();
        for child_id in children {
            match &self.dom.node(child_id).kind {
                NodeKind::Text(t) if !t.is_empty() => {
                    self.push_text_inline(t, cell_style, None, &mut inline_buf);
                }
                NodeKind::Element { .. } => {
                    let s =
                        self.stylesheet
                            .compute_style(self.dom, child_id, cell_style, self.options.dpi, 12.0);
                    if s.display == Display::None {
                        continue;
                    }
                    if is_block_level(s.display) {
                        if !inline_buf.is_empty() {
                            let lines = self.wrap_inline_items(&inline_buf, inner_w);
                            total_h += lines.iter().map(|l| l.height).sum::<f64>();
                            inline_buf.clear();
                        }
                        total_h += self.estimate_block_height(child_id, &s, inner_w);
                    } else {
                        let _ = self.collect_inline_element(child_id, &s, None, &mut inline_buf);
                    }
                }
                _ => {}
            }
        }
        if !inline_buf.is_empty() {
            let lines = self.wrap_inline_items(&inline_buf, inner_w);
            total_h += lines.iter().map(|l| l.height).sum::<f64>();
        }
        total_h
    }

    fn render_table_row(
        &mut self,
        row_id: NodeId,
        row_style: &ComputedStyle,
        table_x: f64,
        col_widths: &[f64],
        border_collapse: bool,
    ) -> Result<()> {
        let row_h = self.measure_table_row(row_id, row_style, col_widths, border_collapse);
        let row_y = self.cur_y;
        let row_page = self.cur_page;
        let mut cell_x = table_x;
        let mut col_idx = 0usize;

        let children = self.dom.node(row_id).children.clone();
        for cell_id in children {
            let Some(tag) = self.dom.tag_name(cell_id) else {
                continue;
            };
            if tag != "td" && tag != "th" {
                continue;
            }
            let cstyle = self
                .stylesheet
                .compute_style(self.dom, cell_id, row_style, self.options.dpi, 12.0);
            let colspan = self
                .dom
                .attr(cell_id, "colspan")
                .and_then(|s| s.trim().parse::<usize>().ok())
                .unwrap_or(1)
                .max(1);
            let cell_w: f64 = col_widths
                .iter()
                .skip(col_idx)
                .take(colspan)
                .sum::<f64>()
                .max(1.0);
            col_idx += colspan;

            let bg = if cstyle.background_color.is_visible() {
                cstyle.background_color
            } else {
                row_style.background_color
            };
            if bg.is_visible() {
                self.push_op(PaintOp::Rect(RectOp {
                    x: cell_x,
                    y: row_y,
                    w: cell_w,
                    h: row_h,
                    color: bg,
                }))?;
            }
            self.draw_box_borders(cell_x, row_y, cell_w, row_h, &cstyle)?;

            // Render cell content pinned to row_page so cells sit side-by-side cleanly
            self.cur_page = row_page;
            self.cur_y = row_y + cstyle.border_top.width + cstyle.padding.top;
            let inner_x = cell_x + cstyle.border_left.width + cstyle.padding.left;
            let inner_w = (cell_w
                - cstyle.border_left.width
                - cstyle.border_right.width
                - cstyle.padding.left
                - cstyle.padding.right)
                .max(1.0);
            self.layout_children(cell_id, &cstyle, inner_x, inner_w, None)?;

            cell_x += cell_w;
        }

        self.cur_page = row_page;
        self.cur_y = row_y + row_h;
        Ok(())
    }

    fn draw_box_borders(&mut self, x: f64, y: f64, w: f64, h: f64, style: &ComputedStyle) -> Result<()> {
        for (edge, x1, y1, x2, y2) in [
            (&style.border_top, x, y, x + w, y),
            (&style.border_right, x + w, y, x + w, y + h),
            (&style.border_bottom, x, y + h, x + w, y + h),
            (&style.border_left, x, y, x, y + h),
        ] {
            if edge.visible && edge.width > 0.0 && edge.color.is_visible() {
                self.push_op(PaintOp::Line(LineOp {
                    x1,
                    y1,
                    x2,
                    y2,
                    width: edge.width,
                    color: edge.color,
                }))?;
            }
        }
        Ok(())
    }

    fn render_margin_boxes(&mut self) -> Result<()> {
        let total_pages = self.pages.len();
        for page_idx in 0..total_pages {
            let page_style = self.pages[page_idx].style.clone();
            if page_style.margin_boxes.is_empty() {
                continue;
            }
            let page_w = page_style.media_box.width();
            let page_h = page_style.media_box.height();
            let margin = page_style.margin;

            for mb in &page_style.margin_boxes {
                let mut text = String::new();
                for tok in mb.content.iter() {
                    match tok {
                        MarginContentToken::Literal(s) => text.push_str(s),
                        MarginContentToken::PageCounter => {
                            text.push_str(&(page_idx + 1).to_string());
                        }
                        MarginContentToken::PagesCounter => {
                            text.push_str(&total_pages.to_string());
                        }
                    }
                }
                if text.is_empty() {
                    continue;
                }
                let fams = mb
                    .font_family
                    .clone()
                    .map(|f| vec![f.to_string()])
                    .unwrap_or_else(|| vec![self.options.default_font.clone()]);
                let font = self
                    .fonts
                    .resolve(&fams, false, false, &self.options.default_font);
                let width = self
                    .fonts
                    .measure_text(font, mb.font_size, &text, self.diagnostics);
                let asc = self.fonts.ascender_ratio(font) * mb.font_size;

                let x = match mb.position {
                    MarginBoxPosition::TopLeft | MarginBoxPosition::BottomLeft => margin.left,
                    MarginBoxPosition::TopCenter | MarginBoxPosition::BottomCenter => {
                        ((page_w - width) / 2.0).max(0.0)
                    }
                    MarginBoxPosition::TopRight | MarginBoxPosition::BottomRight => {
                        (page_w - margin.right - width).max(0.0)
                    }
                };
                let baseline_y = match mb.position {
                    MarginBoxPosition::TopLeft
                    | MarginBoxPosition::TopCenter
                    | MarginBoxPosition::TopRight => (margin.top / 2.0) + (asc / 2.0),
                    MarginBoxPosition::BottomLeft
                    | MarginBoxPosition::BottomCenter
                    | MarginBoxPosition::BottomRight => page_h - (margin.bottom / 2.0) + (asc / 2.0),
                };

                self.charge_draw_ops(1)?;
                self.charge_draw_text(text.len())?;
                self.pages[page_idx].ops.push(PaintOp::Text(TextOp {
                    x,
                    baseline_y,
                    font,
                    font_size: mb.font_size,
                    color: mb.color,
                    text,
                    width,
                    underline: false,
                    line_through: false,
                }));
            }
        }
        Ok(())
    }
}

struct WrappedLine {
    items: Vec<PlacedInline>,
    width: f64,
    height: f64,
    ascent: f64,
    explicit_break: bool,
}

impl WrappedLine {
    const fn empty() -> Self {
        Self {
            items: Vec::new(),
            width: 0.0,
            height: 0.0,
            ascent: 0.0,
            explicit_break: false,
        }
    }
}

enum PlacedInline {
    Text {
        text: String,
        font: FontId,
        font_size: f64,
        color: Color,
        background: Color,
        underline: bool,
        line_through: bool,
        width: f64,
        link: Option<Arc<str>>,
    },
    Image {
        image_index: usize,
        w: f64,
        h: f64,
        link: Option<Arc<str>>,
    },
    Svg {
        svg: Arc<ParsedSvg>,
        w: f64,
        h: f64,
        link: Option<Arc<str>>,
    },
}

fn is_block_level(display: Display) -> bool {
    matches!(
        display,
        Display::Block
            | Display::ListItem
            | Display::Table
            | Display::TableHeaderGroup
            | Display::TableRowGroup
            | Display::TableFooterGroup
            | Display::TableRow
            | Display::TableCell
    )
}

fn resolve_width(length: Length, avail: f64) -> f64 {
    match length {
        Length::Auto => avail,
        Length::Pt(pt) => pt.max(1.0),
        Length::Percent(pct) => (avail * pct / 100.0).max(1.0),
    }
}

fn resolve_replaced_size(
    intrinsic_w: f64,
    intrinsic_h: f64,
    css_w: Length,
    css_h: Length,
    avail_w: f64,
) -> (f64, f64) {
    let w_opt = match css_w {
        Length::Auto => None,
        Length::Pt(pt) if pt > 0.0 => Some(pt),
        Length::Percent(pct) if pct > 0.0 => Some(avail_w * pct / 100.0),
        _ => None,
    };
    let h_opt = match css_h {
        Length::Auto => None,
        Length::Pt(pt) if pt > 0.0 => Some(pt),
        _ => None,
    };
    match (w_opt, h_opt) {
        (Some(w), Some(h)) => (w, h),
        (Some(w), None) => {
            let h = if intrinsic_w > 0.0 {
                w * intrinsic_h / intrinsic_w
            } else {
                intrinsic_h
            };
            (w, h.max(1.0))
        }
        (None, Some(h)) => {
            let w = if intrinsic_h > 0.0 {
                h * intrinsic_w / intrinsic_h
            } else {
                intrinsic_w
            };
            (w.max(1.0), h)
        }
        (None, None) => (intrinsic_w.max(1.0), intrinsic_h.max(1.0)),
    }
}

fn collect_rows(
    dom: &DomTree,
    stylesheet: &Stylesheet,
    section_id: NodeId,
    section_style: &ComputedStyle,
    dpi: f64,
    out: &mut Vec<(NodeId, ComputedStyle)>,
) {
    for &child_id in &dom.node(section_id).children {
        if dom.tag_name(child_id) == Some("tr") {
            let rstyle = stylesheet.compute_style(dom, child_id, section_style, dpi, 12.0);
            if rstyle.display != Display::None {
                out.push((child_id, rstyle));
            }
        }
    }
}

const MAX_TABLE_SPAN: usize = 128;
const MAX_TABLE_COLUMNS: usize = 1024;
const MAX_TABLE_CELLS: usize = 100_000;

fn table_limit() -> PdfError {
    PdfError::LimitExceeded("table span, column or cell count exceeded limit".to_owned())
}

fn table_span(dom: &DomTree, node: NodeId, name: &str) -> Result<usize> {
    let Some(value) = dom.attr(node, name) else {
        return Ok(1);
    };
    let value = value.trim().strip_prefix('+').unwrap_or(value.trim());
    if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
        return Ok(1);
    }
    value
        .parse::<usize>()
        .ok()
        .filter(|&span| span <= MAX_TABLE_SPAN)
        .map(|span| span.max(1))
        .ok_or_else(table_limit)
}

fn table_add(left: usize, right: usize, max: usize) -> Result<usize> {
    left.checked_add(right)
        .filter(|&sum| sum <= max)
        .ok_or_else(table_limit)
}

fn table_area(rows: usize, columns: usize) -> Result<usize> {
    rows.checked_mul(columns)
        .filter(|&area| area <= MAX_TABLE_CELLS)
        .ok_or_else(table_limit)
}

fn count_row_columns(dom: &DomTree, row_id: NodeId, expanded_cells: &mut usize) -> Result<usize> {
    let mut count = 0usize;
    for &cell_id in &dom.node(row_id).children {
        if matches!(dom.tag_name(cell_id), Some("td" | "th")) {
            let colspan = table_span(dom, cell_id, "colspan")?;
            let rowspan = table_span(dom, cell_id, "rowspan")?;
            count = table_add(count, colspan, MAX_TABLE_COLUMNS)?;
            *expanded_cells = table_add(*expanded_cells, table_area(rowspan, colspan)?, MAX_TABLE_CELLS)?;
        }
    }
    Ok(count)
}

fn compute_column_widths(col_specs: &[Length], num_cols: usize, table_w: f64) -> Vec<f64> {
    let mut widths: Vec<Option<f64>> = vec![None; num_cols];
    let mut fixed_sum = 0.0;
    let mut auto_count = 0usize;

    for (idx, w_slot) in widths.iter_mut().enumerate() {
        let spec = col_specs.get(idx).copied().unwrap_or(Length::Auto);
        match spec {
            Length::Pt(pt) if pt > 0.0 => {
                *w_slot = Some(pt);
                fixed_sum += pt;
            }
            Length::Percent(pct) if pct > 0.0 => {
                let pt = table_w * pct / 100.0;
                *w_slot = Some(pt);
                fixed_sum += pt;
            }
            _ => auto_count += 1,
        }
    }

    let remaining = (table_w - fixed_sum).max(0.0);
    let auto_w = if auto_count > 0 {
        (remaining / auto_count as f64).max(10.0)
    } else {
        0.0
    };

    let mut result: Vec<f64> = widths.into_iter().map(|w| w.unwrap_or(auto_w)).collect();
    let total: f64 = result.iter().sum();
    if total > 0.0 && (total - table_w).abs() > 0.5 && total > table_w {
        let scale = table_w / total;
        for w in &mut result {
            *w *= scale;
        }
    }
    result
}

fn format_list_marker(ctx: &ListContext) -> String {
    match ctx.style {
        ListStyleType::None => String::new(),
        ListStyleType::Decimal => format!("{}. ", ctx.next_index),
        ListStyleType::LowerAlpha => format!("{}. ", alpha_marker(ctx.next_index, false)),
        ListStyleType::UpperAlpha => format!("{}. ", alpha_marker(ctx.next_index, true)),
        ListStyleType::LowerRoman => format!("{}. ", roman_marker(ctx.next_index, false)),
        ListStyleType::UpperRoman => format!("{}. ", roman_marker(ctx.next_index, true)),
        ListStyleType::Disc | ListStyleType::Circle | ListStyleType::Square => {
            if ctx.ordered {
                format!("{}. ", ctx.next_index)
            } else {
                // Standard bullet (WinAnsi 0x95) for all nesting depths so Base 14 renders cleanly
                "\u{2022} ".to_owned()
            }
        }
    }
}

fn alpha_marker(index: i64, upper: bool) -> String {
    if index <= 0 {
        return index.to_string();
    }
    let mut n = index - 1;
    let mut chars = Vec::new();
    let base = if upper { b'A' } else { b'a' };
    loop {
        chars.push((base + (n % 26) as u8) as char);
        n = n / 26 - 1;
        if n < 0 {
            break;
        }
    }
    chars.into_iter().rev().collect()
}

fn roman_marker(index: i64, upper: bool) -> String {
    if !(1..=3999).contains(&index) {
        return index.to_string();
    }
    const TABLE: &[(i64, &str)] = &[
        (1000, "M"),
        (900, "CM"),
        (500, "D"),
        (400, "CD"),
        (100, "C"),
        (90, "XC"),
        (50, "L"),
        (40, "XL"),
        (10, "X"),
        (9, "IX"),
        (5, "V"),
        (4, "IV"),
        (1, "I"),
    ];
    let mut n = index;
    let mut s = String::new();
    for &(val, sym) in TABLE {
        while n >= val {
            s.push_str(sym);
            n -= val;
        }
    }
    if upper { s } else { s.to_ascii_lowercase() }
}

fn heading_level(tag: &str) -> Option<u8> {
    match tag {
        "h1" => Some(1),
        "h2" => Some(2),
        "h3" => Some(3),
        "h4" => Some(4),
        "h5" => Some(5),
        "h6" => Some(6),
        _ => None,
    }
}

fn normalize_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn tokenize_normal_ws(text: &str, prev_ended_space: bool) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut in_ws = prev_ended_space;
    let mut word = String::new();

    for ch in text.chars() {
        if ch.is_whitespace() {
            if !word.is_empty() {
                tokens.push(std::mem::take(&mut word));
            }
            if !in_ws {
                tokens.push(" ".to_owned());
                in_ws = true;
            }
        } else {
            in_ws = false;
            word.push(ch);
        }
    }
    if !word.is_empty() {
        tokens.push(word);
    }
    tokens
}

fn trim_trailing_space(line: &mut WrappedLine) {
    if let Some(PlacedInline::Text { text, width, .. }) = line.items.last_mut()
        && text.ends_with(' ')
    {
        let trimmed = text.trim_end_matches(' ');
        if trimmed.is_empty() {
            let removed_w = *width;
            line.items.pop();
            line.width = (line.width - removed_w).max(0.0);
        } else {
            let ratio = trimmed.len() as f64 / text.len().max(1) as f64;
            let new_w = *width * ratio;
            line.width = (line.width - (*width - new_w)).max(0.0);
            *width = new_w;
            *text = trimmed.to_owned();
        }
    }
}

fn looks_like_svg(bytes: &[u8]) -> bool {
    let prefix = std::str::from_utf8(&bytes[..bytes.len().min(256)]).unwrap_or("");
    let trimmed = prefix.trim_start();
    trimmed.starts_with("<svg") || (trimmed.starts_with("<?xml") && trimmed.contains("<svg"))
}

fn is_safe_link_uri(href: &str) -> bool {
    ["http://", "https://", "mailto:"].iter().any(|prefix| {
        href.get(..prefix.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(prefix))
    })
}

/// Loads external stylesheets (`<link>` and `@import`) into `stylesheet` through `resolver`,
/// preventing recursive import loops and honoring resource quotas.
pub(crate) fn load_author_stylesheets(
    sheets: &[AuthorSheet],
    base: &BaseContext,
    options: &EngineOptions,
    resolver: &dyn ResourceResolver,
    budget: &mut ResourceBudget,
    diagnostics: &mut Vec<Diagnostic>,
) -> Result<Stylesheet> {
    let mut stylesheet = Stylesheet::default();
    let mut loader = StylesheetLoader {
        options,
        resolver,
        budget,
        diagnostics,
        active: Vec::new(),
    };
    for sheet in sheets {
        match sheet {
            AuthorSheet::Inline(css) => loader.parse(&mut stylesheet, css, base)?,
            AuthorSheet::Linked(href) => loader.load(&mut stylesheet, href, base)?,
        }
    }
    Ok(stylesheet)
}

struct StylesheetLoader<'a> {
    options: &'a EngineOptions,
    resolver: &'a dyn ResourceResolver,
    budget: &'a mut ResourceBudget,
    diagnostics: &'a mut Vec<Diagnostic>,
    active: Vec<std::path::PathBuf>,
}

impl StylesheetLoader<'_> {
    fn parse(&mut self, sheet: &mut Stylesheet, css: &str, base: &BaseContext) -> Result<()> {
        sheet.parse_into(css, self.options, base, |sheet, href| {
            self.load(sheet, href, base)
        })
    }

    fn load(&mut self, sheet: &mut Stylesheet, href: &str, base: &BaseContext) -> Result<()> {
        self.budget.charge_request()?;
        let res = match self.resolver.resolve(href, base, self.options) {
            Ok(res) => res,
            Err(err @ PdfError::LimitExceeded(_)) => return Err(err),
            Err(err) => {
                self.diagnostics.push(Diagnostic::new(
                    DiagnosticKind::Resource,
                    format!("failed to load stylesheet {href:?}: {err}"),
                ));
                return Ok(());
            }
        };
        self.budget.check_asset_size(res.bytes.len())?;
        let (source, sheet_base) = stylesheet_base(href, res.resolved_path.as_deref(), base);
        // Only detect cycles on the active import chain. Repeated links and imports
        // in separate branches are valid and each contributes to the cascade.
        if self.active.contains(&source) {
            return Ok(());
        }
        if self.active.len() >= self.options.limits.max_css_depth.min(64) {
            return Err(PdfError::LimitExceeded(
                "CSS import nesting depth exceeded limit".to_owned(),
            ));
        }
        let css = match std::str::from_utf8(&res.bytes) {
            Ok(css) => css,
            Err(err) => {
                self.diagnostics.push(Diagnostic::new(
                    DiagnosticKind::Resource,
                    format!("stylesheet {href:?} is not valid UTF-8: {err}"),
                ));
                return Ok(());
            }
        };
        self.active.push(source);
        let result = self.parse(sheet, css, &sheet_base);
        self.active.pop();
        result
    }
}
