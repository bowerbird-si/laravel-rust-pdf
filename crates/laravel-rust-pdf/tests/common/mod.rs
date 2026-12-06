//! Pure-Rust PDF 1.7 structural and content inspector for conformance tests.

#![allow(dead_code)]

use std::collections::BTreeMap;
use std::io::Read;

use flate2::read::ZlibDecoder;

pub mod font;

/// Parsed facts extracted from a rendered PDF 1.7 byte buffer.
#[derive(Debug)]
pub struct PdfFacts {
    pub header_valid: bool,
    pub pdf_version: String,
    pub page_count: usize,
    pub media_boxes_pt: Vec<[f64; 4]>,
    pub info: BTreeMap<String, String>,
    pub page_texts: Vec<String>,
    pub page_text_positions: Vec<Vec<(String, f64, f64)>>,
    pub page_rgb_colors: Vec<Vec<[u8; 3]>>,
    pub image_count: usize,
    pub annotation_urls: Vec<String>,
    pub internal_goto_count: usize,
    pub outline_titles: Vec<String>,
    pub page_graphics: Vec<Vec<String>>,
    pub outlines: Vec<OutlineFact>,
    pub embedded_font_with_unicode: bool,
    pub has_uncompressed_content_stream: bool,
}

#[derive(Debug)]
pub struct OutlineFact {
    pub title: String,
    pub parent_title: Option<String>,
    pub first_child_title: Option<String>,
    pub next_title: Option<String>,
    pub dest_page: Option<usize>,
    pub dest_position: Option<[f64; 2]>,
    pub is_root_child: bool,
}

impl PdfFacts {
    /// Parses a PDF byte slice into [`PdfFacts`].
    pub fn parse(bytes: &[u8]) -> Self {
        let (header_valid, pdf_version) = parse_header(bytes);
        let objects = parse_objects(bytes);

        // Parse /Info dictionary
        let info = parse_info_dict(&objects);

        // Parse /ToUnicode CMaps by font resource name
        let font_cmaps = parse_font_cmaps(&objects);
        let embedded_font_with_unicode = objects
            .values()
            .any(|obj| obj.dict.contains("/Subtype /Type0") && obj.dict.contains("/ToUnicode"))
            && objects.values().any(|obj| obj.dict.contains("/FontFile2"));

        // Collect pages in /Pages /Kids order
        let page_ids = find_ordered_page_ids(&objects);
        let page_count = page_ids.len();

        let mut media_boxes_pt = Vec::with_capacity(page_count);
        let mut page_texts = Vec::with_capacity(page_count);
        let mut page_text_positions = Vec::with_capacity(page_count);
        let mut page_rgb_colors = Vec::with_capacity(page_count);
        let mut page_graphics = Vec::with_capacity(page_count);
        let mut image_count = 0usize;
        let mut annotation_urls = Vec::new();
        let mut internal_goto_count = 0usize;
        let mut has_uncompressed_content_stream = false;

        for &pid in &page_ids {
            let Some(page_obj) = objects.get(&pid) else {
                continue;
            };
            let mb = parse_media_box(&page_obj.dict).unwrap_or([0.0, 0.0, 0.0, 0.0]);
            media_boxes_pt.push(mb);

            // Map page's /Resources /Font resource names (e.g., "FT1") -> object id
            let font_map = parse_page_font_map(&page_obj.dict);

            // Inspect content stream
            let mut text_out = String::new();
            let mut positions = Vec::new();
            let mut colors = Vec::new();
            let mut graphics = Vec::new();
            if let Some(cid) = extract_ref(&page_obj.dict, "/Contents")
                && let Some(cobj) = objects.get(&cid)
            {
                let is_compressed = cobj.dict.contains("/FlateDecode");
                if !is_compressed {
                    has_uncompressed_content_stream = true;
                }
                let raw_stream = cobj.decoded_stream();
                graphics.extend(String::from_utf8_lossy(&raw_stream).lines().filter_map(|line| {
                    let operator = line.split_ascii_whitespace().next_back()?;
                    matches!(operator, "re" | "rg" | "RG" | "w" | "m" | "l" | "f" | "S")
                        .then(|| line.trim().to_owned())
                }));
                parse_content_stream(
                    &raw_stream,
                    mb,
                    &font_map,
                    &font_cmaps,
                    &mut text_out,
                    &mut positions,
                    &mut colors,
                    &mut image_count,
                );
            }
            page_texts.push(collapse_ws(&text_out));
            page_text_positions.push(positions);
            page_rgb_colors.push(colors);
            page_graphics.push(graphics);

            // Inspect page annotations
            for aid in extract_ref_array(&page_obj.dict, "/Annots") {
                if let Some(aobj) = objects.get(&aid) {
                    if let Some(uri) = extract_pdf_string(&aobj.dict, "/URI") {
                        annotation_urls.push(uri);
                    }
                    if aobj.dict.contains("/S /GoTo") || aobj.dict.contains("/Dest") {
                        internal_goto_count += 1;
                    }
                }
            }
        }

        let outline_root = objects
            .values()
            .find(|obj| obj.dict.contains("/Type /Catalog"))
            .and_then(|obj| extract_ref(&obj.dict, "/Outlines"));
        let titles: BTreeMap<_, _> = objects
            .iter()
            .filter(|(_, obj)| obj.dict.contains("/Parent"))
            .filter_map(|(&id, obj)| Some((id, extract_pdf_string(&obj.dict, "/Title")?)))
            .collect();
        let outline_titles = titles.values().cloned().collect();
        let outlines = titles
            .iter()
            .map(|(id, title)| {
                let dict = &objects[id].dict;
                let name = |key| extract_ref(dict, key).and_then(|r| titles.get(&r).cloned());
                let parent = extract_ref(dict, "/Parent");
                let mut dest_parts = dict.split_once("/Dest").and_then(|(_, tail)| {
                    let (_, array) = tail.split_once('[')?;
                    Some(array.split_once(']')?.0.split_ascii_whitespace())
                });
                let dest = dest_parts.as_mut().and_then(|parts| {
                    let target = parts.next()?.parse::<i32>().ok()?;
                    if parts.next()? != "0" || parts.next()? != "R" || parts.next()? != "/XYZ" {
                        return None;
                    }
                    let x = parts.next()?.parse::<f64>().ok()?;
                    let y = parts.next()?.parse::<f64>().ok()?;
                    Some((target, [x, y]))
                });
                OutlineFact {
                    title: title.clone(),
                    parent_title: name("/Parent"),
                    first_child_title: name("/First"),
                    next_title: name("/Next"),
                    dest_page: dest
                        .and_then(|(id, _)| page_ids.iter().position(|&i| i == id))
                        .map(|p| p + 1),
                    dest_position: dest.map(|(_, pos)| pos),
                    is_root_child: parent.is_some() && parent == outline_root,
                }
            })
            .collect();

        Self {
            header_valid,
            pdf_version,
            page_count,
            media_boxes_pt,
            info,
            page_texts,
            page_text_positions,
            page_rgb_colors,
            image_count,
            annotation_urls,
            internal_goto_count,
            outline_titles,
            page_graphics,
            outlines,
            embedded_font_with_unicode,
            has_uncompressed_content_stream,
        }
    }

    /// Returns 1-based page indices whose extracted whitespace-collapsed text contains `probe`.
    pub fn text_pages(&self, probe: &str) -> Vec<usize> {
        let needle = collapse_ws(probe);
        let mut pages = Vec::new();
        for (idx, text) in self.page_texts.iter().enumerate() {
            if text.contains(&needle) {
                pages.push(idx + 1);
            }
        }
        pages
    }

    /// Returns `(left, top)` in top-down points of the first occurrence of `probe` on page 1.
    pub fn first_position_pt(&self, probe: &str) -> Option<(f64, f64)> {
        let first_page = self.page_text_positions.first()?;
        for (text, left, top) in first_page {
            if text.contains(probe) {
                return Some((*left, *top));
            }
        }
        None
    }

    /// Returns `true` if `rgb` (within ±2 per channel) was painted on page 1.
    pub fn rgb_present(&self, target: [u8; 3]) -> bool {
        let Some(colors) = self.page_rgb_colors.first() else {
            return false;
        };
        colors.iter().any(|c| {
            c[0].abs_diff(target[0]) <= 2 && c[1].abs_diff(target[1]) <= 2 && c[2].abs_diff(target[2]) <= 2
        })
    }
}

struct PdfObject {
    dict: String,
    stream: Option<Vec<u8>>,
}

impl PdfObject {
    fn decoded_stream(&self) -> Vec<u8> {
        let Some(ref raw) = self.stream else {
            return Vec::new();
        };
        if self.dict.contains("/FlateDecode") {
            let mut dec = ZlibDecoder::new(raw.as_slice());
            let mut out = Vec::new();
            if dec.read_to_end(&mut out).is_ok() {
                return out;
            }
        }
        raw.clone()
    }
}

fn parse_header(bytes: &[u8]) -> (bool, String) {
    let line_end = bytes
        .iter()
        .position(|&b| b == b'\n' || b == b'\r')
        .unwrap_or(bytes.len().min(16));
    let header = String::from_utf8_lossy(&bytes[..line_end]);
    if let Some(ver) = header.strip_prefix("%PDF-") {
        (true, ver.trim().to_owned())
    } else {
        (false, String::new())
    }
}

fn parse_objects(bytes: &[u8]) -> BTreeMap<i32, PdfObject> {
    let mut map = BTreeMap::new();
    let mut i = 0;
    while i < bytes.len() {
        if let Some((obj_id, body_start)) = match_obj_header(bytes, i) {
            // Find matching `endobj` (skipping over binary stream bytes using `/Length` or `endstream`)
            let search = &bytes[body_start..];
            let end_offset = find_subslice(search, b"endobj").unwrap_or(search.len());
            let obj_slice = &search[..end_offset];
            let (dict, stream) = if let Some(spos) = find_subslice(obj_slice, b"stream") {
                let dict_str = String::from_utf8_lossy(&obj_slice[..spos]).into_owned();
                let mut data_start = spos + b"stream".len();
                if obj_slice.get(data_start) == Some(&b'\r') {
                    data_start += 1;
                }
                if obj_slice.get(data_start) == Some(&b'\n') {
                    data_start += 1;
                }
                let data_end = find_subslice(&obj_slice[data_start..], b"endstream")
                    .map(|rel| data_start + rel)
                    .unwrap_or(obj_slice.len());
                let mut stream_bytes = obj_slice[data_start..data_end].to_vec();
                while stream_bytes.last().is_some_and(|&b| b == b'\n' || b == b'\r') {
                    if let Some(len) = extract_int(&dict_str, "/Length")
                        && stream_bytes.len() <= len as usize
                    {
                        break;
                    }
                    stream_bytes.pop();
                }
                (dict_str, Some(stream_bytes))
            } else {
                (String::from_utf8_lossy(obj_slice).into_owned(), None)
            };
            map.insert(obj_id, PdfObject { dict, stream });
            i = body_start + end_offset + b"endobj".len();
        } else {
            i += 1;
        }
    }
    map
}

fn match_obj_header(bytes: &[u8], pos: usize) -> Option<(i32, usize)> {
    if pos > 0 && !matches!(bytes[pos - 1], b'\n' | b'\r') {
        return None;
    }
    if !bytes.get(pos)?.is_ascii_digit() {
        return None;
    }
    let mut i = pos;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    let obj_id: i32 = std::str::from_utf8(&bytes[pos..i]).ok()?.parse().ok()?;
    if bytes.get(i) != Some(&b' ') {
        return None;
    }
    i += 1;
    let gen_start = i;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i == gen_start || bytes.get(i..i + 4) != Some(b" obj") {
        return None;
    }
    let after = i + 4;
    if bytes.get(after).is_some_and(|b| b.is_ascii_whitespace()) {
        Some((obj_id, after))
    } else {
        None
    }
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn find_ordered_page_ids(objects: &BTreeMap<i32, PdfObject>) -> Vec<i32> {
    for obj in objects.values() {
        if obj.dict.contains("/Type /Pages") {
            return extract_ref_array(&obj.dict, "/Kids");
        }
    }
    Vec::new()
}

fn parse_media_box(dict: &str) -> Option<[f64; 4]> {
    let pos = dict.find("/MediaBox")?;
    let rest = &dict[pos + "/MediaBox".len()..];
    let open = rest.find('[')?;
    let close = rest[open + 1..].find(']')?;
    let inner = &rest[open + 1..open + 1 + close];
    let nums: Vec<f64> = inner
        .split_ascii_whitespace()
        .filter_map(|t| t.parse::<f64>().ok())
        .collect();
    if nums.len() == 4 {
        Some([nums[0], nums[1], nums[2], nums[3]])
    } else {
        None
    }
}

fn parse_info_dict(objects: &BTreeMap<i32, PdfObject>) -> BTreeMap<String, String> {
    let mut info = BTreeMap::new();
    let keys = ["Title", "Author", "Subject", "Keywords", "Creator", "Producer"];
    for obj in objects.values() {
        if obj.dict.contains("/Producer") && !obj.dict.contains("/Type /") {
            for key in keys {
                let marker = format!("/{key}");
                if let Some(val) = extract_pdf_string(&obj.dict, &marker) {
                    info.insert(key.to_owned(), val);
                }
            }
        }
    }
    info
}

fn parse_font_cmaps(objects: &BTreeMap<i32, PdfObject>) -> BTreeMap<i32, BTreeMap<u16, String>> {
    let mut out = BTreeMap::new();
    for (&id, obj) in objects {
        if let Some(cmap_ref) = extract_ref(&obj.dict, "/ToUnicode")
            && let Some(cmap_obj) = objects.get(&cmap_ref)
        {
            let raw = cmap_obj.decoded_stream();
            let text = String::from_utf8_lossy(&raw);
            let mut map = BTreeMap::new();
            for line in text.lines() {
                let trimmed = line.trim();
                if let Some(rest) = trimmed.strip_prefix('<')
                    && let Some((gid_hex, after)) = rest.split_once('>')
                    && let Some(uni_start) = after.find('<')
                    && let Some((uni_hex, _)) = after[uni_start + 1..].split_once('>')
                    && let Ok(gid) = u16::from_str_radix(gid_hex, 16)
                {
                    let mut units = Vec::new();
                    let mut j = 0;
                    while j + 4 <= uni_hex.len() {
                        if let Ok(u) = u16::from_str_radix(&uni_hex[j..j + 4], 16) {
                            units.push(u);
                        }
                        j += 4;
                    }
                    if let Ok(s) = String::from_utf16(&units) {
                        map.insert(gid, s);
                    }
                }
            }
            out.insert(id, map);
        }
    }
    out
}

fn parse_page_font_map(dict: &str) -> BTreeMap<String, i32> {
    let mut map = BTreeMap::new();
    let Some(pos) = dict.find("/Font") else {
        return map;
    };
    let rest = &dict[pos + 5..];
    let Some(open) = rest.find("<<") else {
        return map;
    };
    let Some(close) = rest[open + 2..].find(">>") else {
        return map;
    };
    let inner = &rest[open + 2..open + 2 + close];
    let tokens: Vec<&str> = inner.split_ascii_whitespace().collect();
    let mut i = 0;
    while i + 3 < tokens.len() {
        if let Some(name) = tokens[i].strip_prefix('/')
            && tokens[i + 3] == "R"
            && let Ok(id) = tokens[i + 1].parse::<i32>()
        {
            map.insert(name.to_owned(), id);
            i += 4;
        } else {
            i += 1;
        }
    }
    map
}

#[allow(clippy::too_many_arguments)]
fn parse_content_stream(
    stream: &[u8],
    media_box: [f64; 4],
    font_map: &BTreeMap<String, i32>,
    font_cmaps: &BTreeMap<i32, BTreeMap<u16, String>>,
    text_out: &mut String,
    positions: &mut Vec<(String, f64, f64)>,
    colors: &mut Vec<[u8; 3]>,
    image_count: &mut usize,
) {
    let mut active_font: Option<String> = None;
    let mut active_font_size: f64 = 12.0;
    let mut cur_x: f64 = 0.0;
    let mut cur_y: f64 = 0.0;
    let mut num_stack: Vec<f64> = Vec::new();
    let mut name_stack: Vec<String> = Vec::new();
    let mut last_str: Option<Vec<u8>> = None;

    let mut i = 0;
    while i < stream.len() {
        while i < stream.len() && stream[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= stream.len() {
            break;
        }
        match stream[i] {
            b'(' => {
                let (decoded, next) = parse_literal_bytes(stream, i);
                last_str = Some(decoded);
                i = next;
            }
            b'<' if stream.get(i + 1) != Some(&b'<') => {
                let (decoded, next) = parse_hex_bytes(stream, i);
                last_str = Some(decoded);
                i = next;
            }
            b'/' => {
                i += 1;
                let start = i;
                while i < stream.len()
                    && !stream[i].is_ascii_whitespace()
                    && !matches!(stream[i], b'/' | b'(' | b'<' | b'[' | b']')
                {
                    i += 1;
                }
                name_stack.push(String::from_utf8_lossy(&stream[start..i]).into_owned());
            }
            _ => {
                let start = i;
                while i < stream.len()
                    && !stream[i].is_ascii_whitespace()
                    && !matches!(stream[i], b'/' | b'(' | b'<' | b'[' | b']')
                {
                    i += 1;
                }
                if i == start {
                    i += 1;
                    continue;
                }
                let tok = String::from_utf8_lossy(&stream[start..i]);
                if let Ok(n) = tok.parse::<f64>() {
                    num_stack.push(n);
                } else {
                    match tok.as_ref() {
                        "BT" => {
                            cur_x = 0.0;
                            cur_y = 0.0;
                        }
                        "Tf" => {
                            active_font = name_stack.pop();
                            if let Some(sz) = num_stack.pop() {
                                active_font_size = sz;
                            }
                        }
                        "Td" | "TD" => {
                            if num_stack.len() >= 2 {
                                let ty = num_stack.pop().unwrap_or(0.0);
                                let tx = num_stack.pop().unwrap_or(0.0);
                                cur_x += tx;
                                cur_y += ty;
                            }
                        }
                        "Tm" => {
                            if num_stack.len() >= 6 {
                                let ty = num_stack.pop().unwrap_or(0.0);
                                let tx = num_stack.pop().unwrap_or(0.0);
                                cur_x = tx;
                                cur_y = ty;
                            }
                        }
                        "Tj" => {
                            if let Some(raw) = last_str.take() {
                                let decoded =
                                    decode_pdf_text(&raw, active_font.as_deref(), font_map, font_cmaps);
                                if !decoded.is_empty() {
                                    let left = cur_x - media_box[0];
                                    let top = media_box[3] - cur_y - active_font_size * 0.72;
                                    positions.push((decoded.clone(), left, top));
                                    if !text_out.is_empty()
                                        && !text_out.ends_with(' ')
                                        && !decoded.starts_with(' ')
                                    {
                                        text_out.push(' ');
                                    }
                                    text_out.push_str(&decoded);
                                }
                            }
                        }
                        "rg" | "RG" => {
                            if num_stack.len() >= 3 {
                                let b = (num_stack.pop().unwrap_or(0.0) * 255.0).round() as u8;
                                let g = (num_stack.pop().unwrap_or(0.0) * 255.0).round() as u8;
                                let r = (num_stack.pop().unwrap_or(0.0) * 255.0).round() as u8;
                                colors.push([r, g, b]);
                            }
                        }
                        "Do" => {
                            if let Some(name) = name_stack.pop()
                                && name.starts_with("Im")
                            {
                                *image_count += 1;
                            }
                        }
                        _ => {}
                    }
                    num_stack.clear();
                }
            }
        }
    }
}

fn decode_pdf_text(
    raw: &[u8],
    font_name: Option<&str>,
    font_map: &BTreeMap<String, i32>,
    font_cmaps: &BTreeMap<i32, BTreeMap<u16, String>>,
) -> String {
    if let Some(fname) = font_name
        && let Some(fid) = font_map.get(fname)
        && let Some(cmap) = font_cmaps.get(fid)
    {
        let mut out = String::new();
        for &[b0, b1] in raw.as_chunks::<2>().0 {
            let gid = u16::from_be_bytes([b0, b1]);
            if let Some(s) = cmap.get(&gid) {
                out.push_str(s);
            }
        }
        return out;
    }
    raw.iter().map(|&b| winansi_to_char(b)).collect()
}

fn winansi_to_char(b: u8) -> char {
    match b {
        0x80 => '\u{20AC}',
        0x82 => '\u{201A}',
        0x83 => '\u{0192}',
        0x84 => '\u{201E}',
        0x85 => '\u{2026}',
        0x86 => '\u{2020}',
        0x87 => '\u{2021}',
        0x88 => '\u{02C6}',
        0x89 => '\u{2030}',
        0x8A => '\u{0160}',
        0x8B => '\u{2039}',
        0x8C => '\u{0152}',
        0x8E => '\u{017D}',
        0x91 => '\u{2018}',
        0x92 => '\u{2019}',
        0x93 => '\u{201C}',
        0x94 => '\u{201D}',
        0x95 => '\u{2022}',
        0x96 => '\u{2013}',
        0x97 => '\u{2014}',
        0x98 => '\u{02DC}',
        0x99 => '\u{2122}',
        0x9A => '\u{0161}',
        0x9B => '\u{203A}',
        0x9C => '\u{0153}',
        0x9E => '\u{017E}',
        0x9F => '\u{0178}',
        other => char::from(other),
    }
}

fn parse_literal_bytes(stream: &[u8], start: usize) -> (Vec<u8>, usize) {
    let mut out = Vec::new();
    let mut i = start + 1;
    let mut depth = 1usize;
    while i < stream.len() && depth > 0 {
        let b = stream[i];
        if b == b'\\' && i + 1 < stream.len() {
            i += 1;
            match stream[i] {
                b'n' => out.push(b'\n'),
                b'r' => out.push(b'\r'),
                b't' => out.push(b'\t'),
                b'b' => out.push(0x08),
                b'f' => out.push(0x0C),
                b'(' => out.push(b'('),
                b')' => out.push(b')'),
                b'\\' => out.push(b'\\'),
                b'0'..=b'7' => {
                    let mut val = (stream[i] - b'0') as u16;
                    for _ in 0..2 {
                        if i + 1 < stream.len() && matches!(stream[i + 1], b'0'..=b'7') {
                            i += 1;
                            val = val * 8 + (stream[i] - b'0') as u16;
                        } else {
                            break;
                        }
                    }
                    out.push((val & 0xFF) as u8);
                }
                other => out.push(other),
            }
            i += 1;
        } else if b == b'(' {
            depth += 1;
            out.push(b);
            i += 1;
        } else if b == b')' {
            depth -= 1;
            if depth > 0 {
                out.push(b);
            }
            i += 1;
        } else {
            out.push(b);
            i += 1;
        }
    }
    (out, i)
}

fn parse_hex_bytes(stream: &[u8], start: usize) -> (Vec<u8>, usize) {
    let mut i = start + 1;
    let mut nibbles = Vec::new();
    while i < stream.len() && stream[i] != b'>' {
        let b = stream[i];
        let val = match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'a'..=b'f' => Some(b - b'a' + 10),
            b'A'..=b'F' => Some(b - b'A' + 10),
            _ => None,
        };
        if let Some(v) = val {
            nibbles.push(v);
        }
        i += 1;
    }
    if i < stream.len() {
        i += 1;
    }
    let mut out = Vec::with_capacity(nibbles.len().div_ceil(2));
    for chunk in nibbles.chunks(2) {
        let hi = chunk[0];
        let lo = chunk.get(1).copied().unwrap_or(0);
        out.push((hi << 4) | lo);
    }
    (out, i)
}

fn extract_ref(dict: &str, key: &str) -> Option<i32> {
    let pos = dict.find(key)?;
    let rest = dict[pos + key.len()..].trim_start();
    let mut parts = rest.split_ascii_whitespace();
    let id: i32 = parts.next()?.parse().ok()?;
    let _gen = parts.next()?;
    let r = parts.next()?;
    if r == "R" { Some(id) } else { None }
}

fn extract_int(dict: &str, key: &str) -> Option<i64> {
    let pos = dict.find(key)?;
    let rest = dict[pos + key.len()..].trim_start();
    rest.split_ascii_whitespace().next()?.parse().ok()
}

fn extract_ref_array(dict: &str, key: &str) -> Vec<i32> {
    let Some(pos) = dict.find(key) else {
        return Vec::new();
    };
    let rest = &dict[pos + key.len()..];
    let Some(open) = rest.find('[') else {
        return Vec::new();
    };
    let Some(close) = rest[open + 1..].find(']') else {
        return Vec::new();
    };
    let inner = &rest[open + 1..open + 1 + close];
    let tokens: Vec<&str> = inner.split_ascii_whitespace().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i + 2 < tokens.len() {
        if tokens[i + 2] == "R"
            && let Ok(id) = tokens[i].parse::<i32>()
        {
            out.push(id);
            i += 3;
        } else {
            i += 1;
        }
    }
    out
}

fn extract_pdf_string(dict: &str, key: &str) -> Option<String> {
    let mut offset = 0;
    while let Some(rel) = dict[offset..].find(key) {
        let after_pos = offset + rel + key.len();
        let rest = dict[after_pos..].trim_start();
        let bytes = rest.as_bytes();
        match bytes.first() {
            Some(b'(') => return Some(decode_pdf_text_string(&parse_literal_bytes(bytes, 0).0)),
            Some(b'<') if bytes.get(1) != Some(&b'<') => {
                return Some(decode_pdf_text_string(&parse_hex_bytes(bytes, 0).0));
            }
            _ => {
                offset = after_pos;
            }
        }
    }
    None
}

fn decode_pdf_text_string(raw: &[u8]) -> String {
    if raw.len() >= 2 && raw[0] == 0xFE && raw[1] == 0xFF {
        let units: Vec<u16> = raw[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&[b0, b1]| u16::from_be_bytes([b0, b1]))
            .collect();
        String::from_utf16_lossy(&units)
    } else {
        raw.iter().map(|&b| winansi_to_char(b)).collect()
    }
}

fn collapse_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}
