//! Synthetic TrueType fixture. Glyphs are simple triangles generated here.

pub fn test_font() -> Vec<u8> {
    let mut os2 = vec![0; 78]; // OS/2 version 0, installable embedding.
    set_u16(&mut os2, 4, 400); // usWeightClass
    set_u16(&mut os2, 6, 5); // usWidthClass
    font_with_os2(os2)
}

pub fn font_with_os2(os2: Vec<u8>) -> Vec<u8> {
    build_font(Some(os2))
}

pub fn font_without_os2() -> Vec<u8> {
    build_font(None)
}

fn build_font(os2: Option<Vec<u8>>) -> Vec<u8> {
    let mut chars: Vec<u32> = (' '..='~').chain("£àéûČŁ—€".chars()).map(u32::from).collect();
    chars.sort_unstable();
    let glyph_count = chars.len() as u16 + 1; // glyph 0 = .notdef

    let mut cmap = Vec::new();
    for field in [0u16, 1, 3, 10] {
        cmap.extend(field.to_be_bytes());
    }
    cmap.extend(12u32.to_be_bytes()); // Unicode full repertoire subtable offset
    cmap.extend(12u16.to_be_bytes()); // format 12
    cmap.extend(0u16.to_be_bytes()); // reserved
    cmap.extend((16 + chars.len() as u32 * 12).to_be_bytes());
    cmap.extend(0u32.to_be_bytes()); // language
    cmap.extend((chars.len() as u32).to_be_bytes());
    for (index, unicode) in chars.into_iter().enumerate() {
        for field in [unicode, unicode, index as u32 + 1] {
            cmap.extend(field.to_be_bytes());
        }
    }

    let mut head = vec![0; 54];
    set_u32(&mut head, 0, 0x0001_0000);
    set_u32(&mut head, 4, 0x0001_0000);
    set_u32(&mut head, 12, 0x5F0F_3CF5);
    set_u16(&mut head, 18, 1000); // unitsPerEm
    set_u16(&mut head, 40, 500); // xMax
    set_u16(&mut head, 42, 650); // yMax
    set_u16(&mut head, 46, 8); // lowestRecPPEM
    set_u16(&mut head, 48, 2); // fontDirectionHint
    set_u16(&mut head, 50, 1); // long loca offsets

    let mut hhea = vec![0; 36];
    set_u32(&mut hhea, 0, 0x0001_0000);
    set_u16(&mut hhea, 4, 800);
    set_u16(&mut hhea, 6, (-200i16) as u16);
    set_u16(&mut hhea, 10, 600);
    set_u16(&mut hhea, 16, 500);
    set_u16(&mut hhea, 18, 1);
    set_u16(&mut hhea, 34, 1); // shared advance width
    let mut hmtx = vec![0; usize::from(glyph_count) * 2 + 2];
    set_u16(&mut hmtx, 0, 600);

    let mut maxp = vec![0; 32];
    set_u32(&mut maxp, 0, 0x0001_0000);
    for (offset, value) in [(4, glyph_count), (6, 3), (8, 1), (14, 1)] {
        set_u16(&mut maxp, offset, value);
    }
    let mut post = vec![0; 32];
    set_u32(&mut post, 0, 0x0003_0000);

    let name_text = "Synthetic Export";
    let mut name = Vec::new();
    for field in [0u16, 1, 18, 3, 1, 0x0409, 1, (name_text.len() * 2) as u16, 0] {
        name.extend(field.to_be_bytes());
    }
    name.extend(name_text.encode_utf16().flat_map(u16::to_be_bytes));

    // One contour, three on-curve points, zero instructions, then x and y deltas.
    let mut triangle = Vec::new();
    for field in [1i16, 0, 0, 500, 650, 2, 0] {
        triangle.extend(field.to_be_bytes());
    }
    triangle.extend([1, 1, 1]);
    for delta in [0i16, 250, 250, 0, 650, -650] {
        triangle.extend(delta.to_be_bytes());
    }
    triangle.resize(triangle.len().next_multiple_of(4), 0);
    let glyf = triangle.repeat(glyph_count.into());
    let loca: Vec<u8> = (0..=u32::from(glyph_count))
        .flat_map(|gid| (gid * triangle.len() as u32).to_be_bytes())
        .collect();

    let mut tables = Vec::new();
    if let Some(os2) = os2 {
        tables.push((*b"OS/2", os2));
    }
    tables.extend([
        (*b"cmap", cmap),
        (*b"glyf", glyf),
        (*b"head", head),
        (*b"hhea", hhea),
        (*b"hmtx", hmtx),
        (*b"loca", loca),
        (*b"maxp", maxp),
        (*b"name", name),
        (*b"post", post),
    ]);
    sfnt(tables)
}

fn set_u16(bytes: &mut [u8], offset: usize, value: u16) {
    bytes[offset..offset + 2].copy_from_slice(&value.to_be_bytes());
}

fn set_u32(bytes: &mut [u8], offset: usize, value: u32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_be_bytes());
}

fn checksum(bytes: &[u8]) -> u32 {
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .fold(0u32, |sum, &word| sum.wrapping_add(u32::from_be_bytes(word)))
}

fn sfnt(tables: Vec<([u8; 4], Vec<u8>)>) -> Vec<u8> {
    let count = tables.len();
    let mut output = vec![0; 12 + count * 16];
    let search_exponent = count.ilog2();
    let search_range = (16 << search_exponent) as u16;
    set_u32(&mut output, 0, 0x0001_0000);
    set_u16(&mut output, 4, count as u16);
    set_u16(&mut output, 6, search_range);
    set_u16(&mut output, 8, search_exponent as u16);
    set_u16(&mut output, 10, count as u16 * 16 - search_range);

    let mut head_offset = 0;
    for (index, (tag, mut table)) in tables.into_iter().enumerate() {
        let start = output.len();
        if &tag == b"head" {
            head_offset = start;
        }
        let record = 12 + 16 * index;
        output[record..record + 4].copy_from_slice(&tag);
        set_u32(&mut output, record + 8, start as u32);
        set_u32(&mut output, record + 12, table.len() as u32);
        table.resize(table.len().next_multiple_of(4), 0);
        set_u32(&mut output, record + 4, checksum(&table));
        output.extend(table);
    }
    let adjustment = 0xB1B0_AFBAu32.wrapping_sub(checksum(&output));
    set_u32(&mut output, head_offset + 8, adjustment);
    output
}
