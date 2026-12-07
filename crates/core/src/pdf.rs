//! ISO 32000-1 (PDF 1.7) document serialization using `pdf-writer`.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Write};
use std::sync::Arc;

use flate2::Compression;
use flate2::write::ZlibEncoder;
use pdf_writer::types::{ActionType, AnnotationType, CidFontType, FontFlags, SystemInfo};
use pdf_writer::{Buf, Content, Filter, Name, Pdf, Rect, Ref, Str, TextStr};

use crate::error::{Diagnostic, DiagnosticKind, PdfError, Result};
use crate::fonts::{Base14Font, EmbeddedFont, FontId};
use crate::images::{DecodedImage, ImagePixelData};
use crate::layout::{LaidOutDocument, LinkTarget, OutlineEntry, PaintOp};
use crate::options::{DocumentInfo, OutputOptions};
use crate::svg::{PathOp, pdf_operands};

const DEFAULT_PRODUCER: &str = "laravel-rust-pdf";

/// Serializes a laid-out document into ISO 32000-1 PDF 1.7 bytes.
pub(crate) fn write_pdf(
    doc: &mut LaidOutDocument,
    info: &DocumentInfo,
    enable_outline: bool,
    output_options: OutputOptions,
    max_bytes: usize,
) -> Result<Vec<u8>> {
    let mut pdf = Pdf::new();
    pdf.set_version(1, 7);

    let mut next_id: i32 = 1;
    let mut alloc = || {
        let r = Ref::new(next_id);
        next_id += 1;
        r
    };

    let catalog_id = alloc();
    let pages_id = alloc();
    let info_id = alloc();

    // Allocate refs for pages and their content streams
    let page_count = doc.pages.len();
    let page_ids: Vec<Ref> = (0..page_count).map(|_| alloc()).collect();
    let content_ids: Vec<Ref> = (0..page_count).map(|_| alloc()).collect();

    // Pre-encode all page content streams so `doc.fonts` records all used glyphs and Base 14 fonts
    let mut encoded_streams: Vec<Buf> = Vec::with_capacity(page_count);
    let mut unencoded_budget = max_bytes;
    let mut page_images = Vec::with_capacity(page_count);
    for page in &doc.pages {
        let mut used_images = BTreeSet::new();
        let mut content = Content::new();
        let mb = page.style.media_box;
        for op in page.ops.iter().flat_map(|op| match op {
            PaintOp::Group(ops) => ops.as_slice(),
            _ => std::slice::from_ref(op),
        }) {
            match op {
                PaintOp::Group(_) => {}
                PaintOp::Clip([x, y, w, h]) => {
                    content
                        .save_state()
                        .rect((mb.x1 + x) as f32, (mb.y2 - (y + h)) as f32, *w as f32, *h as f32)
                        .clip_nonzero()
                        .end_path();
                }
                PaintOp::EndClip => {
                    content.restore_state();
                }
                PaintOp::Rect(r) => {
                    let [cr, cg, cb] = r.color.rgb_f32();
                    let px = (mb.x1 + r.x) as f32;
                    let py = (mb.y2 - (r.y + r.h)) as f32;
                    content
                        .save_state()
                        .set_fill_rgb(cr, cg, cb)
                        .rect(px, py, r.w as f32, r.h as f32)
                        .fill_nonzero()
                        .restore_state();
                }
                PaintOp::Line(l) => {
                    let [cr, cg, cb] = l.color.rgb_f32();
                    let x1 = (mb.x1 + l.x1) as f32;
                    let y1 = (mb.y2 - l.y1) as f32;
                    let x2 = (mb.x1 + l.x2) as f32;
                    let y2 = (mb.y2 - l.y2) as f32;
                    content
                        .save_state()
                        .set_stroke_rgb(cr, cg, cb)
                        .set_line_width(l.width as f32)
                        .move_to(x1, y1)
                        .line_to(x2, y2)
                        .stroke()
                        .restore_state();
                }
                PaintOp::Image(img) => {
                    used_images.insert(img.image_index);
                    let px = (mb.x1 + img.x) as f32;
                    let py = (mb.y2 - (img.y + img.h)) as f32;
                    let name = format!("Im{}", img.image_index + 1);
                    content
                        .save_state()
                        .transform([img.w as f32, 0.0, 0.0, img.h as f32, px, py])
                        .x_object(Name(name.as_bytes()))
                        .restore_state();
                }
                PaintOp::Svg(svg_op) => {
                    let vb = svg_op.svg.view_box;
                    let sx = svg_op.w / vb[2].max(1e-6);
                    let sy = svg_op.h / vb[3].max(1e-6);
                    // Map SVG (vx, vy) to PDF (mb.x1 + svg_op.x + (vx - vb[0]) * sx, mb.y2 - (svg_op.y + (vy - vb[1]) * sy))
                    let tx = mb.x1 + svg_op.x - vb[0] * sx;
                    let ty = mb.y2 - svg_op.y + vb[1] * sy;
                    let matrix = [sx, 0.0, 0.0, -sy, tx, ty];
                    let tile = [
                        mb.x1 + svg_op.x,
                        mb.y2 - (svg_op.y + svg_op.h),
                        svg_op.w,
                        svg_op.h,
                    ];
                    if !pdf_operands(matrix) || (svg_op.clip_to_tile && !pdf_operands(tile)) {
                        doc.diagnostics.push(Diagnostic::new(
                            DiagnosticKind::Resource,
                            "SVG placement exceeds PDF numeric range".to_owned(),
                        ));
                        continue;
                    }
                    content.save_state();
                    if svg_op.clip_to_tile {
                        let [x, y, w, h] = tile.map(|v| v as f32);
                        content.rect(x, y, w, h).clip_nonzero().end_path();
                    }
                    content.transform(matrix.map(|v| v as f32));
                    for cmd in &svg_op.svg.commands {
                        content.save_state();
                        let t = cmd.transform.0;
                        content.transform([
                            t[0] as f32,
                            t[1] as f32,
                            t[2] as f32,
                            t[3] as f32,
                            t[4] as f32,
                            t[5] as f32,
                        ]);
                        if let Some(fill) = cmd.fill {
                            let [cr, cg, cb] = fill.rgb_f32();
                            content.set_fill_rgb(cr, cg, cb);
                        }
                        if let Some(stroke) = cmd.stroke {
                            let [cr, cg, cb] = stroke.rgb_f32();
                            content.set_stroke_rgb(cr, cg, cb);
                            content.set_line_width(cmd.stroke_width as f32);
                        }
                        for pop in &cmd.ops {
                            match *pop {
                                PathOp::MoveTo(x, y) => {
                                    content.move_to(x as f32, y as f32);
                                }
                                PathOp::LineTo(x, y) => {
                                    content.line_to(x as f32, y as f32);
                                }
                                PathOp::CubicTo(x1, y1, x2, y2, x, y) => {
                                    content.cubic_to(
                                        x1 as f32, y1 as f32, x2 as f32, y2 as f32, x as f32, y as f32,
                                    );
                                }
                                PathOp::Close => {
                                    content.close_path();
                                }
                            }
                            check_bytes(content.len(), unencoded_budget)?;
                        }
                        match (cmd.fill.is_some(), cmd.stroke.is_some() && cmd.stroke_width > 0.0) {
                            (true, true) => {
                                content.fill_nonzero_and_stroke();
                            }
                            (true, false) => {
                                content.fill_nonzero();
                            }
                            (false, true) => {
                                content.stroke();
                            }
                            (false, false) => {
                                content.end_path();
                            }
                        }
                        content.restore_state();
                    }
                    content.restore_state();
                }
                PaintOp::Text(t) => {
                    let encoded = doc.fonts.encode_for_pdf(t.font, &t.text, &mut doc.diagnostics);
                    if encoded.is_empty() {
                        continue;
                    }
                    let [cr, cg, cb] = t.color.rgb_f32();
                    let px = (mb.x1 + t.x) as f32;
                    let py = (mb.y2 - t.baseline_y) as f32;
                    let font_key = match t.font {
                        FontId::Base14(b) => b.resource_key().to_owned(),
                        FontId::TrueType(idx) => EmbeddedFont::resource_key(idx),
                    };

                    content
                        .save_state()
                        .set_fill_rgb(cr, cg, cb)
                        .begin_text()
                        .set_font(Name(font_key.as_bytes()), t.font_size as f32)
                        .next_line(px, py)
                        .show(Str(&encoded))
                        .end_text()
                        .restore_state();

                    let line_w = (t.font_size * 0.06).max(0.5) as f32;
                    if t.underline {
                        let uy = py - (t.font_size * 0.14) as f32;
                        content
                            .save_state()
                            .set_stroke_rgb(cr, cg, cb)
                            .set_line_width(line_w)
                            .move_to(px, uy)
                            .line_to(px + t.width as f32, uy)
                            .stroke()
                            .restore_state();
                    }
                    if t.line_through {
                        let sy = py + (t.font_size * 0.30) as f32;
                        content
                            .save_state()
                            .set_stroke_rgb(cr, cg, cb)
                            .set_line_width(line_w)
                            .move_to(px, sy)
                            .line_to(px + t.width as f32, sy)
                            .stroke()
                            .restore_state();
                    }
                }
            }
            check_bytes(content.len(), unencoded_budget)?;
        }
        let stream = content.finish();
        check_bytes(stream.len(), unencoded_budget)?;
        unencoded_budget -= stream.len();
        page_images.push(used_images);
        encoded_streams.push(stream);
    }

    // Allocate font refs
    let mut base14_refs: BTreeMap<Base14Font, Ref> = BTreeMap::new();
    for &b in &doc.fonts.used_base14 {
        base14_refs.insert(b, alloc());
    }

    let mut tt_refs: Vec<Option<TrueTypeRefs>> = Vec::with_capacity(doc.fonts.embedded.len());
    for font in &doc.fonts.embedded {
        if font.used_glyphs.is_empty() {
            tt_refs.push(None);
        } else {
            tt_refs.push(Some(TrueTypeRefs {
                type0: alloc(),
                cid: alloc(),
                descriptor: alloc(),
                font_file2: alloc(),
                to_unicode: alloc(),
            }));
        }
    }

    // Allocate image XObject refs (+ optional SMask ref)
    let mut image_refs = BTreeMap::new();
    for index in page_images.iter().flatten().copied() {
        image_refs.entry(index).or_insert_with(|| {
            let img_ref = alloc();
            let smask_ref = match &doc.images[index].data {
                ImagePixelData::Rgb { alpha: Some(_), .. } => Some(alloc()),
                _ => None,
            };
            (img_ref, smask_ref)
        });
    }

    // Allocate link annotation refs per page
    let mut page_annot_refs: Vec<Vec<(Ref, Rect, ResolvedAnnotTarget)>> = Vec::with_capacity(page_count);
    for page in &doc.pages {
        let mb = page.style.media_box;
        let mut refs = Vec::new();
        for link in &page.links {
            let rect = Rect::new(
                (mb.x1 + link.x) as f32,
                (mb.y2 - (link.y + link.h)) as f32,
                (mb.x1 + link.x + link.w) as f32,
                (mb.y2 - link.y) as f32,
            );
            match &link.target {
                LinkTarget::ExternalUri(uri) => {
                    refs.push((alloc(), rect, ResolvedAnnotTarget::Uri(uri.clone())));
                }
                LinkTarget::InternalAnchor(anchor) => {
                    if let Some(&(target_page, target_y)) = doc.anchors.get(anchor[1..].trim())
                        && target_page < page_count
                    {
                        let target_mb = doc.pages[target_page].style.media_box;
                        let pdf_y = (target_mb.y2 - target_y) as f32;
                        refs.push((
                            alloc(),
                            rect,
                            ResolvedAnnotTarget::Dest {
                                page_ref: page_ids[target_page],
                                left: target_mb.x1 as f32,
                                top: pdf_y,
                            },
                        ));
                    }
                }
            }
        }
        page_annot_refs.push(refs);
    }

    // Allocate outline refs if enabled and headings exist
    let outline_root_id = if enable_outline && !doc.outlines.is_empty() {
        Some(alloc())
    } else {
        None
    };

    // Write Catalog
    {
        let mut catalog = pdf.catalog(catalog_id);
        catalog.pages(pages_id);
        if let Some(oid) = outline_root_id {
            catalog.outlines(oid);
        }
    }

    // Write Pages tree
    {
        let mut pages = pdf.pages(pages_id);
        pages.kids(page_ids.iter().copied());
        pages.count(page_count as i32);
    }

    // Write Info dictionary
    write_info_dict(&mut pdf, info_id, info);
    check_bytes(pdf.len(), max_bytes)?;

    // Write Pages, Content streams, and Annotations
    for page_idx in 0..page_count {
        let mb = doc.pages[page_idx].style.media_box;
        {
            let mut page = pdf.page(page_ids[page_idx]);
            page.parent(pages_id);
            page.media_box(Rect::new(mb.x1 as f32, mb.y1 as f32, mb.x2 as f32, mb.y2 as f32));
            page.contents(content_ids[page_idx]);

            if !page_annot_refs[page_idx].is_empty() {
                page.annotations(page_annot_refs[page_idx].iter().map(|(r, _, _)| *r));
            }

            let mut resources = page.resources();
            if !base14_refs.is_empty() || tt_refs.iter().any(Option::is_some) {
                let mut fonts_dict = resources.fonts();
                for (&b, &r) in &base14_refs {
                    fonts_dict.pair(Name(b.resource_key().as_bytes()), r);
                }
                for (idx, opt) in tt_refs.iter().enumerate() {
                    if let Some(refs) = opt {
                        let key = EmbeddedFont::resource_key(idx);
                        fonts_dict.pair(Name(key.as_bytes()), refs.type0);
                    }
                }
            }
            if !page_images[page_idx].is_empty() {
                let mut xobjs = resources.x_objects();
                for &idx in &page_images[page_idx] {
                    let key = format!("Im{}", idx + 1);
                    xobjs.pair(Name(key.as_bytes()), image_refs[&idx].0);
                }
            }
        }

        // Write page content stream (compressed or uncompressed)
        let stream_budget = remaining_bytes(&pdf, max_bytes)?;
        if output_options.compress {
            let compressed = zlib_compress(&encoded_streams[page_idx], stream_budget)?;
            pdf.stream(content_ids[page_idx], &compressed)
                .filter(Filter::FlateDecode);
        } else {
            check_bytes(encoded_streams[page_idx].len(), stream_budget)?;
            pdf.stream(content_ids[page_idx], &encoded_streams[page_idx]);
        }

        check_bytes(pdf.len(), max_bytes)?;

        // Write link annotations
        for (annot_ref, rect, target) in &page_annot_refs[page_idx] {
            let mut annot = pdf.annotation(*annot_ref);
            annot.subtype(AnnotationType::Link);
            annot.rect(*rect);
            annot.border(0.0, 0.0, 0.0, None);
            match target {
                ResolvedAnnotTarget::Uri(uri) => {
                    annot
                        .action()
                        .action_type(ActionType::Uri)
                        .uri(Str(uri.as_bytes()));
                }
                ResolvedAnnotTarget::Dest { page_ref, left, top } => {
                    annot
                        .action()
                        .action_type(ActionType::GoTo)
                        .destination()
                        .page(*page_ref)
                        .xyz(*left, *top, None);
                }
            }
            drop(annot);
            check_bytes(pdf.len(), max_bytes)?;
        }
    }

    // Write Base 14 Type 1 fonts
    for (&b, &font_ref) in &base14_refs {
        pdf.type1_font(font_ref)
            .base_font(Name(b.pdf_name().as_bytes()))
            .encoding_predefined(Name(b"WinAnsiEncoding"));
    }

    // Write embedded TrueType Type0 / CIDFontType2 fonts + ToUnicode CMaps
    for (idx, opt) in tt_refs.iter().enumerate() {
        let Some(refs) = opt.as_ref() else {
            continue;
        };
        write_embedded_truetype(&mut pdf, &doc.fonts.embedded[idx], refs, max_bytes)?;
    }

    // Write Image XObjects
    for (idx, (img_ref, smask_ref)) in image_refs {
        write_image_xobject(&mut pdf, &doc.images[idx], img_ref, smask_ref, max_bytes)?;
    }

    // Write Outline tree if enabled
    if let Some(root_ref) = outline_root_id {
        write_outlines(
            &mut pdf,
            root_ref,
            &doc.outlines,
            &page_ids,
            &doc.pages,
            &mut alloc,
            max_bytes,
        )?;
    }

    check_bytes(pdf.len(), max_bytes)?;
    let bytes = pdf.finish();
    check_bytes(bytes.len(), max_bytes)?;
    Ok(bytes)
}

enum ResolvedAnnotTarget {
    Uri(Arc<str>),
    Dest { page_ref: Ref, left: f32, top: f32 },
}

fn write_info_dict(pdf: &mut Pdf, info_id: Ref, info: &DocumentInfo) {
    let mut dict = pdf.document_info(info_id);
    if let Some(ref title) = info.title {
        dict.title(TextStr(title));
    }
    if let Some(ref author) = info.author {
        dict.author(TextStr(author));
    }
    if let Some(ref subject) = info.subject {
        dict.subject(TextStr(subject));
    }
    if let Some(ref keywords) = info.keywords {
        dict.keywords(TextStr(keywords));
    }
    if let Some(ref creator) = info.creator {
        dict.creator(TextStr(creator));
    }
    let producer = info.producer.as_deref().unwrap_or(DEFAULT_PRODUCER);
    dict.producer(TextStr(producer));
}

struct TrueTypeRefs {
    type0: Ref,
    cid: Ref,
    descriptor: Ref,
    font_file2: Ref,
    to_unicode: Ref,
}

fn write_embedded_truetype(
    pdf: &mut Pdf,
    font: &EmbeddedFont,
    refs: &TrueTypeRefs,
    max_bytes: usize,
) -> Result<()> {
    let ps_bytes = font.postscript_name.as_bytes();
    let upm = f32::from(font.units_per_em.max(1));
    let scale = 1000.0 / upm;

    pdf.type0_font(refs.type0)
        .base_font(Name(ps_bytes))
        .encoding_predefined(Name(b"Identity-H"))
        .descendant_font(refs.cid)
        .to_unicode(refs.to_unicode);

    {
        let mut cid = pdf.cid_font(refs.cid);
        cid.subtype(CidFontType::Type2)
            .base_font(Name(ps_bytes))
            .system_info(SystemInfo {
                registry: Str(b"Adobe"),
                ordering: Str(b"Identity"),
                supplement: 0,
            })
            .font_descriptor(refs.descriptor)
            .default_width(500.0)
            .cid_to_gid_map_predefined(Name(b"Identity"));

        let mut widths = cid.widths();
        for (&gid, &(_, w1000)) in &font.used_glyphs {
            widths.consecutive(gid, [f32::from(w1000)]);
        }
    }

    let mut flags = FontFlags::NON_SYMBOLIC;
    if font.italic {
        flags |= FontFlags::ITALIC;
    }

    pdf.font_descriptor(refs.descriptor)
        .name(Name(ps_bytes))
        .flags(flags)
        .bbox(Rect::new(
            f32::from(font.bbox[0]) * scale,
            f32::from(font.bbox[1]) * scale,
            f32::from(font.bbox[2]) * scale,
            f32::from(font.bbox[3]) * scale,
        ))
        .italic_angle(if font.italic { -12.0 } else { 0.0 })
        .ascent(f32::from(font.ascender) * scale)
        .descent(f32::from(font.descender) * scale)
        .cap_height(f32::from(font.cap_height) * scale)
        .stem_v(if font.bold { 120.0 } else { 80.0 })
        .font_file2(refs.font_file2);

    let compressed_ttf = zlib_compress(&font.data, remaining_bytes(pdf, max_bytes)?)?;
    pdf.stream(refs.font_file2, &compressed_ttf)
        .filter(Filter::FlateDecode)
        .pair(Name(b"Length1"), font.data.len() as i32);

    let cmap = build_tounicode_cmap(&font.used_glyphs);
    let compressed_cmap = zlib_compress(cmap.as_bytes(), remaining_bytes(pdf, max_bytes)?)?;
    pdf.stream(refs.to_unicode, &compressed_cmap)
        .filter(Filter::FlateDecode);

    check_bytes(pdf.len(), max_bytes)
}

fn build_tounicode_cmap(used: &BTreeMap<u16, (char, u16)>) -> String {
    let mut out = String::new();
    out.push_str("/CIDInit /ProcSet findresource begin\n");
    out.push_str("12 dict begin\n");
    out.push_str("begincmap\n");
    out.push_str("/CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n");
    out.push_str("/CMapName /Adobe-Identity-UCS def\n");
    out.push_str("/CMapType 2 def\n");
    out.push_str("1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n");

    let entries: Vec<(u16, char)> = used.iter().map(|(&gid, &(ch, _))| (gid, ch)).collect();
    for chunk in entries.chunks(100) {
        out.push_str(&format!("{} beginbfchar\n", chunk.len()));
        for &(gid, ch) in chunk {
            let mut utf16 = [0u16; 2];
            let units = ch.encode_utf16(&mut utf16);
            out.push_str(&format!("<{gid:04X}> <"));
            for u in units {
                out.push_str(&format!("{u:04X}"));
            }
            out.push_str(">\n");
        }
        out.push_str("endbfchar\n");
    }

    out.push_str("endcmap\n");
    out.push_str("CMapName currentdict /CMap defineresource pop\n");
    out.push_str("end\nend\n");
    out
}

fn write_image_xobject(
    pdf: &mut Pdf,
    img: &DecodedImage,
    img_ref: Ref,
    smask_ref: Option<Ref>,
    max_bytes: usize,
) -> Result<()> {
    match &img.data {
        ImagePixelData::JpegRgb(raw) => {
            check_bytes(raw.len(), remaining_bytes(pdf, max_bytes)?)?;
            let mut xobj = pdf.image_xobject(img_ref, raw);
            xobj.width(img.width as i32)
                .height(img.height as i32)
                .bits_per_component(8)
                .color_space()
                .device_rgb();
            xobj.filter(Filter::DctDecode);
        }
        ImagePixelData::JpegGray(raw) => {
            check_bytes(raw.len(), remaining_bytes(pdf, max_bytes)?)?;
            let mut xobj = pdf.image_xobject(img_ref, raw);
            xobj.width(img.width as i32)
                .height(img.height as i32)
                .bits_per_component(8)
                .color_space()
                .device_gray();
            xobj.filter(Filter::DctDecode);
        }
        ImagePixelData::Rgb { rgb, alpha } => {
            let compressed = zlib_compress(rgb, remaining_bytes(pdf, max_bytes)?)?;
            {
                let mut xobj = pdf.image_xobject(img_ref, &compressed);
                xobj.width(img.width as i32)
                    .height(img.height as i32)
                    .bits_per_component(8)
                    .color_space()
                    .device_rgb();
                if let Some(sm) = smask_ref {
                    xobj.s_mask(sm);
                }
                xobj.filter(Filter::FlateDecode);
            }
            if let (Some(sm), Some(alpha_bytes)) = (smask_ref, alpha) {
                let compressed_alpha = zlib_compress(alpha_bytes, remaining_bytes(pdf, max_bytes)?)?;
                let mut mask = pdf.image_xobject(sm, &compressed_alpha);
                mask.width(img.width as i32)
                    .height(img.height as i32)
                    .bits_per_component(8)
                    .color_space()
                    .device_gray();
                mask.filter(Filter::FlateDecode);
            }
        }
    }
    check_bytes(pdf.len(), max_bytes)
}

struct OutlineNode {
    ref_id: Ref,
    entry_idx: usize,
    parent: Option<usize>,
    sibling_index: usize,
    children: Vec<usize>,
}

fn write_outlines(
    pdf: &mut Pdf,
    root_ref: Ref,
    entries: &[OutlineEntry],
    page_ids: &[Ref],
    pages: &[crate::layout::LaidOutPage],
    alloc: &mut impl FnMut() -> Ref,
    max_bytes: usize,
) -> Result<()> {
    if entries.is_empty() {
        return Ok(());
    }

    let mut nodes: Vec<OutlineNode> = entries
        .iter()
        .enumerate()
        .map(|(i, _)| OutlineNode {
            ref_id: alloc(),
            entry_idx: i,
            parent: None,
            sibling_index: 0,
            children: Vec::new(),
        })
        .collect();

    let mut top_level: Vec<usize> = Vec::new();
    // Stack of (node_index, heading_level)
    let mut stack: Vec<(usize, u8)> = Vec::new();

    for (idx, entry) in entries.iter().enumerate() {
        while let Some(&(_, top_level_lvl)) = stack.last() {
            if top_level_lvl < entry.level {
                break;
            }
            stack.pop();
        }
        if let Some(&(parent_idx, _)) = stack.last() {
            nodes[idx].parent = Some(parent_idx);
            nodes[idx].sibling_index = nodes[parent_idx].children.len();
            nodes[parent_idx].children.push(idx);
        } else {
            nodes[idx].sibling_index = top_level.len();
            top_level.push(idx);
        }
        stack.push((idx, entry.level));
    }

    if let (Some(&first), Some(&last)) = (top_level.first(), top_level.last()) {
        pdf.outline(root_ref)
            .first(nodes[first].ref_id)
            .last(nodes[last].ref_id)
            .count(entries.len() as i32);
    }

    for i in 0..nodes.len() {
        let node_ref = nodes[i].ref_id;
        let entry = &entries[nodes[i].entry_idx];
        let parent_ref = nodes[i].parent.map_or(root_ref, |p| nodes[p].ref_id);
        let siblings: &[usize] = match nodes[i].parent {
            Some(p) => &nodes[p].children,
            None => &top_level,
        };
        let pos = nodes[i].sibling_index;
        let prev_ref = if pos > 0 {
            Some(nodes[siblings[pos - 1]].ref_id)
        } else {
            None
        };
        let next_ref = siblings.get(pos + 1).map(|&n| nodes[n].ref_id);
        let first_child = nodes[i].children.first().map(|&c| nodes[c].ref_id);
        let last_child = nodes[i].children.last().map(|&c| nodes[c].ref_id);
        let desc_count = count_descendants(&nodes, i) as i32;

        let mut item = pdf.outline_item(node_ref);
        item.title(TextStr(&entry.title));
        item.parent(parent_ref);
        if let Some(p) = prev_ref {
            item.prev(p);
        }
        if let Some(n) = next_ref {
            item.next(n);
        }
        if let (Some(fc), Some(lc)) = (first_child, last_child) {
            item.first(fc).last(lc).count(desc_count);
        }
        if entry.page_index < page_ids.len() {
            let mb = pages[entry.page_index].style.media_box;
            let pdf_y = (mb.y2 - entry.y_top) as f32;
            item.dest()
                .page(page_ids[entry.page_index])
                .xyz(mb.x1 as f32, pdf_y, None);
        }
        drop(item);
        check_bytes(pdf.len(), max_bytes)?;
    }
    Ok(())
}

fn count_descendants(nodes: &[OutlineNode], idx: usize) -> usize {
    let mut total = 0;
    for &c in &nodes[idx].children {
        total += 1 + count_descendants(nodes, c);
    }
    total
}

fn output_limit() -> PdfError {
    PdfError::LimitExceeded("PDF output bytes exceeded limit".to_owned())
}

fn check_bytes(size: usize, max_bytes: usize) -> Result<()> {
    if size > max_bytes {
        Err(output_limit())
    } else {
        Ok(())
    }
}

fn remaining_bytes(pdf: &Pdf, max_bytes: usize) -> Result<usize> {
    max_bytes.checked_sub(pdf.len()).ok_or_else(output_limit)
}

/// Compression must not allocate an output stream that cannot fit in the PDF.
struct LimitedBuffer {
    bytes: Vec<u8>,
    limit: usize,
}

impl Write for LimitedBuffer {
    fn write(&mut self, chunk: &[u8]) -> io::Result<usize> {
        if chunk.len() > self.limit - self.bytes.len() {
            return Err(io::Error::other(output_limit()));
        }
        self.bytes.extend_from_slice(chunk);
        Ok(chunk.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn zlib_compress(data: &[u8], max_bytes: usize) -> Result<Vec<u8>> {
    let mut encoder = ZlibEncoder::new(
        LimitedBuffer {
            bytes: Vec::new(),
            limit: max_bytes,
        },
        Compression::default(),
    );
    let map_error = |err: io::Error| {
        if err.get_ref().is_some_and(|inner| inner.is::<PdfError>()) {
            output_limit()
        } else {
            PdfError::Io(err)
        }
    };
    encoder.write_all(data).map_err(map_error)?;
    Ok(encoder.finish().map_err(map_error)?.bytes)
}
