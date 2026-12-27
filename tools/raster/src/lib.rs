//! Draws what egui produced into an image on the CPU, so that the look of the
//! app can be checked without opening a window.

use egui::epaint::{ClippedPrimitive, ImageData, Mesh, Primitive, TextureId, Vertex};
use egui::{Color32, TexturesDelta};
use std::collections::HashMap;
use std::path::Path;

struct Texture {
    width: usize,
    pixels: Vec<Color32>,
    is_font: bool,
}

#[derive(Default)]
pub struct Screen {
    textures: HashMap<TextureId, Texture>,
}

impl Screen {
    pub fn update(&mut self, delta: &TexturesDelta) {
        for (id, delta) in &delta.set {
            let [width, height] = delta.image.size();
            let (pixels, is_font) = match &delta.image {
                ImageData::Color(image) => (image.pixels.clone(), false),
                ImageData::Font(image) => (image.srgba_pixels(None).collect(), true),
            };
            match (delta.pos, self.textures.get_mut(id)) {
                (Some([x, y]), Some(texture)) => {
                    for row in 0..height {
                        let at = (y + row) * texture.width + x;
                        texture.pixels[at..at + width]
                            .copy_from_slice(&pixels[row * width..(row + 1) * width]);
                    }
                }
                _ => {
                    self.textures.insert(
                        *id,
                        Texture {
                            width,
                            pixels,
                            is_font,
                        },
                    );
                }
            }
        }
    }

    pub fn draw(&self, shapes: &[ClippedPrimitive], size: [usize; 2], scale: f32) -> Image {
        let mut image = Image {
            size,
            pixels: vec![Color32::BLACK; size[0] * size[1]],
        };
        for shape in shapes {
            let Primitive::Mesh(mesh) = &shape.primitive else {
                continue;
            };
            let clip = shape.clip_rect;
            let edge = |v: f32, max: usize| (v * scale).round().clamp(0.0, max as f32) as usize;
            let clip = [
                edge(clip.min.x, size[0]),
                edge(clip.min.y, size[1]),
                edge(clip.max.x, size[0]),
                edge(clip.max.y, size[1]),
            ];
            if let Some(texture) = self.textures.get(&mesh.texture_id) {
                image.mesh(mesh, texture, clip, scale);
            }
        }
        image
    }
}

pub struct Image {
    size: [usize; 2],
    pixels: Vec<Color32>,
}

impl Image {
    fn mesh(&mut self, mesh: &Mesh, texture: &Texture, clip: [usize; 4], scale: f32) {
        for triangle in mesh.indices.chunks_exact(3) {
            let corners = [0, 1, 2].map(|i| mesh.vertices[triangle[i] as usize]);
            self.triangle(corners, texture, clip, scale);
        }
    }

    fn triangle(&mut self, mut v: [Vertex; 3], texture: &Texture, clip: [usize; 4], scale: f32) {
        let at = |v: &Vertex| (f64::from(v.pos.x * scale), f64::from(v.pos.y * scale));
        let cross = |a: (f64, f64), b: (f64, f64), c: (f64, f64)| {
            (b.0 - a.0) * (c.1 - a.1) - (b.1 - a.1) * (c.0 - a.0)
        };
        let mut area = cross(at(&v[0]), at(&v[1]), at(&v[2]));
        if area == 0.0 {
            return;
        }
        if area < 0.0 {
            v.swap(1, 2);
            area = -area;
        }
        let p = [at(&v[0]), at(&v[1]), at(&v[2])];
        let low = |f: fn(&(f64, f64)) -> f64| p.iter().map(f).fold(f64::MAX, f64::min);
        let high = |f: fn(&(f64, f64)) -> f64| p.iter().map(f).fold(f64::MIN, f64::max);
        let x0 = (low(|p| p.0).floor().max(0.0) as usize).max(clip[0]);
        let x1 = (high(|p| p.0).ceil().max(0.0) as usize).min(clip[2]);
        let y0 = (low(|p| p.1).floor().max(0.0) as usize).max(clip[1]);
        let y1 = (high(|p| p.1).ceil().max(0.0) as usize).min(clip[3]);
        // Pixels on a shared edge belong to one of the two triangles.
        let owns = |a: (f64, f64), b: (f64, f64)| (a.1 == b.1 && b.0 > a.0) || b.1 < a.1;
        let edges = [(p[1], p[2]), (p[2], p[0]), (p[0], p[1])];
        let owned = edges.map(|(a, b)| owns(a, b));
        let is_plain = v.iter().all(|c| c.uv == v[0].uv);
        let plain = texture.sample(v[0].uv.x, v[0].uv.y);
        let is_flat = is_plain && v.iter().all(|c| c.color == v[0].color);
        let flat = multiply(v[0].color.to_array().map(f32::from), plain);
        for y in y0..y1 {
            for x in x0..x1 {
                let point = (x as f64 + 0.5, y as f64 + 0.5);
                let w = [0, 1, 2].map(|i| cross(edges[i].0, edges[i].1, point));
                if (0..3).any(|i| w[i] < 0.0 || (w[i] == 0.0 && !owned[i])) {
                    continue;
                }
                let color = if is_flat {
                    flat
                } else {
                    let w = w.map(|w| (w / area) as f32);
                    let mix = |f: &dyn Fn(&Vertex) -> f32| {
                        f(&v[0]) * w[0] + f(&v[1]) * w[1] + f(&v[2]) * w[2]
                    };
                    let texel = if is_plain {
                        plain
                    } else {
                        texture.sample(mix(&|v| v.uv.x), mix(&|v| v.uv.y))
                    };
                    multiply([0, 1, 2, 3].map(|c| mix(&|v| f32::from(v.color[c]))), texel)
                };
                let pixel = &mut self.pixels[y * self.size[0] + x];
                let keep = 1.0 - color[3] / 255.0;
                let blend =
                    |c: usize| (color[c] + f32::from(pixel[c]) * keep).round().min(255.0) as u8;
                *pixel = Color32::from_rgb(blend(0), blend(1), blend(2));
            }
        }
    }

    /// Reads what [`Image::save`] wrote.
    pub fn open(path: &Path) -> Option<Self> {
        let image = image::open(path).ok()?.into_rgb8();
        let size = [image.width() as usize, image.height() as usize];
        let pixels = image
            .pixels()
            .map(|p| Color32::from_rgb(p[0], p[1], p[2]))
            .collect();
        Some(Self { size, pixels })
    }

    /// The mean colors of squares of `side` pixels. Small enough to keep, and
    /// still different if a word changes or a line moves.
    pub fn shrink(&self, side: usize) -> Self {
        let size = self.size.map(|length| length.div_ceil(side));
        let mut pixels = Vec::with_capacity(size[0] * size[1]);
        for top in (0..self.size[1]).step_by(side) {
            for left in (0..self.size[0]).step_by(side) {
                let (right, bottom) = (
                    (left + side).min(self.size[0]),
                    (top + side).min(self.size[1]),
                );
                let mut sum = [0; 3];
                for y in top..bottom {
                    for pixel in &self.pixels[y * self.size[0] + left..y * self.size[0] + right] {
                        [pixel.r(), pixel.g(), pixel.b()]
                            .iter()
                            .zip(&mut sum)
                            .for_each(|(part, sum)| *sum += usize::from(*part));
                    }
                }
                let count = (right - left) * (bottom - top);
                let [r, g, b] = sum.map(|sum| ((sum + count / 2) / count) as u8);
                pixels.push(Color32::from_rgb(r, g, b));
            }
        }
        Self { size, pixels }
    }

    /// Where two images differ by more than `tolerance`, as `[x, y]`.
    /// `None` if they have different sizes.
    pub fn differences(&self, other: &Self, tolerance: u8) -> Option<Vec<[usize; 2]>> {
        (self.size == other.size).then_some(())?;
        let is_far = |(a, b): (&Color32, &Color32)| {
            a.to_array()
                .iter()
                .zip(b.to_array())
                .any(|(a, b)| a.abs_diff(b) > tolerance)
        };
        let pairs = self.pixels.iter().zip(&other.pixels).enumerate();
        Some(
            pairs
                .filter(|(_, pair)| is_far(*pair))
                .map(|(i, _)| [i % self.size[0], i / self.size[0]])
                .collect(),
        )
    }

    pub fn save(&self, path: &Path) {
        let bytes = self.pixels.iter().flat_map(|p| [p.r(), p.g(), p.b()]);
        image::RgbImage::from_raw(self.size[0] as u32, self.size[1] as u32, bytes.collect())
            .expect("the size fits")
            .save(path)
            .expect("the image can be written");
    }
}

fn multiply(color: [f32; 4], texel: [f32; 4]) -> [f32; 4] {
    [0, 1, 2, 3].map(|i| color[i] * texel[i] / 255.0)
}

impl Texture {
    fn sample(&self, u: f32, v: f32) -> [f32; 4] {
        let height = self.pixels.len() / self.width;
        let pixel = |x: f32, y: f32| {
            let x = x.clamp(0.0, self.width as f32 - 1.0) as usize;
            let y = y.clamp(0.0, height as f32 - 1.0) as usize;
            self.pixels[y * self.width + x].to_array().map(f32::from)
        };
        let (x, y) = (u * self.width as f32, v * height as f32);
        if self.is_font {
            return pixel(x.floor(), y.floor());
        }
        let (x, y) = (x - 0.5, y - 0.5);
        let (left, top) = (x.floor(), y.floor());
        let (fx, fy) = (x - left, y - top);
        let corners = [
            (pixel(left, top), (1.0 - fx) * (1.0 - fy)),
            (pixel(left + 1.0, top), fx * (1.0 - fy)),
            (pixel(left, top + 1.0), (1.0 - fx) * fy),
            (pixel(left + 1.0, top + 1.0), fx * fy),
        ];
        [0, 1, 2, 3].map(|i| corners.iter().map(|(color, w)| color[i] * w).sum())
    }
}
