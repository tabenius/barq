// SPDX-License-Identifier: GPL-2.0-or-later
//! Encapsulated PostScript writer.
//!
//! EPS is what print shops and older RIPs still ask for. PostScript has no
//! alpha channel, so translucent colours are composited onto the background
//! here rather than silently losing their transparency at the printer.
//!
//! As in the PDF backend, the page is flipped once up front so the rest of the
//! file works in top-left, y-down coordinates.

use super::{background_shapes, num};
use crate::color::{Rgba, WHITE};
use crate::error::{BarqError, Result};
use crate::scene::{Item, Path, RasterImage, Scene, Seg, TextAnchor};
use crate::text::{escape_postscript, BaseFont};
use std::fmt::Write;

pub fn render(scene: &Scene) -> Result<String> {
    if scene.width <= 0.0 || scene.height <= 0.0 {
        return Err(BarqError::render("scene has zero size"));
    }

    // Everything is flattened against this, since PostScript cannot blend.
    let backdrop = scene
        .background
        .as_ref()
        .map(|p| p.average().over(WHITE))
        .unwrap_or(WHITE);

    let mut out = String::with_capacity(16 * 1024);
    let (w, h) = (scene.width, scene.height);

    out.push_str("%!PS-Adobe-3.0 EPSF-3.0\n");
    let _ = writeln!(
        out,
        "%%BoundingBox: 0 0 {} {}",
        w.ceil() as i64,
        h.ceil() as i64
    );
    let _ = writeln!(out, "%%HiResBoundingBox: 0 0 {} {}", num(w), num(h));
    out.push_str("%%Creator: barq\n");
    out.push_str("%%LanguageLevel: 2\n");
    out.push_str("%%Pages: 1\n");
    out.push_str("%%EndComments\n");

    // Short operator names keep the file compact; a barcode is thousands of
    // path operations.
    out.push_str("%%BeginProlog\n");
    out.push_str("/m {moveto} bind def\n");
    out.push_str("/l {lineto} bind def\n");
    out.push_str("/c {curveto} bind def\n");
    out.push_str("/h {closepath} bind def\n");
    out.push_str("/f {fill} bind def\n");
    out.push_str("/rgb {setrgbcolor} bind def\n");
    out.push_str("%%EndProlog\n");
    out.push_str("%%Page: 1 1\n");

    out.push_str("gsave\n");
    // Flip to a top-left origin with y growing downwards.
    let _ = writeln!(out, "0 {} translate 1 -1 scale", num(h));

    let mut ctx = Ctx {
        out: &mut out,
        backdrop,
        current: None,
    };

    if let Some(paint) = &scene.background {
        for (path, color) in background_shapes(paint, w, h) {
            ctx.fill_path(&path, color);
        }
    }

    if let Some(t) = scene.transform {
        let _ = writeln!(
            ctx.out,
            "gsave [{} {} {} {} {} {}] concat",
            num(t[0]),
            num(t[1]),
            num(t[2]),
            num(t[3]),
            num(t[4]),
            num(t[5])
        );
        ctx.current = None;
    }

    for item in &scene.items {
        ctx.item(item)?;
    }

    if scene.transform.is_some() {
        out.push_str("grestore\n");
    }

    out.push_str("grestore\nshowpage\n%%EOF\n");
    Ok(out)
}

struct Ctx<'a> {
    out: &'a mut String,
    backdrop: Rgba,
    current: Option<Rgba>,
}

impl Ctx<'_> {
    fn item(&mut self, item: &Item) -> Result<()> {
        match item {
            Item::Fill { path, color } => self.fill_path(path, *color),
            Item::Stroke { path, color, width } => {
                let c = color.over(self.backdrop);
                self.set_color(c);
                self.emit_path(path);
                let _ = writeln!(self.out, "{} setlinewidth stroke", num(*width));
            }
            Item::Image {
                x,
                y,
                w,
                h,
                image,
                clip,
            } => self.image(*x, *y, *w, *h, image, clip.as_ref())?,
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
                let width = font.measure(text, *size, *letter_spacing);
                let tx = match anchor {
                    TextAnchor::Start => *x,
                    TextAnchor::Middle => *x - width / 2.0,
                    TextAnchor::End => *x - width,
                };
                let c = color.over(self.backdrop);
                self.set_color(c);
                // The inner flip undoes the page flip so glyphs sit upright.
                let _ = writeln!(
                    self.out,
                    "gsave {} {} translate 1 -1 scale /{} findfont {} scalefont setfont 0 0 m",
                    num(tx),
                    num(*y),
                    font.postscript_name(),
                    num(*size)
                );
                if *letter_spacing != 0.0 {
                    let _ = writeln!(
                        self.out,
                        "{} 0 ({}) ashow grestore",
                        num(*letter_spacing),
                        escape_postscript(text)
                    );
                } else {
                    let _ = writeln!(self.out, "({}) show grestore", escape_postscript(text));
                }
                self.current = None;
            }
        }
        Ok(())
    }

    fn fill_path(&mut self, path: &Path, color: Rgba) {
        if color.is_transparent() || path.is_empty() {
            return;
        }
        self.set_color(color.over(self.backdrop));
        self.emit_path(path);
        self.out.push_str("f\n");
    }

    fn set_color(&mut self, c: Rgba) {
        if self.current == Some(c) {
            return;
        }
        self.current = Some(c);
        let [r, g, b] = c.to_rgb_f64();
        let _ = writeln!(self.out, "{r:.4} {g:.4} {b:.4} rgb");
    }

    fn emit_path(&mut self, path: &Path) {
        self.out.push_str("newpath\n");
        for sp in &path.subpaths {
            let _ = writeln!(self.out, "{} {} m", num(sp.start.x), num(sp.start.y));
            for seg in &sp.segs {
                match seg {
                    Seg::Line(p) => {
                        let _ = writeln!(self.out, "{} {} l", num(p.x), num(p.y));
                    }
                    Seg::Cubic(c1, c2, p) => {
                        let _ = writeln!(
                            self.out,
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
                self.out.push_str("h\n");
            }
        }
    }

    fn image(
        &mut self,
        x: f64,
        y: f64,
        w: f64,
        h: f64,
        img: &RasterImage,
        clip: Option<&Path>,
    ) -> Result<()> {
        let px = (img.width as usize) * (img.height as usize);
        if px == 0 || img.rgba.len() < px * 4 {
            return Err(BarqError::render("image buffer is shorter than its size"));
        }
        self.out.push_str("gsave\n");
        if let Some(c) = clip {
            self.emit_path(c);
            self.out.push_str("clip\n");
        }
        let _ = writeln!(
            self.out,
            "{} {} translate {} {} scale",
            num(x),
            num(y),
            num(w),
            num(h)
        );
        let _ = writeln!(self.out, "/DeviceRGB setcolorspace");
        // ImageMatrix [W 0 0 H 0 0] puts image row 0 at the top of the unit
        // square, which is what our y-down space expects.
        let _ = writeln!(
            self.out,
            "<< /ImageType 1 /Width {} /Height {} /BitsPerComponent 8 /Decode [0 1 0 1 0 1] \
             /ImageMatrix [{} 0 0 {} 0 0] /DataSource currentfile /ASCIIHexDecode filter >> image",
            img.width, img.height, img.width, img.height
        );

        // Flatten alpha against the backdrop, since PostScript has none.
        let mut line = 0usize;
        for chunk in img.rgba.chunks_exact(4) {
            let c = Rgba::rgba(chunk[0], chunk[1], chunk[2], chunk[3]).over(self.backdrop);
            let _ = write!(self.out, "{:02x}{:02x}{:02x}", c.r, c.g, c.b);
            line += 6;
            if line >= 78 {
                self.out.push('\n');
                line = 0;
            }
        }
        // ASCIIHexDecode needs an explicit end-of-data marker.
        self.out.push_str("\n>\ngrestore\n");
        self.current = None;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::{Paint, Stop, BLACK};
    use crate::scene::pt;

    fn sample() -> Scene {
        let mut s = Scene::new(120.0, 60.0);
        s.background = Some(Paint::solid(WHITE));
        s.fill(Path::rect(10.0, 10.0, 20.0, 20.0), BLACK);
        s.fill(Path::ellipse(60.0, 30.0, 10.0, 10.0), Rgba::rgb(200, 0, 0));
        s
    }

    #[test]
    fn header_declares_eps_and_a_bounding_box() {
        let eps = render(&sample()).unwrap();
        assert!(eps.starts_with("%!PS-Adobe-3.0 EPSF-3.0"));
        assert!(eps.contains("%%BoundingBox: 0 0 120 60"));
        assert!(eps.contains("%%HiResBoundingBox: 0 0 120 60"));
        assert!(eps.ends_with("%%EOF\n"));
    }

    #[test]
    fn bounding_box_is_rounded_up_so_nothing_is_clipped() {
        let eps = render(&Scene::new(10.2, 4.1)).unwrap();
        assert!(eps.contains("%%BoundingBox: 0 0 11 5"), "{eps}");
        assert!(eps.contains("%%HiResBoundingBox: 0 0 10.2 4.1"));
    }

    #[test]
    fn structure_is_balanced_and_ends_with_showpage() {
        let eps = render(&sample()).unwrap();
        assert_eq!(
            eps.matches("gsave").count(),
            eps.matches("grestore").count()
        );
        assert!(eps.contains("showpage"));
    }

    #[test]
    fn page_is_flipped_to_a_top_left_origin() {
        let eps = render(&sample()).unwrap();
        assert!(eps.contains("0 60 translate 1 -1 scale"));
    }

    #[test]
    fn paths_use_the_short_prolog_operators() {
        let eps = render(&sample()).unwrap();
        assert!(eps.contains("/m {moveto} bind def"));
        assert!(eps.contains(" m\n") && eps.contains(" l\n") && eps.contains(" c\n"));
        assert!(eps.contains("h\n") && eps.contains("f\n"));
    }

    #[test]
    fn repeated_fills_in_one_colour_set_it_only_once() {
        let mut s = Scene::new(50.0, 10.0);
        for i in 0..6 {
            s.fill(Path::rect(i as f64 * 5.0, 0.0, 4.0, 4.0), BLACK);
        }
        let eps = render(&s).unwrap();
        assert_eq!(eps.matches("0.0000 0.0000 0.0000 rgb").count(), 1);
    }

    #[test]
    fn translucency_is_composited_rather_than_dropped() {
        let mut s = Scene::new(10.0, 10.0);
        s.background = Some(Paint::solid(WHITE));
        s.fill(Path::rect(0.0, 0.0, 5.0, 5.0), Rgba::rgba(0, 0, 0, 128));
        let eps = render(&s).unwrap();
        // 50% black over white is mid grey, not black.
        assert!(!eps.contains("0.0000 0.0000 0.0000 rgb"), "{eps}");
        assert!(eps.contains("0.4980 0.4980 0.4980 rgb"), "{eps}");
    }

    #[test]
    fn text_flips_back_upright_and_uses_a_base13_font() {
        let mut s = Scene::new(100.0, 40.0);
        s.push(Item::Text {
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
        let eps = render(&s).unwrap();
        assert!(eps.contains("/Helvetica findfont 10 scalefont setfont"));
        assert!(eps.contains("1 -1 scale"));
        // Centred: 3 digits at 5.56 each → x = 50 - 8.34.
        assert!(eps.contains("41.66 30 translate"), "{eps}");
        assert!(eps.contains("(000) show"));
    }

    #[test]
    fn letter_spacing_switches_to_ashow() {
        let mut s = Scene::new(100.0, 40.0);
        s.push(Item::Text {
            x: 0.0,
            y: 20.0,
            text: "ABC".into(),
            family: "Helvetica".into(),
            size: 10.0,
            bold: true,
            anchor: TextAnchor::Start,
            color: BLACK,
            letter_spacing: 2.0,
        });
        let eps = render(&s).unwrap();
        assert!(eps.contains("/Helvetica-Bold findfont"));
        assert!(eps.contains("2 0 (ABC) ashow"), "{eps}");
    }

    #[test]
    fn text_delimiters_are_escaped() {
        let mut s = Scene::new(50.0, 20.0);
        s.push(Item::Text {
            x: 0.0,
            y: 10.0,
            text: "a(b)".into(),
            family: "Courier".into(),
            size: 8.0,
            bold: false,
            anchor: TextAnchor::Start,
            color: BLACK,
            letter_spacing: 0.0,
        });
        assert!(render(&s).unwrap().contains("(a\\(b\\)) show"));
    }

    #[test]
    fn images_are_emitted_as_hex_encoded_level_2_images() {
        let mut s = Scene::new(20.0, 20.0);
        s.background = Some(Paint::solid(WHITE));
        s.push(Item::Image {
            x: 2.0,
            y: 3.0,
            w: 16.0,
            h: 16.0,
            image: RasterImage {
                width: 2,
                height: 1,
                rgba: vec![255, 0, 0, 255, 0, 0, 255, 255],
            },
            clip: Some(Path::ellipse(10.0, 11.0, 8.0, 8.0)),
        });
        let eps = render(&s).unwrap();
        assert!(eps.contains("clip\n"));
        assert!(eps.contains("2 3 translate 16 16 scale"));
        assert!(eps.contains("/ImageMatrix [2 0 0 1 0 0]"));
        assert!(eps.contains("ASCIIHexDecode"));
        assert!(eps.contains("ff00000000ff"), "{eps}");
        assert!(eps.contains("\n>\n"), "missing end-of-data marker");
    }

    #[test]
    fn image_alpha_is_composited_onto_the_backdrop() {
        let mut s = Scene::new(10.0, 10.0);
        s.background = Some(Paint::solid(BLACK));
        s.push(Item::Image {
            x: 0.0,
            y: 0.0,
            w: 10.0,
            h: 10.0,
            image: RasterImage {
                width: 1,
                height: 1,
                // Fully transparent white should come out as the black backdrop.
                rgba: vec![255, 255, 255, 0],
            },
            clip: None,
        });
        let eps = render(&s).unwrap();
        assert!(eps.contains("\n000000\n"), "{eps}");
    }

    #[test]
    fn a_gradient_background_becomes_many_flat_bands() {
        let mut s = Scene::new(100.0, 100.0);
        s.background = Some(Paint::Radial {
            cx: 0.5,
            cy: 0.5,
            radius: 0.7,
            stops: vec![
                Stop {
                    at: 0.0,
                    color: WHITE,
                },
                Stop {
                    at: 1.0,
                    color: BLACK,
                },
            ],
        });
        let eps = render(&s).unwrap();
        assert!(eps.matches(" rgb\n").count() > 50);
    }

    #[test]
    fn rotation_is_applied_as_a_concatenated_matrix() {
        let mut s = sample();
        s.transform = Some([0.0, 1.0, -1.0, 0.0, 60.0, 0.0]);
        let eps = render(&s).unwrap();
        assert!(eps.contains("[0 1 -1 0 60 0] concat"));
    }

    #[test]
    fn strokes_set_a_line_width() {
        let mut s = Scene::new(10.0, 10.0);
        s.push(Item::Stroke {
            path: Path::polygon(&[pt(0.0, 0.0), pt(9.0, 0.0), pt(0.0, 9.0)]),
            color: BLACK,
            width: 1.5,
        });
        assert!(render(&s).unwrap().contains("1.5 setlinewidth stroke"));
    }

    #[test]
    fn a_zero_sized_scene_is_an_error() {
        assert!(render(&Scene::new(10.0, 0.0)).is_err());
    }
}
