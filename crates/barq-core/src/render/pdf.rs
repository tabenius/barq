// SPDX-License-Identifier: GPL-2.0-or-later
//! PDF 1.7 writer.
//!
//! Hand-written rather than delegated to a PDF crate: the scene only needs
//! filled paths, clipped images and base-14 text, and writing those directly
//! keeps the output byte-for-byte predictable and dependency-light.
//!
//! PDF's user space has its origin at the bottom-left with y growing upwards.
//! The content stream opens with a flip so the rest of this file can use the
//! same top-left, y-down coordinates as every other backend.

use super::{background_shapes, num};
use crate::color::Rgba;
use crate::error::{BarqError, Result};
use crate::scene::{Item, Path, RasterImage, Scene, Seg, TextAnchor};
use crate::text::{escape_postscript, BaseFont};
use flate2::write::ZlibEncoder;
use flate2::Compression;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::Write as _;

pub fn render(scene: &Scene) -> Result<Vec<u8>> {
    if scene.width <= 0.0 || scene.height <= 0.0 {
        return Err(BarqError::render("scene has zero size"));
    }

    let mut ctx = Content::new(scene.height);
    ctx.build(scene);

    let mut doc = Document::new();

    // Object 1 is the catalog, 2 the page tree, 3 the page; the rest follow.
    let catalog = doc.reserve();
    let pages = doc.reserve();
    let page = doc.reserve();

    let contents = doc.add_stream(ctx.stream.as_bytes(), &[]);

    let mut font_res = String::new();
    for (name, font) in &ctx.fonts {
        let id = doc.add_dict(&format!(
            "/Type/Font/Subtype/Type1/BaseFont/{}/Encoding/WinAnsiEncoding",
            font.postscript_name()
        ));
        let _ = write!(font_res, "{name} {id} 0 R");
    }

    let mut xobj_res = String::new();
    for (name, img) in &ctx.images {
        let id = doc.add_image(img)?;
        let _ = write!(xobj_res, "{name} {id} 0 R");
    }

    let mut gs_res = String::new();
    for (name, alpha) in &ctx.alphas {
        let a = *alpha as f64 / 255.0;
        let id = doc.add_dict(&format!("/Type/ExtGState/ca {a:.4}/CA {a:.4}",));
        let _ = write!(gs_res, "{name} {id} 0 R");
    }

    let mut resources = String::from("<<");
    if !font_res.is_empty() {
        let _ = write!(resources, "/Font<<{font_res}>>");
    }
    if !xobj_res.is_empty() {
        let _ = write!(resources, "/XObject<<{xobj_res}>>");
    }
    if !gs_res.is_empty() {
        let _ = write!(resources, "/ExtGState<<{gs_res}>>");
    }
    resources.push_str("/ProcSet[/PDF/Text/ImageC/ImageB]>>");

    doc.set(catalog, format!("<</Type/Catalog/Pages {pages} 0 R>>"));
    doc.set(pages, format!("<</Type/Pages/Kids[{page} 0 R]/Count 1>>"));
    doc.set(
        page,
        format!(
            "<</Type/Page/Parent {pages} 0 R/MediaBox[0 0 {} {}]/Resources {resources}/Contents {contents} 0 R>>",
            num(scene.width),
            num(scene.height)
        ),
    );

    Ok(doc.finish(catalog))
}

// ---------------------------------------------------------------------------
// content stream
// ---------------------------------------------------------------------------

struct Content {
    stream: String,
    height: f64,
    fonts: BTreeMap<String, BaseFont>,
    images: Vec<(String, RasterImage)>,
    alphas: BTreeMap<String, u8>,
    current_fill: Option<Rgba>,
    current_alpha: Option<u8>,
}

impl Content {
    fn new(height: f64) -> Self {
        Self {
            stream: String::new(),
            height,
            fonts: BTreeMap::new(),
            images: Vec::new(),
            alphas: BTreeMap::new(),
            current_fill: None,
            current_alpha: None,
        }
    }

    fn build(&mut self, scene: &Scene) {
        // Flip to top-left origin with y growing downwards.
        let _ = writeln!(self.stream, "1 0 0 -1 0 {} cm", num(self.height));

        if let Some(paint) = &scene.background {
            for (path, color) in background_shapes(paint, scene.width, scene.height) {
                self.fill_path(&path, color);
            }
        }

        if let Some(t) = scene.transform {
            let _ = writeln!(
                self.stream,
                "q {} {} {} {} {} {} cm",
                num(t[0]),
                num(t[1]),
                num(t[2]),
                num(t[3]),
                num(t[4]),
                num(t[5])
            );
        }

        for item in &scene.items {
            self.item(item);
        }

        if scene.transform.is_some() {
            self.stream.push_str("Q\n");
        }
    }

    fn item(&mut self, item: &Item) {
        match item {
            Item::Fill { path, color } => self.fill_path(path, *color),
            Item::Stroke { path, color, width } => {
                self.set_alpha(color.a);
                let [r, g, b] = color.to_rgb_f64();
                let _ = writeln!(self.stream, "{r:.4} {g:.4} {b:.4} RG {} w", num(*width));
                self.emit_path(path);
                self.stream.push_str("S\n");
                // Stroke colour is separate state from fill colour; the cached
                // fill colour is still valid.
            }
            Item::Image {
                x,
                y,
                w,
                h,
                image,
                clip,
            } => {
                let name = format!("/Im{}", self.images.len());
                self.images.push((name.clone(), image.clone()));
                self.stream.push_str("q\n");
                if let Some(c) = clip {
                    self.emit_path(c);
                    self.stream.push_str("W n\n");
                }
                // An image XObject fills the unit square with its top row at
                // v = 1, so the negative d term flips it back under our y-down
                // page transform.
                let _ = writeln!(
                    self.stream,
                    "{} 0 0 {} {} {} cm {name} Do Q",
                    num(*w),
                    num(-*h),
                    num(*x),
                    num(*y + *h)
                );
                self.current_fill = None;
                self.current_alpha = None;
            }
            Item::Text {
                x,
                y,
                text,
                family,
                size,
                bold,
                anchor,
                color,
                letter_spacing,
            } => {
                let font = BaseFont::resolve(family, *bold);
                let name = format!("/F{}", font as usize);
                self.fonts.insert(name.clone(), font);

                let width = font.measure(text, *size, *letter_spacing);
                let tx = match anchor {
                    TextAnchor::Start => *x,
                    TextAnchor::Middle => *x - width / 2.0,
                    TextAnchor::End => *x - width,
                };

                self.set_alpha(color.a);
                let [r, g, b] = color.to_rgb_f64();
                // `1 0 0 -1` in the text matrix undoes the page flip so glyphs
                // are upright; without it the type would be mirrored.
                let _ = writeln!(
                    self.stream,
                    "BT {name} {} Tf {r:.4} {g:.4} {b:.4} rg {} Tc 1 0 0 -1 {} {} Tm ({}) Tj ET",
                    num(*size),
                    num(*letter_spacing),
                    num(tx),
                    num(*y),
                    escape_postscript(text)
                );
                self.current_fill = None;
            }
        }
    }

    fn fill_path(&mut self, path: &Path, color: Rgba) {
        if color.is_transparent() || path.is_empty() {
            return;
        }
        self.set_alpha(color.a);
        if self.current_fill != Some(color) {
            let [r, g, b] = color.to_rgb_f64();
            let _ = writeln!(self.stream, "{r:.4} {g:.4} {b:.4} rg");
            self.current_fill = Some(color);
        }
        self.emit_path(path);
        // `f` is the non-zero winding fill, which is what makes a reverse-wound
        // subpath punch a hole (the finder rings rely on this).
        self.stream.push_str("f\n");
    }

    fn set_alpha(&mut self, a: u8) {
        if self.current_alpha == Some(a) {
            return;
        }
        self.current_alpha = Some(a);
        if a == 255 {
            // Reuse a single fully-opaque state rather than emitting none, so
            // the stream never inherits a translucent state from earlier.
            let name = "/GS255".to_string();
            self.alphas.insert(name.clone(), 255);
            let _ = writeln!(self.stream, "{name} gs");
        } else {
            let name = format!("/GS{a}");
            self.alphas.insert(name.clone(), a);
            let _ = writeln!(self.stream, "{name} gs");
        }
    }

    fn emit_path(&mut self, path: &Path) {
        for sp in &path.subpaths {
            let _ = writeln!(self.stream, "{} {} m", num(sp.start.x), num(sp.start.y));
            for seg in &sp.segs {
                match seg {
                    Seg::Line(p) => {
                        let _ = writeln!(self.stream, "{} {} l", num(p.x), num(p.y));
                    }
                    Seg::Cubic(c1, c2, p) => {
                        let _ = writeln!(
                            self.stream,
                            "{} {} {} {} {} {} c",
                            num(c1.x),
                            num(c1.y),
                            num(c2.x),
                            num(c2.y),
                            num(p.x),
                            num(p.y)
                        );
                    }
                }
            }
            if sp.closed {
                self.stream.push_str("h\n");
            }
        }
    }
}

// ---------------------------------------------------------------------------
// document assembly
// ---------------------------------------------------------------------------

struct Document {
    /// Serialised body of each object, indexed from 1.
    objects: Vec<Option<Vec<u8>>>,
}

impl Document {
    fn new() -> Self {
        Self {
            objects: Vec::new(),
        }
    }

    /// Allocate an object number to be filled in later.
    fn reserve(&mut self) -> usize {
        self.objects.push(None);
        self.objects.len()
    }

    fn set(&mut self, id: usize, body: String) {
        self.objects[id - 1] = Some(body.into_bytes());
    }

    fn add_dict(&mut self, dict: &str) -> usize {
        let id = self.reserve();
        self.set(id, format!("<<{dict}>>"));
        id
    }

    fn add_stream(&mut self, data: &[u8], extra_dict: &[(&str, String)]) -> usize {
        let compressed = deflate(data);
        let mut dict = format!("<</Length {}/Filter/FlateDecode", compressed.len());
        for (k, v) in extra_dict {
            let _ = write!(dict, "{k} {v}");
        }
        dict.push_str(">>");

        let id = self.reserve();
        let mut body = dict.into_bytes();
        body.extend_from_slice(b"\nstream\n");
        body.extend_from_slice(&compressed);
        body.extend_from_slice(b"\nendstream");
        self.objects[id - 1] = Some(body);
        id
    }

    fn add_image(&mut self, img: &RasterImage) -> Result<usize> {
        if img.width == 0 || img.height == 0 {
            return Err(BarqError::render("image has zero size"));
        }
        let px = (img.width as usize) * (img.height as usize);
        if img.rgba.len() < px * 4 {
            return Err(BarqError::render("image buffer is shorter than its size"));
        }

        let mut rgb = Vec::with_capacity(px * 3);
        let mut alpha = Vec::with_capacity(px);
        let mut has_alpha = false;
        for chunk in img.rgba.chunks_exact(4) {
            rgb.extend_from_slice(&chunk[0..3]);
            alpha.push(chunk[3]);
            has_alpha |= chunk[3] != 255;
        }

        let smask = if has_alpha {
            let id = self.add_stream(
                &alpha,
                &[
                    ("/Type", "/XObject".into()),
                    ("/Subtype", "/Image".into()),
                    ("/Width", img.width.to_string()),
                    ("/Height", img.height.to_string()),
                    ("/ColorSpace", "/DeviceGray".into()),
                    ("/BitsPerComponent", "8".into()),
                ],
            );
            Some(id)
        } else {
            None
        };

        let mut extra: Vec<(&str, String)> = vec![
            ("/Type", "/XObject".into()),
            ("/Subtype", "/Image".into()),
            ("/Width", img.width.to_string()),
            ("/Height", img.height.to_string()),
            ("/ColorSpace", "/DeviceRGB".into()),
            ("/BitsPerComponent", "8".into()),
        ];
        let smask_ref;
        if let Some(id) = smask {
            smask_ref = format!("{id} 0 R");
            extra.push(("/SMask", smask_ref));
        }
        Ok(self.add_stream(&rgb, &extra))
    }

    fn finish(self, catalog: usize) -> Vec<u8> {
        let mut out = Vec::with_capacity(8192);
        out.extend_from_slice(b"%PDF-1.7\n");
        // A comment of high bytes marks the file as binary for transfer tools.
        out.extend_from_slice(b"%\xE2\xE3\xCF\xD3\n");

        let mut offsets = Vec::with_capacity(self.objects.len());
        for (i, obj) in self.objects.iter().enumerate() {
            offsets.push(out.len());
            let body = obj.as_deref().unwrap_or(b"null");
            out.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
            out.extend_from_slice(body);
            out.extend_from_slice(b"\nendobj\n");
        }

        let xref_at = out.len();
        let count = self.objects.len() + 1;
        out.extend_from_slice(format!("xref\n0 {count}\n").as_bytes());
        out.extend_from_slice(b"0000000000 65535 f \n");
        for off in &offsets {
            out.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(
            format!("trailer\n<</Size {count}/Root {catalog} 0 R>>\nstartxref\n{xref_at}\n%%EOF\n")
                .as_bytes(),
        );
        out
    }
}

fn deflate(data: &[u8]) -> Vec<u8> {
    let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
    // Writing to a Vec is infallible; the encoder only fails on the sink.
    let _ = enc.write_all(data);
    enc.finish().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::{Paint, Stop, BLACK, WHITE};
    use crate::scene::{pt, TextAnchor};

    fn sample_scene() -> Scene {
        let mut s = Scene::new(120.0, 60.0);
        s.background = Some(Paint::solid(WHITE));
        s.fill(Path::rect(10.0, 10.0, 20.0, 20.0), BLACK);
        s.fill(Path::ellipse(60.0, 30.0, 10.0, 10.0), Rgba::rgb(200, 0, 0));
        s
    }

    fn as_str(bytes: &[u8]) -> String {
        String::from_utf8_lossy(bytes).into_owned()
    }

    #[test]
    fn output_has_a_pdf_header_and_trailer() {
        let pdf = render(&sample_scene()).unwrap();
        assert!(pdf.starts_with(b"%PDF-1.7"));
        let text = as_str(&pdf);
        assert!(text.ends_with("%%EOF\n"));
        assert!(text.contains("/Type/Catalog"));
        assert!(text.contains("/Type/Pages"));
        assert!(text.contains("/Type/Page"));
    }

    #[test]
    fn media_box_matches_the_scene_size() {
        let pdf = as_str(&render(&sample_scene()).unwrap());
        assert!(pdf.contains("/MediaBox[0 0 120 60]"), "{pdf}");
    }

    /// Byte offset of the last occurrence of `needle`.
    ///
    /// The trailer must be located in the raw bytes: a PDF contains a binary
    /// marker and a compressed stream, so offsets into a lossy UTF-8 view of it
    /// do not correspond to the offsets the xref table records.
    fn rfind_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
        haystack.windows(needle.len()).rposition(|w| w == needle)
    }

    #[test]
    fn xref_offsets_point_at_real_object_headers() {
        let pdf = render(&sample_scene()).unwrap();

        let sx = rfind_bytes(&pdf, b"startxref\n").expect("no startxref");
        let tail = as_str(&pdf[sx..]);
        let xref_at: usize = tail.lines().nth(1).unwrap().trim().parse().unwrap();
        assert_eq!(&pdf[xref_at..xref_at + 4], b"xref");

        // Every entry must land on "<n> 0 obj".
        let table = as_str(&pdf[xref_at..]);
        for (i, line) in table
            .lines()
            .skip(3) // "xref", the "0 N" header, then the free entry
            .take_while(|l| l.ends_with(" n "))
            .enumerate()
        {
            let off: usize = line.split_whitespace().next().unwrap().parse().unwrap();
            let expect = format!("{} 0 obj", i + 1);
            assert!(
                pdf[off..].starts_with(expect.as_bytes()),
                "object {} offset {off} points at {:?}",
                i + 1,
                as_str(&pdf[off..(off + 20).min(pdf.len())])
            );
        }
    }

    #[test]
    fn the_page_flip_puts_the_origin_top_left() {
        let pdf = as_str(&render(&sample_scene()).unwrap());
        // Content is compressed, so check the uncompressed stream directly.
        let mut c = Content::new(60.0);
        c.build(&sample_scene());
        assert!(c.stream.starts_with("1 0 0 -1 0 60 cm"), "{}", c.stream);
        let _ = pdf;
    }

    #[test]
    fn paths_emit_move_line_curve_and_close_operators() {
        let mut c = Content::new(100.0);
        let mut p = Path::rect(0.0, 0.0, 5.0, 5.0);
        p.extend(Path::ellipse(20.0, 20.0, 4.0, 4.0));
        c.fill_path(&p, BLACK);
        assert!(c.stream.contains(" m\n"));
        assert!(c.stream.contains(" l\n"));
        assert!(c.stream.contains(" c\n"));
        assert!(c.stream.contains("h\n"));
        assert!(c.stream.contains("f\n"));
    }

    #[test]
    fn repeated_fills_in_one_colour_set_it_only_once() {
        let mut c = Content::new(100.0);
        for i in 0..5 {
            c.fill_path(&Path::rect(i as f64, 0.0, 1.0, 1.0), BLACK);
        }
        assert_eq!(c.stream.matches("0.0000 0.0000 0.0000 rg").count(), 1);
    }

    #[test]
    fn translucent_fills_allocate_an_ext_gstate() {
        let mut s = Scene::new(10.0, 10.0);
        s.fill(Path::rect(0.0, 0.0, 5.0, 5.0), Rgba::rgba(0, 0, 0, 128));
        let pdf = as_str(&render(&s).unwrap());
        assert!(pdf.contains("/Type/ExtGState"));
        assert!(pdf.contains("/ca 0.5020"), "{pdf}");
    }

    #[test]
    fn text_uses_a_base14_font_and_needs_no_embedding() {
        let mut s = Scene::new(100.0, 40.0);
        s.push(Item::Text {
            x: 50.0,
            y: 30.0,
            text: "5901234123457".into(),
            family: "Helvetica".into(),
            size: 12.0,
            bold: false,
            anchor: TextAnchor::Middle,
            color: BLACK,
            letter_spacing: 0.0,
        });
        let pdf = as_str(&render(&s).unwrap());
        assert!(pdf.contains("/BaseFont/Helvetica"));
        assert!(pdf.contains("/Encoding/WinAnsiEncoding"));
        // No font file streams.
        assert!(!pdf.contains("/FontFile"));
    }

    #[test]
    fn centred_text_is_offset_by_half_its_measured_width() {
        let mut c = Content::new(40.0);
        c.item(&Item::Text {
            x: 50.0,
            y: 30.0,
            text: "000".into(),
            family: "Helvetica".into(),
            size: 10.0,
            bold: false,
            anchor: TextAnchor::Middle,
            color: BLACK,
            letter_spacing: 0.0,
        });
        // Three digits at 556/1000 em, size 10 → 16.68 wide, so x = 50 - 8.34.
        assert!(c.stream.contains("1 0 0 -1 41.66 30 Tm"), "{}", c.stream);
    }

    #[test]
    fn text_special_characters_are_escaped() {
        let mut c = Content::new(40.0);
        c.item(&Item::Text {
            x: 0.0,
            y: 0.0,
            text: "a(b)c".into(),
            family: "Helvetica".into(),
            size: 10.0,
            bold: false,
            anchor: TextAnchor::Start,
            color: BLACK,
            letter_spacing: 0.0,
        });
        assert!(c.stream.contains("(a\\(b\\)c) Tj"), "{}", c.stream);
    }

    #[test]
    fn opaque_images_have_no_soft_mask_and_translucent_ones_do() {
        let opaque = RasterImage {
            width: 2,
            height: 2,
            rgba: vec![255; 16],
        };
        let mut translucent = opaque.clone();
        translucent.rgba[3] = 0;

        let mk = |img: RasterImage| {
            let mut s = Scene::new(10.0, 10.0);
            s.push(Item::Image {
                x: 0.0,
                y: 0.0,
                w: 10.0,
                h: 10.0,
                image: img,
                clip: None,
            });
            as_str(&render(&s).unwrap())
        };
        assert!(!mk(opaque).contains("/SMask"));
        assert!(mk(translucent).contains("/SMask"));
    }

    #[test]
    fn clipped_images_emit_a_clip_before_the_draw() {
        let mut s = Scene::new(10.0, 10.0);
        s.push(Item::Image {
            x: 0.0,
            y: 0.0,
            w: 10.0,
            h: 10.0,
            image: RasterImage {
                width: 1,
                height: 1,
                rgba: vec![0, 0, 0, 255],
            },
            clip: Some(Path::ellipse(5.0, 5.0, 5.0, 5.0)),
        });
        let mut c = Content::new(10.0);
        c.build(&s);
        let clip_at = c.stream.find("W n").expect("no clip emitted");
        let draw_at = c.stream.find("Do").expect("no image drawn");
        assert!(clip_at < draw_at);
    }

    #[test]
    fn a_rotation_transform_is_wrapped_in_save_restore() {
        let mut s = sample_scene();
        s.transform = Some([0.0, 1.0, -1.0, 0.0, 60.0, 0.0]);
        let mut c = Content::new(60.0);
        c.build(&s);
        assert!(c.stream.contains("q 0 1 -1 0 60 0 cm"));
        assert!(c.stream.trim_end().ends_with('Q'));
    }

    #[test]
    fn a_gradient_background_becomes_many_flat_bands() {
        let mut s = Scene::new(100.0, 100.0);
        s.background = Some(Paint::Linear {
            angle: 30.0,
            stops: vec![
                Stop {
                    at: 0.0,
                    color: BLACK,
                },
                Stop {
                    at: 1.0,
                    color: WHITE,
                },
            ],
        });
        let mut c = Content::new(100.0);
        c.build(&s);
        let colour_changes = c.stream.matches(" rg\n").count();
        assert!(colour_changes > 50, "only {colour_changes} bands emitted");
    }

    #[test]
    fn a_zero_sized_scene_is_an_error() {
        assert!(render(&Scene::new(0.0, 10.0)).is_err());
    }

    #[test]
    fn strokes_emit_a_stroke_operator() {
        let mut s = Scene::new(10.0, 10.0);
        s.push(Item::Stroke {
            path: Path::polygon(&[pt(0.0, 0.0), pt(9.0, 0.0), pt(0.0, 9.0)]),
            color: BLACK,
            width: 1.5,
        });
        let mut c = Content::new(10.0);
        c.build(&s);
        assert!(c.stream.contains("1.5 w"));
        assert!(c.stream.contains("S\n"));
    }
}
