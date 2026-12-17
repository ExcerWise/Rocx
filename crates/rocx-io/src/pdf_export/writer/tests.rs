use std::collections::BTreeMap;
use std::sync::Arc;

use rocx_fonts::{DiscoveryMode, FontRegistry};
use rocx_paint_ir::{
    DisplayCommand, MAX_IMAGE_DIMENSION_PX, PageDisplayList, PositionedGlyph, RasterImageData,
    Rgba8, kurbo,
};

use super::{PdfPageWriter, panic_message};
use crate::{IoError, export_display_lists_to_pdf};

fn render_with_bundled(pages: &[PageDisplayList]) -> Result<Vec<u8>, IoError> {
    let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    export_display_lists_to_pdf(pages, &fonts)
}

fn build_var_sfnt_for_pdf_test() -> Vec<u8> {
    let p16 = |b: &mut Vec<u8>, v: i16| b.extend_from_slice(&v.to_be_bytes());
    let u16b = |b: &mut Vec<u8>, v: u16| b.extend_from_slice(&v.to_be_bytes());
    let u32b = |b: &mut Vec<u8>, v: u32| b.extend_from_slice(&v.to_be_bytes());

    let mut head = Vec::new();
    u32b(&mut head, 0x0001_0000);
    u32b(&mut head, 0x0001_0000);
    u32b(&mut head, 0);
    u32b(&mut head, 0x5F0F_3CF5);
    u16b(&mut head, 0x000B);
    u16b(&mut head, 1000);
    head.resize(44, 0);
    p16(&mut head, 700);
    p16(&mut head, 700);
    head.resize(54, 0);

    let mut hhea = Vec::new();
    u32b(&mut hhea, 0x0001_0000);
    p16(&mut hhea, 800);
    p16(&mut hhea, -200);
    hhea.resize(34, 0);
    u16b(&mut hhea, 2);

    let mut hmtx = Vec::new();
    u16b(&mut hmtx, 500);
    p16(&mut hmtx, 0);
    u16b(&mut hmtx, 600);
    p16(&mut hmtx, 100);

    let mut maxp = Vec::new();
    u32b(&mut maxp, 0x0001_0000);
    u16b(&mut maxp, 2);
    u16b(&mut maxp, 4);
    u16b(&mut maxp, 1);
    maxp.resize(32, 0);

    let mut fvar = Vec::new();
    u32b(&mut fvar, 0x0001_0000);
    u16b(&mut fvar, 16);
    u16b(&mut fvar, 2);
    u16b(&mut fvar, 1);
    u16b(&mut fvar, 20);
    u16b(&mut fvar, 0);
    u16b(&mut fvar, 4);
    fvar.extend_from_slice(b"wght");
    u32b(&mut fvar, 100 << 16);
    u32b(&mut fvar, 400 << 16);
    u32b(&mut fvar, 900 << 16);
    u16b(&mut fvar, 0);
    u16b(&mut fvar, 256);

    let mut glyf = Vec::new();
    p16(&mut glyf, 1);
    p16(&mut glyf, 100);
    p16(&mut glyf, 0);
    p16(&mut glyf, 500);
    p16(&mut glyf, 700);
    u16b(&mut glyf, 3);
    u16b(&mut glyf, 0);
    glyf.extend_from_slice(&[0x01; 4]);
    for dx in [100i16, 0, 400, 0] {
        p16(&mut glyf, dx);
    }
    for dy in [0i16, 700, 0, -700] {
        p16(&mut glyf, dy);
    }

    let mut loca = Vec::new();
    u16b(&mut loca, 0);
    u16b(&mut loca, 0);
    u16b(&mut loca, (glyf.len() / 2) as u16);

    let mut ser = vec![0x00, 0x47];
    for dx in [0i16, 0, 200, 200, 0, 200, 0, 0] {
        p16(&mut ser, dx);
    }
    ser.push(0x87);
    let mut g1 = Vec::new();
    u16b(&mut g1, 1);
    u16b(&mut g1, 10);
    u16b(&mut g1, ser.len() as u16);
    u16b(&mut g1, 0xA000);
    u16b(&mut g1, 0x4000);
    g1.extend_from_slice(&ser);
    if g1.len() % 2 != 0 {
        g1.push(0);
    }
    let mut gvar = Vec::new();
    u32b(&mut gvar, 0x0001_0000);
    u16b(&mut gvar, 1);
    u16b(&mut gvar, 0);
    u32b(&mut gvar, 0);
    u16b(&mut gvar, 2);
    u16b(&mut gvar, 0);
    u32b(&mut gvar, 26);
    u16b(&mut gvar, 0);
    u16b(&mut gvar, 0);
    u16b(&mut gvar, (g1.len() / 2) as u16);
    gvar.extend_from_slice(&g1);

    let mut cmap = Vec::new();
    u16b(&mut cmap, 0);
    u16b(&mut cmap, 1);
    u16b(&mut cmap, 3);
    u16b(&mut cmap, 1);
    u32b(&mut cmap, 12);
    u16b(&mut cmap, 4);
    u16b(&mut cmap, 32);
    u16b(&mut cmap, 0);
    u16b(&mut cmap, 4);
    u16b(&mut cmap, 4);
    u16b(&mut cmap, 1);
    u16b(&mut cmap, 0);
    u16b(&mut cmap, 0x41);
    u16b(&mut cmap, 0xFFFF);
    u16b(&mut cmap, 0);
    u16b(&mut cmap, 0x41);
    u16b(&mut cmap, 0xFFFF);
    p16(&mut cmap, -64);
    u16b(&mut cmap, 1);
    u32b(&mut cmap, 0);

    let mut name = Vec::new();
    let fam: Vec<u16> = "VarPdfTest".encode_utf16().collect();
    u16b(&mut name, 0);
    u16b(&mut name, 1);
    u16b(&mut name, 18);
    u16b(&mut name, 3);
    u16b(&mut name, 1);
    u16b(&mut name, 0x0409);
    u16b(&mut name, 1);
    u16b(&mut name, (fam.len() * 2) as u16);
    u16b(&mut name, 0);
    for u in fam {
        u16b(&mut name, u);
    }

    let mut os2 = Vec::new();
    u16b(&mut os2, 4);
    os2.resize(96, 0);
    let mut post = Vec::new();
    u32b(&mut post, 0x0003_0000);
    post.resize(32, 0);

    let tables: Vec<(&[u8; 4], Vec<u8>)> = vec![
        (b"OS/2", os2),
        (b"cmap", cmap),
        (b"fvar", fvar),
        (b"glyf", glyf),
        (b"gvar", gvar),
        (b"head", head),
        (b"hhea", hhea),
        (b"hmtx", hmtx),
        (b"loca", loca),
        (b"maxp", maxp),
        (b"name", name),
        (b"post", post),
    ];
    let mut out = Vec::new();
    u32b(&mut out, 0x0001_0000);
    u16b(&mut out, tables.len() as u16);
    u16b(&mut out, 128);
    u16b(&mut out, 3);
    u16b(&mut out, 64);
    let mut off = 12 + tables.len() * 16;
    let mut payload = Vec::new();
    for (tag, mut data) in tables {
        let len = data.len() as u32;
        while data.len() % 4 != 0 {
            data.push(0);
        }
        out.extend_from_slice(tag);
        u32b(&mut out, 0);
        u32b(&mut out, off as u32);
        u32b(&mut out, len);
        off += data.len();
        payload.extend_from_slice(&data);
    }
    out.extend_from_slice(&payload);
    out
}

mod pdfa2b_clamps_repeat;
mod renders_display_list;
