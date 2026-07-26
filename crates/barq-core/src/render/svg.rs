// SPDX-License-Identifier: GPL-2.0-or-later
//! SVG writer.
//!
//! Also the input to the rasterisers, so anything expressible here shows up
//! unchanged in PNG, WebP and GIF.

use super::num;
use crate::color::{Paint, Rgba};
use crate::scene::{Item, Path, Scene, Seg, TextAnchor};
use base64::Engine;
use std::fmt::Write;

pub fn render(scene: &Scene) -> String {
    let mut defs = String::new();
    let mut body = String::new();
    let mut next_id = 0usize;

    // Background sits under the item transform so a gradient keeps its
    // orientation regardless of how the symbol is rotated.
    if let Some(paint) = &scene.background {
        let fill = paint_fill(paint, &mut defs, &mut next_id);
        let _ = write!(
            body,
            r#"<rect width="{}" height="{}" fill="{}"/>"#,
            num(scene.width),
            num(scene.height),
            fill
        );
    }

    let mut inner = String::new();
    for item in &scene.items {
        write_item(&mut inner, item, &mut defs, &mut next_id);
    }

    if let Some(t) = scene.transform {
        let _ = write!(
            body,
            r#"<g transform="matrix({} {} {} {} {} {})">{inner}</g>"#,
            num(t[0]),
            num(t[1]),
            num(t[2]),
            num(t[3]),
            num(t[4]),
            num(t[5])
        );
    } else {
        body.push_str(&inner);
    }

    let defs_block = if defs.is_empty() {
        String::new()
    } else {
        format!("<defs>{defs}</defs>")
    };

    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="{w}" height="{h}" viewBox="0 0 {w} {h}">{defs_block}{body}</svg>"#,
        w = num(scene.width),
        h = num(scene.height),
    )
}

fn write_item(out: &mut String, item: &Item, defs: &mut String, next_id: &mut usize) {
    match item {
        Item::Fill { path, color } => {
            let _ = write!(
                out,
                r#"<path d="{}" fill="{}"{}/>"#,
                path_data(path),
                color.to_hex_rgb(),
                alpha_attr("fill-opacity", *color)
            );
        }
        Item::Stroke { path, color, width } => {
            let _ = write!(
                out,
                r#"<path d="{}" fill="none" stroke="{}" stroke-width="{}"{}/>"#,
                path_data(path),
                color.to_hex_rgb(),
                num(*width),
                alpha_attr("stroke-opacity", *color)
            );
        }
        Item::Image {
            x,
            y,
            w,
            h,
            image,
            clip,
        } => {
            let clip_attr = match clip {
                Some(p) => {
                    let id = format!("c{next_id}");
                    *next_id += 1;
                    let _ = write!(
                        defs,
                        r#"<clipPath id="{id}"><path d="{}"/></clipPath>"#,
                        path_data(p)
                    );
                    format!(r#" clip-path="url(#{id})""#)
                }
                None => String::new(),
            };
            let png = encode_png(image);
            let b64 = base64::engine::general_purpose::STANDARD.encode(png);
            let _ = write!(
                out,
                r#"<image x="{}" y="{}" width="{}" height="{}"{clip_attr} preserveAspectRatio="none" xlink:href="data:image/png;base64,{b64}"/>"#,
                num(*x),
                num(*y),
                num(*w),
                num(*h)
            );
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
            let anchor = match anchor {
                TextAnchor::Start => "start",
                TextAnchor::Middle => "middle",
                TextAnchor::End => "end",
            };
            let weight = if *bold { r#" font-weight="bold""# } else { "" };
            let tracking = if *letter_spacing == 0.0 {
                String::new()
            } else {
                format!(r#" letter-spacing="{}""#, num(*letter_spacing))
            };
            let _ = write!(
                out,
                r#"<text x="{}" y="{}" font-family="{}" font-size="{}"{weight} text-anchor="{anchor}"{tracking} fill="{}" xml:space="preserve">{}</text>"#,
                num(*x),
                num(*y),
                escape_attr(family),
                num(*size),
                color.to_hex_rgb(),
                escape_text(text)
            );
        }
    }
}

fn alpha_attr(name: &str, c: Rgba) -> String {
    if c.is_opaque() {
        String::new()
    } else {
        format!(r#" {name}="{}""#, num(c.a as f64 / 255.0))
    }
}

/// Emit `fill` for a paint, registering a gradient in `defs` when needed.
fn paint_fill(paint: &Paint, defs: &mut String, next_id: &mut usize) -> String {
    match paint {
        Paint::Solid { color } => {
            if color.is_opaque() {
                color.to_hex_rgb()
            } else {
                // rgba() keeps the alpha on the fill itself, so callers do not
                // have to thread a separate opacity attribute through.
                format!(
                    "rgba({},{},{},{})",
                    color.r,
                    color.g,
                    color.b,
                    num(color.a as f64 / 255.0)
                )
            }
        }
        Paint::Linear { angle, stops } => {
            let id = format!("g{next_id}");
            *next_id += 1;
            // Match Paint::sample: the axis runs through the box centre and is
            // normalised so the gradient always spans the full box.
            let rad = (*angle as f64).to_radians();
            let (dx, dy) = (rad.cos(), rad.sin());
            let extent = dx.abs() + dy.abs();
            let (hx, hy) = (dx * extent / 2.0, dy * extent / 2.0);
            let _ = write!(
                defs,
                r#"<linearGradient id="{id}" x1="{}" y1="{}" x2="{}" y2="{}">{}</linearGradient>"#,
                num(0.5 - hx),
                num(0.5 - hy),
                num(0.5 + hx),
                num(0.5 + hy),
                stop_tags(stops)
            );
            format!("url(#{id})")
        }
        Paint::Radial {
            cx,
            cy,
            radius,
            stops,
        } => {
            let id = format!("g{next_id}");
            *next_id += 1;
            let _ = write!(
                defs,
                r#"<radialGradient id="{id}" cx="{}" cy="{}" r="{}">{}</radialGradient>"#,
                num(*cx as f64),
                num(*cy as f64),
                num(*radius as f64),
                stop_tags(stops)
            );
            format!("url(#{id})")
        }
        // SVG 1.1 has no conic gradient; approximate with a fine linear sweep
        // so the file stays valid everywhere rather than rendering nothing.
        Paint::Conic { stops, .. } => {
            let id = format!("g{next_id}");
            *next_id += 1;
            let _ = write!(
                defs,
                r#"<linearGradient id="{id}" x1="0" y1="0" x2="1" y2="1">{}</linearGradient>"#,
                stop_tags(stops)
            );
            format!("url(#{id})")
        }
    }
}

fn stop_tags(stops: &[crate::color::Stop]) -> String {
    let mut s = String::new();
    for stop in stops {
        let _ = write!(
            s,
            r#"<stop offset="{}" stop-color="{}"{}/>"#,
            num(stop.at as f64),
            stop.color.to_hex_rgb(),
            if stop.color.is_opaque() {
                String::new()
            } else {
                format!(r#" stop-opacity="{}""#, num(stop.color.a as f64 / 255.0))
            }
        );
    }
    s
}

pub(crate) fn path_data(path: &Path) -> String {
    let mut d = String::with_capacity(path.subpaths.len() * 48);
    for sp in &path.subpaths {
        let _ = write!(d, "M{} {}", num(sp.start.x), num(sp.start.y));
        for seg in &sp.segs {
            match seg {
                Seg::Line(p) => {
                    let _ = write!(d, "L{} {}", num(p.x), num(p.y));
                }
                Seg::Cubic(c1, c2, p) => {
                    let _ = write!(
                        d,
                        "C{} {} {} {} {} {}",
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
            d.push('Z');
        }
    }
    d
}

/// PNG is the only raster format every SVG consumer must support.
fn encode_png(img: &crate::scene::RasterImage) -> Vec<u8> {
    let mut buf = std::io::Cursor::new(Vec::new());
    let encoded = image::RgbaImage::from_raw(img.width, img.height, img.rgba.clone())
        .map(image::DynamicImage::ImageRgba8)
        .and_then(|d| d.write_to(&mut buf, image::ImageFormat::Png).ok());
    if encoded.is_none() {
        return Vec::new();
    }
    buf.into_inner()
}

fn escape_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(c),
        }
    }
    out
}

fn escape_attr(s: &str) -> String {
    let mut out = escape_text(s);
    out = out.replace('"', "&quot;");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::{Stop, BLACK, WHITE};
    use crate::scene::{pt, RasterImage};

    fn scene_with(items: Vec<Item>) -> Scene {
        let mut s = Scene::new(100.0, 50.0);
        s.items = items;
        s
    }

    #[test]
    fn output_is_a_well_formed_svg_root() {
        let svg = render(&scene_with(vec![]));
        assert!(svg.starts_with("<svg xmlns=\"http://www.w3.org/2000/svg\""));
        assert!(svg.ends_with("</svg>"));
        assert!(svg.contains(r#"viewBox="0 0 100 50""#));
    }

    #[test]
    fn path_data_covers_lines_curves_and_closing() {
        let mut p = Path::rect(0.0, 0.0, 2.0, 2.0);
        p.extend(Path::ellipse(5.0, 5.0, 1.0, 1.0));
        let d = path_data(&p);
        assert!(d.starts_with('M'));
        assert!(d.contains('L') && d.contains('C') && d.contains('Z'));
        // Two subpaths → two move commands.
        assert_eq!(d.matches('M').count(), 2);
    }

    #[test]
    fn opaque_fills_omit_the_opacity_attribute() {
        let svg = render(&scene_with(vec![Item::Fill {
            path: Path::rect(0.0, 0.0, 1.0, 1.0),
            color: BLACK,
        }]));
        assert!(svg.contains(r##"fill="#000000""##));
        assert!(!svg.contains("fill-opacity"));
    }

    #[test]
    fn translucent_fills_carry_an_opacity_attribute() {
        let svg = render(&scene_with(vec![Item::Fill {
            path: Path::rect(0.0, 0.0, 1.0, 1.0),
            color: Rgba::rgba(0, 0, 0, 128),
        }]));
        assert!(svg.contains(r#"fill-opacity="0.502""#), "{svg}");
    }

    #[test]
    fn linear_gradient_axis_matches_the_paint_sampler() {
        let mut s = Scene::new(10.0, 10.0);
        s.background = Some(Paint::Linear {
            angle: 0.0,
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
        let svg = render(&s);
        // Angle 0 runs left to right across the full box.
        assert!(svg.contains(r#"x1="0" y1="0.5" x2="1" y2="0.5""#), "{svg}");

        s.background = Some(Paint::Linear {
            angle: 45.0,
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
        let svg = render(&s);
        assert!(svg.contains(r#"x1="0" y1="0" x2="1" y2="1""#), "{svg}");
    }

    #[test]
    fn transform_wraps_items_but_not_the_background() {
        let mut s = scene_with(vec![Item::Fill {
            path: Path::rect(0.0, 0.0, 1.0, 1.0),
            color: BLACK,
        }]);
        s.background = Some(Paint::solid(WHITE));
        s.transform = Some([0.0, 1.0, -1.0, 0.0, 50.0, 0.0]);
        let svg = render(&s);
        let g_at = svg.find("<g transform=").unwrap();
        let rect_at = svg.find("<rect").unwrap();
        assert!(rect_at < g_at, "background must be drawn before the group");
        assert!(svg.contains("matrix(0 1 -1 0 50 0)"));
    }

    #[test]
    fn text_is_escaped_and_anchored() {
        let svg = render(&scene_with(vec![Item::Text {
            x: 10.0,
            y: 20.0,
            text: "A&B<C>".into(),
            family: "Helvetica, \"Arial\"".into(),
            size: 12.0,
            bold: true,
            anchor: TextAnchor::Middle,
            color: BLACK,
            letter_spacing: 1.5,
        }]));
        assert!(svg.contains("A&amp;B&lt;C&gt;"));
        assert!(svg.contains(r#"text-anchor="middle""#));
        assert!(svg.contains(r#"font-weight="bold""#));
        assert!(svg.contains(r#"letter-spacing="1.5""#));
        assert!(svg.contains("&quot;Arial&quot;"), "{svg}");
    }

    #[test]
    fn images_are_inlined_as_png_data_uris_with_a_clip() {
        let svg = render(&scene_with(vec![Item::Image {
            x: 1.0,
            y: 2.0,
            w: 8.0,
            h: 8.0,
            image: RasterImage {
                width: 2,
                height: 2,
                rgba: vec![255; 16],
            },
            clip: Some(Path::ellipse(5.0, 6.0, 4.0, 4.0)),
        }]));
        assert!(svg.contains("data:image/png;base64,"));
        assert!(svg.contains("<clipPath id=\"c0\">"));
        assert!(svg.contains(r#"clip-path="url(#c0)""#));
    }

    #[test]
    fn strokes_render_without_a_fill() {
        let svg = render(&scene_with(vec![Item::Stroke {
            path: Path::polygon(&[pt(0.0, 0.0), pt(1.0, 0.0), pt(0.0, 1.0)]),
            color: BLACK,
            width: 2.0,
        }]));
        assert!(svg.contains(r#"fill="none""#));
        assert!(svg.contains(r#"stroke-width="2""#));
    }

    #[test]
    fn multiple_gradients_get_distinct_ids() {
        // Ids must not collide when a scene carries both a background gradient
        // and a clipped image.
        let mut s = scene_with(vec![Item::Image {
            x: 0.0,
            y: 0.0,
            w: 1.0,
            h: 1.0,
            image: RasterImage {
                width: 1,
                height: 1,
                rgba: vec![0, 0, 0, 255],
            },
            clip: Some(Path::rect(0.0, 0.0, 1.0, 1.0)),
        }]);
        s.background = Some(Paint::Linear {
            angle: 10.0,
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
        let svg = render(&s);
        assert!(svg.contains(r#"id="g0""#));
        assert!(svg.contains(r#"id="c1""#), "{svg}");
    }
}
