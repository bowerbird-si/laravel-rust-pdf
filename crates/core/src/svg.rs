//! Safe SVG 1.1 subset parser and PDF vector command translator.
//!
//! Uses `roxmltree` (which disallows DTD / external entity expansion by design),
//! rejects `<script>`, `<foreignObject>`, and external references, and converts
//! basic shapes, paths, groups, transforms, fills, and strokes into PDF vector
//! drawing primitives.

use roxmltree::{Document as XmlDocument, Node, ParsingOptions};

use crate::css::{Color, parse_color};
use crate::error::{PdfError, Result};
use crate::options::ResourceLimits;

/// Parsed SVG vector graphic ready to paint into a PDF content stream.
#[derive(Debug)]
pub(crate) struct ParsedSvg {
    pub(crate) width_pt: f64,
    pub(crate) height_pt: f64,
    pub(crate) view_box: [f64; 4],
    pub(crate) commands: Vec<SvgDrawCmd>,
    pub(crate) path_ops: usize,
}

/// 2D affine matrix `[a, b, c, d, e, f]` in SVG coordinates.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Transform2D(pub(crate) [f64; 6]);

impl Transform2D {
    pub(crate) const fn identity() -> Self {
        Self([1.0, 0.0, 0.0, 1.0, 0.0, 0.0])
    }

    pub(crate) fn multiply(self, rhs: Self) -> Self {
        let [a1, b1, c1, d1, e1, f1] = self.0;
        let [a2, b2, c2, d2, e2, f2] = rhs.0;
        Self([
            a1 * a2 + c1 * b2,
            b1 * a2 + d1 * b2,
            a1 * c2 + c1 * d2,
            b1 * c2 + d1 * d2,
            a1 * e2 + c1 * f2 + e1,
            b1 * e2 + d1 * f2 + f1,
        ])
    }
}

/// PDF operands are serialized as f32 even though SVG geometry uses f64.
pub(crate) fn pdf_operands<const N: usize>(values: [f64; N]) -> bool {
    values.into_iter().all(|value| (value as f32).is_finite())
}

fn invalid_operands() -> PdfError {
    PdfError::Render("SVG drawing operands exceed PDF numeric range".to_owned())
}

/// Single vector path operation.
#[derive(Debug, Clone)]
pub(crate) enum PathOp {
    MoveTo(f64, f64),
    LineTo(f64, f64),
    CubicTo(f64, f64, f64, f64, f64, f64),
    Close,
}

/// A painted vector shape inside a [`ParsedSvg`].
#[derive(Debug, Clone)]
pub(crate) struct SvgDrawCmd {
    pub(crate) transform: Transform2D,
    pub(crate) ops: Vec<PathOp>,
    pub(crate) fill: Option<Color>,
    pub(crate) stroke: Option<Color>,
    pub(crate) stroke_width: f64,
}

#[derive(Debug, Clone, Copy)]
struct SvgPaintState {
    fill: Option<Color>,
    stroke: Option<Color>,
    stroke_width: f64,
    transform: Transform2D,
}

impl Default for SvgPaintState {
    fn default() -> Self {
        Self {
            fill: Some(Color::BLACK),
            stroke: None,
            stroke_width: 1.0,
            transform: Transform2D::identity(),
        }
    }
}

/// Parses an SVG XML document into [`ParsedSvg`] vector commands.
pub(crate) fn parse_svg(xml_bytes: &[u8], dpi: f64, limits: &ResourceLimits) -> Result<ParsedSvg> {
    if xml_bytes.len() > limits.max_asset_bytes {
        return Err(PdfError::LimitExceeded(
            "SVG input bytes exceeded limit".to_owned(),
        ));
    }
    let xml = std::str::from_utf8(xml_bytes)
        .map_err(|e| PdfError::Render(format!("SVG is not valid UTF-8: {e}")))?;
    if xml.matches("xmlns").nth(256).is_some() {
        return Err(PdfError::LimitExceeded(
            "SVG XML namespace declarations exceeded limit".to_owned(),
        ));
    }
    check_xml_depth(xml, limits.max_nesting_depth.min(64))?;

    let doc = XmlDocument::parse_with_options(
        xml,
        ParsingOptions {
            nodes_limit: limits.max_svg_nodes,
            // Entities declared in DTDs could introduce markup not seen by the preflight.
            allow_dtd: false,
            entity_resolver: None,
        },
    )
    .map_err(|e| match e {
        roxmltree::Error::NodesLimitReached => {
            PdfError::LimitExceeded("SVG XML node count exceeded limit".to_owned())
        }
        _ => PdfError::Render(format!("invalid SVG XML: {e}")),
    })?;

    let root = doc.root_element();
    if !root.tag_name().name().eq_ignore_ascii_case("svg") {
        return Err(PdfError::Render("SVG root element must be <svg>".to_owned()));
    }

    let px_to_pt = 72.0 / dpi.max(1.0);
    let view_box_attr = root
        .attribute("viewBox")
        .or_else(|| root.attribute("viewbox"))
        .map(parse_view_box)
        .transpose()?;

    let attr_w = root
        .attribute("width")
        .and_then(|s| parse_svg_length(s, px_to_pt));
    let attr_h = root
        .attribute("height")
        .and_then(|s| parse_svg_length(s, px_to_pt));

    let (width_pt, height_pt, view_box) = match (attr_w, attr_h, view_box_attr) {
        (Some(w), Some(h), Some(vb)) => (w, h, vb),
        (Some(w), Some(h), None) => (w, h, [0.0, 0.0, w / px_to_pt, h / px_to_pt]),
        (Some(w), None, Some(vb)) => {
            let h = if vb[2] > 0.0 { w * vb[3] / vb[2] } else { w };
            (w, h, vb)
        }
        (None, Some(h), Some(vb)) => {
            let w = if vb[3] > 0.0 { h * vb[2] / vb[3] } else { h };
            (w, h, vb)
        }
        (None, None, Some(vb)) => (vb[2] * px_to_pt, vb[3] * px_to_pt, vb),
        (Some(w), None, None) => (w, w, [0.0, 0.0, w / px_to_pt, w / px_to_pt]),
        (None, Some(h), None) => (h, h, [0.0, 0.0, h / px_to_pt, h / px_to_pt]),
        (None, None, None) => (300.0 * px_to_pt, 150.0 * px_to_pt, [0.0, 0.0, 300.0, 150.0]),
    };

    let max_dim = f64::from(limits.max_svg_dim);
    if ![width_pt, height_pt, view_box[2], view_box[3]]
        .into_iter()
        .all(|dimension| dimension.is_finite() && dimension > 0.0 && dimension <= max_dim)
        || !view_box[..2].iter().all(|origin| origin.abs() <= max_dim)
    {
        return Err(PdfError::LimitExceeded(
            "SVG dimensions or viewBox outside allowed bounds".to_owned(),
        ));
    }

    let mut commands = Vec::new();
    let mut remaining = limits.max_path_ops;
    walk_svg_node(root, SvgPaintState::default(), &mut commands, &mut remaining)?;

    Ok(ParsedSvg {
        width_pt,
        height_pt,
        view_box,
        commands,
        path_ops: limits.max_path_ops - remaining,
    })
}

// Only count markup here. roxmltree still validates XML names, balanced tags, and syntax.
// Each search consumes its input and does not revisit the skipped text.
fn check_xml_depth(mut xml: &str, max_depth: usize) -> Result<()> {
    let mut depth = 0usize;
    while let Some((_, markup)) = xml.split_once('<') {
        let literal = [("!--", "-->"), ("![CDATA[", "]]>"), ("?", "?>")]
            .into_iter()
            .find_map(|(prefix, end)| markup.strip_prefix(prefix).map(|body| (body, end)));
        if let Some((body, end)) = literal {
            let Some((_, rest)) = body.split_once(end) else {
                break;
            };
            xml = rest;
            continue;
        }
        let declaration = markup.starts_with('!');
        let closing = markup.starts_with('/');
        if !declaration && !closing && depth >= max_depth {
            return Err(PdfError::LimitExceeded(
                "SVG XML nesting depth exceeded limit".to_owned(),
            ));
        }
        let Some(end) = xml_markup_end(markup, declaration) else {
            break;
        };
        if closing {
            depth = depth.saturating_sub(1);
        } else if !declaration && !markup[..end].ends_with('/') {
            depth += 1;
        }
        xml = &markup[end + 1..];
    }
    Ok(())
}

fn xml_markup_end(markup: &str, declaration: bool) -> Option<usize> {
    let mut quote = None;
    let mut subset_depth = 0usize;
    let bytes = markup.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let byte = bytes[i];
        if let Some(end) = quote {
            if end == byte {
                quote = None;
            }
        } else if declaration && bytes[i..].starts_with(b"<!--") {
            let (_, rest) = markup[i + 4..].split_once("-->")?;
            i = markup.len() - rest.len();
            continue;
        } else if declaration && bytes[i..].starts_with(b"<?") {
            let (_, rest) = markup[i + 2..].split_once("?>")?;
            i = markup.len() - rest.len();
            continue;
        } else {
            match byte {
                b'\'' | b'"' => quote = Some(byte),
                b'[' if declaration => subset_depth += 1,
                b']' if declaration => subset_depth = subset_depth.saturating_sub(1),
                b'>' if subset_depth == 0 => return Some(i),
                _ => {}
            }
        }
        i += 1;
    }
    None
}

fn walk_svg_node(
    node: Node<'_, '_>,
    inherited: SvgPaintState,
    commands: &mut Vec<SvgDrawCmd>,
    remaining: &mut usize,
) -> Result<()> {
    if !node.is_element() {
        return Ok(());
    }

    let tag = node.tag_name().name().to_ascii_lowercase();
    if matches!(
        tag.as_str(),
        "script" | "foreignobject" | "defs" | "title" | "desc" | "metadata" | "filter" | "animate"
    ) {
        return Ok(());
    }

    let state = apply_paint_attrs(node, inherited);
    if !pdf_operands(state.transform.0) || !pdf_operands([state.stroke_width]) {
        return Err(invalid_operands());
    }

    match tag.as_str() {
        "svg" | "g" | "a" => {
            for child in node.children() {
                walk_svg_node(child, state, commands, remaining)?;
            }
        }
        "rect" => {
            let x = attr_f64(node, "x").unwrap_or(0.0);
            let y = attr_f64(node, "y").unwrap_or(0.0);
            let w = attr_f64(node, "width").unwrap_or(0.0);
            let h = attr_f64(node, "height").unwrap_or(0.0);
            if w > 0.0 && h > 0.0 {
                let ops = vec![
                    PathOp::MoveTo(x, y),
                    PathOp::LineTo(x + w, y),
                    PathOp::LineTo(x + w, y + h),
                    PathOp::LineTo(x, y + h),
                    PathOp::Close,
                ];
                push_shape(state, ops, commands, remaining)?;
            }
        }
        "circle" => {
            let cx = attr_f64(node, "cx").unwrap_or(0.0);
            let cy = attr_f64(node, "cy").unwrap_or(0.0);
            let r = attr_f64(node, "r").unwrap_or(0.0);
            if r > 0.0 {
                push_shape(state, ellipse_ops(cx, cy, r, r), commands, remaining)?;
            }
        }
        "ellipse" => {
            let cx = attr_f64(node, "cx").unwrap_or(0.0);
            let cy = attr_f64(node, "cy").unwrap_or(0.0);
            let rx = attr_f64(node, "rx").unwrap_or(0.0);
            let ry = attr_f64(node, "ry").unwrap_or(0.0);
            if rx > 0.0 && ry > 0.0 {
                push_shape(state, ellipse_ops(cx, cy, rx, ry), commands, remaining)?;
            }
        }
        "line" => {
            let x1 = attr_f64(node, "x1").unwrap_or(0.0);
            let y1 = attr_f64(node, "y1").unwrap_or(0.0);
            let x2 = attr_f64(node, "x2").unwrap_or(0.0);
            let y2 = attr_f64(node, "y2").unwrap_or(0.0);
            let mut line_state = state;
            line_state.fill = None;
            push_shape(
                line_state,
                vec![PathOp::MoveTo(x1, y1), PathOp::LineTo(x2, y2)],
                commands,
                remaining,
            )?;
        }
        "polyline" | "polygon" => {
            if let Some(pts_str) = node.attribute("points") {
                let nums = parse_number_list(pts_str, remaining.saturating_mul(2).saturating_add(2));
                if nums.len() / 2 > *remaining {
                    return Err(path_limit());
                }
                if nums.len() >= 4 {
                    let mut ops = Vec::new();
                    ops.push(PathOp::MoveTo(nums[0], nums[1]));
                    for &[x, y] in nums[2..].as_chunks::<2>().0 {
                        ops.push(PathOp::LineTo(x, y));
                    }
                    if tag == "polygon" {
                        ops.push(PathOp::Close);
                    }
                    push_shape(state, ops, commands, remaining)?;
                }
            }
        }
        "path" => {
            if let Some(d) = node.attribute("d") {
                let ops = parse_svg_path(d, *remaining)?;
                if !ops.is_empty() {
                    push_shape(state, ops, commands, remaining)?;
                }
            }
        }
        _ => {}
    }

    Ok(())
}

fn path_limit() -> PdfError {
    PdfError::LimitExceeded("SVG path operation count exceeded limit".to_owned())
}

fn push_shape(
    state: SvgPaintState,
    ops: Vec<PathOp>,
    commands: &mut Vec<SvgDrawCmd>,
    remaining: &mut usize,
) -> Result<()> {
    *remaining = remaining.checked_sub(ops.len()).ok_or_else(path_limit)?;
    if !ops.iter().all(|op| match *op {
        PathOp::MoveTo(x, y) | PathOp::LineTo(x, y) => pdf_operands([x, y]),
        PathOp::CubicTo(x1, y1, x2, y2, x, y) => pdf_operands([x1, y1, x2, y2, x, y]),
        PathOp::Close => true,
    }) {
        return Err(invalid_operands());
    }
    if state.fill.is_some() || (state.stroke.is_some() && state.stroke_width > 0.0) {
        commands.push(SvgDrawCmd {
            transform: state.transform,
            ops,
            fill: state.fill,
            stroke: state.stroke,
            stroke_width: state.stroke_width,
        });
    }
    Ok(())
}

fn ellipse_ops(cx: f64, cy: f64, rx: f64, ry: f64) -> Vec<PathOp> {
    // Standard 4-segment cubic Bezier approximation for a circle/ellipse: k = 4*(sqrt(2)-1)/3
    const K: f64 = 0.552_284_749_830_793_6;
    let kx = rx * K;
    let ky = ry * K;
    vec![
        PathOp::MoveTo(cx + rx, cy),
        PathOp::CubicTo(cx + rx, cy + ky, cx + kx, cy + ry, cx, cy + ry),
        PathOp::CubicTo(cx - kx, cy + ry, cx - rx, cy + ky, cx - rx, cy),
        PathOp::CubicTo(cx - rx, cy - ky, cx - kx, cy - ry, cx, cy - ry),
        PathOp::CubicTo(cx + kx, cy - ry, cx + rx, cy - ky, cx + rx, cy),
        PathOp::Close,
    ]
}

fn apply_paint_attrs(node: Node<'_, '_>, mut state: SvgPaintState) -> SvgPaintState {
    if let Some(t) = node.attribute("transform") {
        let local = parse_transform(t);
        state.transform = state.transform.multiply(local);
    }
    if let Some(fill) = node.attribute("fill") {
        apply_paint_prop("fill", fill, &mut state);
    }
    if let Some(stroke) = node.attribute("stroke") {
        apply_paint_prop("stroke", stroke, &mut state);
    }
    if let Some(sw) = node.attribute("stroke-width") {
        apply_paint_prop("stroke-width", sw, &mut state);
    }
    if let Some(style) = node.attribute("style") {
        for decl in style.split(';') {
            if let Some((k, v)) = decl.split_once(':') {
                apply_paint_prop(k.trim(), v.trim(), &mut state);
            }
        }
    }
    state
}

fn apply_paint_prop(prop: &str, value: &str, state: &mut SvgPaintState) {
    match prop.to_ascii_lowercase().as_str() {
        "fill" => {
            if value.eq_ignore_ascii_case("none") {
                state.fill = None;
            } else if let Some(c) = parse_color(value) {
                state.fill = Some(c);
            }
        }
        "stroke" => {
            if value.eq_ignore_ascii_case("none") {
                state.stroke = None;
            } else if let Some(c) = parse_color(value) {
                state.stroke = Some(c);
            }
        }
        "stroke-width" => {
            let trimmed = value.trim().trim_end_matches("px").trim_end_matches("pt");
            if let Ok(v) = trimmed.parse::<f64>()
                && v.is_finite()
                && v >= 0.0
            {
                state.stroke_width = v;
            }
        }
        _ => {}
    }
}

fn attr_f64(node: Node<'_, '_>, name: &str) -> Option<f64> {
    let val = node.attribute(name)?;
    val.trim()
        .trim_end_matches("px")
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite())
}

fn parse_view_box(s: &str) -> Result<[f64; 4]> {
    let invalid = || PdfError::LimitExceeded("invalid SVG viewBox dimensions".to_owned());
    let mut i = 0;
    let mut values = [0.0; 4];
    for value in &mut values {
        *value = next_num(s, &mut i).ok_or_else(invalid)?;
    }
    if !s[i..].trim().is_empty() {
        return Err(invalid());
    }
    Ok(values)
}

fn parse_svg_length(s: &str, px_to_pt: f64) -> Option<f64> {
    let t = s.trim();
    if let Some(n) = t.strip_suffix("pt") {
        n.trim().parse::<f64>().ok()
    } else if let Some(n) = t.strip_suffix("px") {
        n.trim().parse::<f64>().ok().map(|v| v * px_to_pt)
    } else if let Some(n) = t.strip_suffix("in") {
        n.trim().parse::<f64>().ok().map(|v| v * 72.0)
    } else if let Some(n) = t.strip_suffix("cm") {
        n.trim().parse::<f64>().ok().map(|v| v * 72.0 / 2.54)
    } else if let Some(n) = t.strip_suffix("mm") {
        n.trim().parse::<f64>().ok().map(|v| v * 72.0 / 25.4)
    } else {
        t.parse::<f64>().ok().map(|v| v * px_to_pt)
    }
}

fn parse_transform(input: &str) -> Transform2D {
    let mut acc = Transform2D::identity();
    let mut rest = input;
    while let Some(open) = rest.find('(') {
        let name = rest[..open].trim().to_ascii_lowercase();
        let after_open = &rest[open + 1..];
        let Some(close) = after_open.find(')') else {
            break;
        };
        let args = parse_number_list(&after_open[..close], 7);
        let next = match name.as_str() {
            "translate" if !args.is_empty() => {
                let tx = args[0];
                let ty = args.get(1).copied().unwrap_or(0.0);
                Transform2D([1.0, 0.0, 0.0, 1.0, tx, ty])
            }
            "scale" if !args.is_empty() => {
                let sx = args[0];
                let sy = args.get(1).copied().unwrap_or(sx);
                Transform2D([sx, 0.0, 0.0, sy, 0.0, 0.0])
            }
            "rotate" if !args.is_empty() => {
                let rad = args[0].to_radians();
                let (sin, cos) = rad.sin_cos();
                let rot = Transform2D([cos, sin, -sin, cos, 0.0, 0.0]);
                if args.len() >= 3 {
                    let cx = args[1];
                    let cy = args[2];
                    Transform2D([1.0, 0.0, 0.0, 1.0, cx, cy])
                        .multiply(rot)
                        .multiply(Transform2D([1.0, 0.0, 0.0, 1.0, -cx, -cy]))
                } else {
                    rot
                }
            }
            "matrix" if args.len() >= 6 => {
                Transform2D([args[0], args[1], args[2], args[3], args[4], args[5]])
            }
            _ => Transform2D::identity(),
        };
        acc = acc.multiply(next);
        rest = &after_open[close + 1..];
    }
    acc
}

fn parse_number_list(s: &str, max_numbers: usize) -> Vec<f64> {
    let mut out = Vec::new();
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() && out.len() < max_numbers {
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b',') {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let start = i;
        if bytes[i] == b'+' || bytes[i] == b'-' {
            i += 1;
        }
        let mut saw_dot = false;
        while i < bytes.len() {
            let b = bytes[i];
            if b.is_ascii_digit() {
                i += 1;
            } else if b == b'.' && !saw_dot {
                saw_dot = true;
                i += 1;
            } else if (b == b'e' || b == b'E') && i > start {
                i += 1;
                if i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') {
                    i += 1;
                }
            } else {
                break;
            }
        }
        if i == start {
            i += 1;
            continue;
        }
        if let Ok(v) = s[start..i].parse::<f64>()
            && v.is_finite()
        {
            out.push(v);
        }
    }
    out
}

fn parse_svg_path(d: &str, max_ops: usize) -> Result<Vec<PathOp>> {
    let mut ops = Vec::new();
    let mut emit = |op| {
        if ops.len() >= max_ops {
            return Err(path_limit());
        }
        ops.push(op);
        Ok(())
    };
    let bytes = d.as_bytes();
    let mut i = 0;
    let mut cx = 0.0_f64;
    let mut cy = 0.0_f64;
    let mut sx = 0.0_f64;
    let mut sy = 0.0_f64;
    let mut last_ctrl: Option<(f64, f64)> = None;
    let mut cmd = b'M';

    while i < bytes.len() {
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b',') {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let start = i;
        if bytes[i].is_ascii_alphabetic() {
            cmd = bytes[i];
            i += 1;
        }

        match cmd {
            b'Z' | b'z' => {
                if i == start {
                    break;
                }
                emit(PathOp::Close)?;
                cx = sx;
                cy = sy;
                last_ctrl = None;
            }
            b'M' | b'm' => {
                if let (Some(x), Some(y)) = (next_num(d, &mut i), next_num(d, &mut i)) {
                    let (nx, ny) = if cmd == b'm' { (cx + x, cy + y) } else { (x, y) };
                    emit(PathOp::MoveTo(nx, ny))?;
                    cx = nx;
                    cy = ny;
                    sx = nx;
                    sy = ny;
                    last_ctrl = None;
                    cmd = if cmd == b'm' { b'l' } else { b'L' };
                } else {
                    break;
                }
            }
            b'L' | b'l' => {
                if let (Some(x), Some(y)) = (next_num(d, &mut i), next_num(d, &mut i)) {
                    let (nx, ny) = if cmd == b'l' { (cx + x, cy + y) } else { (x, y) };
                    emit(PathOp::LineTo(nx, ny))?;
                    cx = nx;
                    cy = ny;
                    last_ctrl = None;
                } else {
                    break;
                }
            }
            b'H' | b'h' => {
                if let Some(x) = next_num(d, &mut i) {
                    let nx = if cmd == b'h' { cx + x } else { x };
                    emit(PathOp::LineTo(nx, cy))?;
                    cx = nx;
                    last_ctrl = None;
                } else {
                    break;
                }
            }
            b'V' | b'v' => {
                if let Some(y) = next_num(d, &mut i) {
                    let ny = if cmd == b'v' { cy + y } else { y };
                    emit(PathOp::LineTo(cx, ny))?;
                    cy = ny;
                    last_ctrl = None;
                } else {
                    break;
                }
            }
            b'C' | b'c' => {
                if let (Some(x1), Some(y1), Some(x2), Some(y2), Some(x), Some(y)) = (
                    next_num(d, &mut i),
                    next_num(d, &mut i),
                    next_num(d, &mut i),
                    next_num(d, &mut i),
                    next_num(d, &mut i),
                    next_num(d, &mut i),
                ) {
                    let (ax1, ay1, ax2, ay2, ax, ay) = if cmd == b'c' {
                        (cx + x1, cy + y1, cx + x2, cy + y2, cx + x, cy + y)
                    } else {
                        (x1, y1, x2, y2, x, y)
                    };
                    emit(PathOp::CubicTo(ax1, ay1, ax2, ay2, ax, ay))?;
                    last_ctrl = Some((ax2, ay2));
                    cx = ax;
                    cy = ay;
                } else {
                    break;
                }
            }
            b'S' | b's' => {
                if let (Some(x2), Some(y2), Some(x), Some(y)) = (
                    next_num(d, &mut i),
                    next_num(d, &mut i),
                    next_num(d, &mut i),
                    next_num(d, &mut i),
                ) {
                    let (ax1, ay1) = match last_ctrl {
                        Some((lx, ly)) => (2.0 * cx - lx, 2.0 * cy - ly),
                        None => (cx, cy),
                    };
                    let (ax2, ay2, ax, ay) = if cmd == b's' {
                        (cx + x2, cy + y2, cx + x, cy + y)
                    } else {
                        (x2, y2, x, y)
                    };
                    emit(PathOp::CubicTo(ax1, ay1, ax2, ay2, ax, ay))?;
                    last_ctrl = Some((ax2, ay2));
                    cx = ax;
                    cy = ay;
                } else {
                    break;
                }
            }
            b'Q' | b'q' => {
                if let (Some(x1), Some(y1), Some(x), Some(y)) = (
                    next_num(d, &mut i),
                    next_num(d, &mut i),
                    next_num(d, &mut i),
                    next_num(d, &mut i),
                ) {
                    let (qx, qy, ax, ay) = if cmd == b'q' {
                        (cx + x1, cy + y1, cx + x, cy + y)
                    } else {
                        (x1, y1, x, y)
                    };
                    // Elevate quadratic Bezier to cubic
                    let c1x = cx + (2.0 / 3.0) * (qx - cx);
                    let c1y = cy + (2.0 / 3.0) * (qy - cy);
                    let c2x = ax + (2.0 / 3.0) * (qx - ax);
                    let c2y = ay + (2.0 / 3.0) * (qy - ay);
                    emit(PathOp::CubicTo(c1x, c1y, c2x, c2y, ax, ay))?;
                    last_ctrl = Some((qx, qy));
                    cx = ax;
                    cy = ay;
                } else {
                    break;
                }
            }
            b'T' | b't' => {
                if let (Some(x), Some(y)) = (next_num(d, &mut i), next_num(d, &mut i)) {
                    let (qx, qy) = match last_ctrl {
                        Some((lx, ly)) => (2.0 * cx - lx, 2.0 * cy - ly),
                        None => (cx, cy),
                    };
                    let (ax, ay) = if cmd == b't' { (cx + x, cy + y) } else { (x, y) };
                    let c1x = cx + (2.0 / 3.0) * (qx - cx);
                    let c1y = cy + (2.0 / 3.0) * (qy - cy);
                    let c2x = ax + (2.0 / 3.0) * (qx - ax);
                    let c2y = ay + (2.0 / 3.0) * (qy - ay);
                    emit(PathOp::CubicTo(c1x, c1y, c2x, c2y, ax, ay))?;
                    last_ctrl = Some((qx, qy));
                    cx = ax;
                    cy = ay;
                } else {
                    break;
                }
            }
            b'A' | b'a' => {
                // Skip rx, ry, rotation, large-arc, sweep and line to endpoint as safe fallback
                if let (Some(_), Some(_), Some(_), Some(_), Some(_), Some(x), Some(y)) = (
                    next_num(d, &mut i),
                    next_num(d, &mut i),
                    next_num(d, &mut i),
                    next_num(d, &mut i),
                    next_num(d, &mut i),
                    next_num(d, &mut i),
                    next_num(d, &mut i),
                ) {
                    let (ax, ay) = if cmd == b'a' { (cx + x, cy + y) } else { (x, y) };
                    emit(PathOp::LineTo(ax, ay))?;
                    cx = ax;
                    cy = ay;
                    last_ctrl = None;
                } else {
                    break;
                }
            }
            _ => break,
        }
        if i <= start {
            break;
        }
    }
    Ok(ops)
}

fn next_num(s: &str, i: &mut usize) -> Option<f64> {
    let bytes = s.as_bytes();
    while *i < bytes.len() && (bytes[*i].is_ascii_whitespace() || bytes[*i] == b',') {
        *i += 1;
    }
    if *i >= bytes.len() {
        return None;
    }
    let start = *i;
    if bytes[*i] == b'+' || bytes[*i] == b'-' {
        *i += 1;
    }
    let mut saw_dot = false;
    let mut saw_digit = false;
    while *i < bytes.len() {
        let b = bytes[*i];
        if b.is_ascii_digit() {
            saw_digit = true;
            *i += 1;
        } else if b == b'.' && !saw_dot {
            saw_dot = true;
            *i += 1;
        } else if (b == b'e' || b == b'E') && saw_digit {
            *i += 1;
            if *i < bytes.len() && (bytes[*i] == b'+' || bytes[*i] == b'-') {
                *i += 1;
            }
        } else {
            break;
        }
    }
    if !saw_digit {
        *i = start;
        return None;
    }
    s[start..*i].parse::<f64>().ok().filter(|v| v.is_finite())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limit_xml_namespace_declarations() {
        let declarations = (0..256)
            .map(|i| format!(" xmlns:p{i}='urn:{i}'"))
            .collect::<String>();
        let parse = |extra: &str| {
            parse_svg(
                format!("<svg width='1' height='1'{declarations}{extra}/>").as_bytes(),
                96.0,
                &ResourceLimits::default(),
            )
        };
        assert!(parse("").is_ok());
        assert!(matches!(parse(" xmlns:q='q'"), Err(PdfError::LimitExceeded(_))));
    }

    #[test]
    fn xml_depth_preflight_skips_doctype_markup() -> Result<()> {
        let xml = r#"<!DOCTYPE svg [
            <!ENTITY sample "<fake><deep>">
            <!-- ]> <ignored> -->
            <?hint ]> <also-ignored> ?>
        ]><svg><g/></svg>"#;
        check_xml_depth(xml, 2)?;
        assert!(matches!(check_xml_depth(xml, 1), Err(PdfError::LimitExceeded(_))));
        Ok(())
    }
}
