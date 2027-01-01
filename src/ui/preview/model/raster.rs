//! A perspective software rasterizer with a depth buffer and a three-light
//! rig. It renders horizontal tiles on all cores and returns straight-alpha
//! BGRA pixels, the layout GPUI's `RenderImage` expects. Empty pixels stay
//! transparent so the preview's own background shows through.

use std::f32::consts::FRAC_PI_2;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::thread;

use super::math::{cross, dot, normalize, sub, Vec3};
use super::mesh::Mesh;

/// Vertical field of view.
const FOV: f32 = 0.6; // about 34 degrees
const NEAR: f32 = 0.01;
/// Output rows per tile. Each worker holds one tile's samples at a time.
const TILE_ROWS: u32 = 32;
/// Most samples per frame; supersampling drops to 1x past this.
const MAX_SAMPLES: u64 = 8_000_000;

/// An orbit camera around `target`. The mesh fits the unit sphere.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    pub yaw: f32,
    pub pitch: f32,
    pub distance: f32,
    pub target: Vec3,
}

impl Default for Camera {
    fn default() -> Self {
        Camera {
            yaw: 0.65,
            pitch: 0.42,
            distance: 1.08 / (FOV / 2.0).sin(),
            target: [0.0; 3],
        }
    }
}

impl Camera {
    /// Turns the camera by a mouse movement in logical pixels.
    pub fn orbit(&mut self, dx: f32, dy: f32) {
        self.yaw -= dx * 0.01;
        self.pitch = (self.pitch + dy * 0.01).clamp(-FRAC_PI_2 + 0.01, FRAC_PI_2 - 0.01);
    }

    /// Slides the target so the model follows the pointer in a view
    /// `height` logical pixels tall.
    pub fn pan(&mut self, dx: f32, dy: f32, height: f32) {
        let View { right, up, .. } = self.view();
        let per_px = 2.0 * self.distance * (FOV / 2.0).tan() / height.max(1.0);
        for k in 0..3 {
            self.target[k] += (up[k] * dy - right[k] * dx) * per_px;
        }
        self.target = self.target.map(|v| v.clamp(-4.0, 4.0));
    }

    /// Multiplies the distance by `factor`, within limits.
    pub fn zoom(&mut self, factor: f32) {
        self.distance = (self.distance * factor).clamp(0.2, 30.0);
    }

    /// The default view, moved in until the mesh fills about 80% of a view
    /// with this width-to-height ratio, then centered on its projection.
    pub fn fitted(mesh: &Mesh, aspect: f32) -> Camera {
        let mut camera = Camera::default();
        let View {
            right, up, forward, ..
        } = camera.view();
        let ty = (FOV / 2.0).tan() * 0.8;
        let tx = ty * aspect.max(0.1);
        // A point at depth z past the target stays inside while
        // |x| / (distance + z) <= tx, and likewise for y.
        let local = |p: Vec3| (dot(p, right), dot(p, up), dot(p, forward));
        let distance = mesh.positions.iter().fold(0.0f32, |d, &p| {
            let (x, y, z) = local(p);
            d.max(x.abs() / tx - z).max(y.abs() / ty - z)
        });
        camera.zoom(distance / camera.distance);
        // Perspective draws the near side larger, so shift to the middle of
        // the projected extents.
        let (mut lo, mut hi) = ([f32::MAX; 2], [f32::MIN; 2]);
        for &p in &mesh.positions {
            let (x, y, z) = local(p);
            let depth = (camera.distance + z).max(NEAR);
            for (k, v) in [x / depth, y / depth].into_iter().enumerate() {
                lo[k] = lo[k].min(v);
                hi[k] = hi[k].max(v);
            }
        }
        let shift = [0, 1].map(|k| (lo[k] + hi[k]) / 2.0 * camera.distance);
        camera.target = [0, 1, 2].map(|k| right[k] * shift[0] + up[k] * shift[1]);
        camera
    }

    fn view(&self) -> View {
        let (sy, cy) = self.yaw.sin_cos();
        let (sp, cp) = self.pitch.sin_cos();
        let back = [cp * sy, sp, cp * cy];
        let eye = [0, 1, 2].map(|k| self.target[k] + back[k] * self.distance);
        let forward = back.map(|v| -v);
        let right = normalize(cross(forward, [0.0, 1.0, 0.0]));
        let up = cross(right, forward);
        View {
            eye,
            right,
            up,
            forward,
        }
    }
}

struct View {
    eye: Vec3,
    right: Vec3,
    up: Vec3,
    forward: Vec3,
}

impl View {
    /// World to view space: x right, y up, z depth in front of the eye.
    fn to_view(&self, p: Vec3) -> Vec3 {
        let d = sub(p, self.eye);
        [dot(d, self.right), dot(d, self.up), dot(d, self.forward)]
    }

    fn rotate(&self, n: Vec3) -> Vec3 {
        [dot(n, self.right), dot(n, self.up), dot(n, self.forward)]
    }
}

pub struct Style {
    /// Surface color, linear RGB.
    pub base: Vec3,
    /// Edge color in sRGB 0..1 when the wireframe shows.
    pub wire: Option<Vec3>,
}

pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

/// Renders `width` x `height` pixels with `ss` x `ss` samples per pixel, or
/// returns `None` once `cancel` is set.
pub fn render(
    mesh: &Mesh,
    camera: &Camera,
    style: &Style,
    (width, height): (u32, u32),
    ss: u32,
    cancel: &AtomicBool,
) -> Option<Frame> {
    let ss = if (width * height) as u64 * (ss * ss) as u64 > MAX_SAMPLES {
        1
    } else {
        ss.max(1)
    };
    let view = camera.view();
    let (sw, sh) = (width * ss, height * ss);
    let focal = sh as f32 / 2.0 / (FOV / 2.0).tan();
    let center = (sw as f32 / 2.0, sh as f32 / 2.0);
    let scene = Scene {
        mesh,
        view: &view,
        style,
        focal,
        center,
        sw,
        ss,
        projected: project(mesh, &view, focal, center),
    };
    let tiles = height.div_ceil(TILE_ROWS) as usize;
    let bins = scene.bin(tiles, (TILE_ROWS * ss) as f32);

    let mut bgra = vec![0u8; (width * height * 4) as usize];
    let jobs = Mutex::new(
        bgra.chunks_mut((TILE_ROWS * width * 4) as usize)
            .enumerate(),
    );
    let workers = thread::available_parallelism()
        .map_or(4, |n| n.get())
        .min(tiles);
    thread::scope(|s| {
        for _ in 0..workers {
            s.spawn(|| {
                let mut tile = Tile::default();
                loop {
                    let Some((i, out)) = jobs.lock().unwrap().next() else {
                        break;
                    };
                    if cancel.load(Ordering::Relaxed) {
                        break;
                    }
                    let rows = out.len() as u32 / (width * 4);
                    tile.clear(sw, rows * ss, i as u32 * TILE_ROWS * ss);
                    for &t in bins.iter().flat_map(|part| &part[i]) {
                        scene.triangle(t as usize, &mut tile);
                    }
                    tile.resolve(out, width, ss);
                }
            });
        }
    });
    (!cancel.load(Ordering::Relaxed)).then_some(Frame {
        width,
        height,
        bgra,
    })
}

/// Screen x and y in samples, and view depth, for every vertex.
fn project(mesh: &Mesh, view: &View, focal: f32, (cx, cy): (f32, f32)) -> Vec<Vec3> {
    let mut out = vec![[0.0; 3]; mesh.positions.len()];
    let chunk = out.len().div_ceil(8).max(4096);
    thread::scope(|s| {
        for (src, dst) in mesh.positions.chunks(chunk).zip(out.chunks_mut(chunk)) {
            s.spawn(move || {
                for (p, o) in src.iter().zip(dst) {
                    let [x, y, z] = view.to_view(*p);
                    let iz = 1.0 / z.max(NEAR);
                    *o = [cx + x * focal * iz, cy - y * focal * iz, z];
                }
            });
        }
    });
    out
}

struct Scene<'a> {
    mesh: &'a Mesh,
    view: &'a View,
    style: &'a Style,
    focal: f32,
    center: (f32, f32),
    sw: u32,
    ss: u32,
    projected: Vec<Vec3>,
}

/// A vertex ready to fill: screen position in samples, 1/depth, and its
/// view-space normal.
#[derive(Clone, Copy)]
struct Corner {
    x: f32,
    y: f32,
    iz: f32,
    n: Vec3,
}

impl Scene<'_> {
    /// For each part of the mesh in order, lists by tile the triangles that
    /// may touch it.
    fn bin(&self, tiles: usize, tile_h: f32) -> Vec<Vec<Vec<u32>>> {
        let count = self.mesh.triangles.len();
        let part = count.div_ceil(8).max(4096);
        thread::scope(|s| {
            let parts: Vec<_> = (0..count)
                .step_by(part)
                .map(|from| {
                    s.spawn(move || self.bin_part(from..count.min(from + part), tiles, tile_h))
                })
                .collect();
            parts.into_iter().map(|p| p.join().unwrap()).collect()
        })
    }

    /// Triangles crossing the near plane go to every tile.
    fn bin_part(&self, part: Range<usize>, tiles: usize, tile_h: f32) -> Vec<Vec<u32>> {
        let mut bins = vec![Vec::new(); tiles];
        let last = tiles as i64 - 1;
        for t in part {
            let tri = self.mesh.triangles[t];
            let [a, b, c] = tri.map(|i| self.projected[i as usize]);
            let near = [a, b, c].iter().filter(|p| p[2] <= NEAR).count();
            if near == 3 {
                continue;
            }
            let (lo, hi) = if near > 0 {
                (0, last)
            } else {
                if a[0].max(b[0]).max(c[0]) < 0.0 || a[0].min(b[0]).min(c[0]) > self.sw as f32 {
                    continue;
                }
                let top = (a[1].min(b[1]).min(c[1]) / tile_h).floor() as i64;
                let bottom = (a[1].max(b[1]).max(c[1]) / tile_h).floor() as i64;
                (top.max(0), bottom.min(last))
            };
            for bin in bins
                .iter_mut()
                .take((hi + 1).max(0) as usize)
                .skip(lo as usize)
            {
                bin.push(t as u32);
            }
        }
        bins
    }

    fn triangle(&self, t: usize, tile: &mut Tile) {
        let tri = self.mesh.triangles[t];
        let normals = self.mesh.normals[t].map(|n| self.view.rotate(n));
        let projected = tri.map(|i| self.projected[i as usize]);
        if projected.iter().all(|p| p[2] > NEAR) {
            let corners = [0, 1, 2].map(|k| {
                let [x, y, z] = projected[k];
                Corner {
                    x,
                    y,
                    iz: 1.0 / z,
                    n: normals[k],
                }
            });
            return self.fill(corners, tile);
        }
        // Clip against the near plane, then fill the polygon as a fan.
        let points = tri.map(|i| self.view.to_view(self.mesh.positions[i as usize]));
        let mut polygon: Vec<(Vec3, Vec3)> = Vec::with_capacity(4);
        for k in 0..3 {
            let (p, q) = (points[k], points[(k + 1) % 3]);
            let (np, nq) = (normals[k], normals[(k + 1) % 3]);
            if p[2] > NEAR {
                polygon.push((p, np));
            }
            if (p[2] > NEAR) != (q[2] > NEAR) {
                let s = (NEAR - p[2]) / (q[2] - p[2]);
                let lerp = |a: Vec3, b: Vec3| [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * s);
                polygon.push((lerp(p, q), lerp(np, nq)));
            }
        }
        let corners: Vec<Corner> = polygon
            .iter()
            .map(|&([x, y, z], n)| {
                let iz = 1.0 / z.max(NEAR);
                Corner {
                    x: self.center.0 + x * self.focal * iz,
                    y: self.center.1 - y * self.focal * iz,
                    iz,
                    n,
                }
            })
            .collect();
        for k in 1..corners.len().saturating_sub(1) {
            self.fill([corners[0], corners[k], corners[k + 1]], tile);
        }
    }

    fn fill(&self, v: [Corner; 3], tile: &mut Tile) {
        let edge = |a: &Corner, b: &Corner, x: f32, y: f32| {
            (b.x - a.x) * (y - a.y) - (b.y - a.y) * (x - a.x)
        };
        let area = edge(&v[0], &v[1], v[2].x, v[2].y);
        if area.abs() < 1e-8 {
            return;
        }
        let x0 = v
            .iter()
            .map(|c| c.x)
            .fold(f32::MAX, f32::min)
            .floor()
            .max(0.0) as u32;
        let x1 =
            (v.iter().map(|c| c.x).fold(f32::MIN, f32::max).ceil() as i64).min(self.sw as i64 - 1);
        let y0 =
            (v.iter().map(|c| c.y).fold(f32::MAX, f32::min).floor() as i64).max(tile.top as i64);
        let y1 = (v.iter().map(|c| c.y).fold(f32::MIN, f32::max).ceil() as i64)
            .min((tile.top + tile.rows) as i64 - 1);
        if x1 < x0 as i64 || y1 < y0 {
            return;
        }
        // Lengths of the edges opposite each corner, for wire distances.
        let opposite = [0, 1, 2].map(|k| {
            let (a, b) = (&v[(k + 1) % 3], &v[(k + 2) % 3]);
            (b.x - a.x).hypot(b.y - a.y).max(1e-6)
        });
        let half_line = 0.6 * self.ss as f32;
        let inv_area = 1.0 / area;
        for y in y0..=y1 {
            let py = y as f32 + 0.5;
            let row = ((y as u32 - tile.top) * tile.width) as usize;
            for x in x0..=x1 as u32 {
                let px = x as f32 + 0.5;
                let w = [
                    edge(&v[1], &v[2], px, py) * inv_area,
                    edge(&v[2], &v[0], px, py) * inv_area,
                    edge(&v[0], &v[1], px, py) * inv_area,
                ];
                if w[0] < 0.0 || w[1] < 0.0 || w[2] < 0.0 {
                    continue;
                }
                let iz = w[0] * v[0].iz + w[1] * v[1].iz + w[2] * v[2].iz;
                let at = row + x as usize;
                if iz <= tile.depth[at] {
                    continue;
                }
                tile.depth[at] = iz;
                let b = [0, 1, 2].map(|k| w[k] * v[k].iz / iz);
                let n = normalize(
                    [0, 1, 2].map(|i| b[0] * v[0].n[i] + b[1] * v[1].n[i] + b[2] * v[2].n[i]),
                );
                let z = 1.0 / iz;
                let eye_dir = normalize([
                    -(px - self.center.0) / self.focal * z,
                    (py - self.center.1) / self.focal * z,
                    -z,
                ]);
                let mut rgb = shade(n, eye_dir, self.style.base).map(encode);
                if let Some(wire) = self.style.wire {
                    let d = (0..3)
                        .map(|k| w[k] * area.abs() / opposite[k])
                        .fold(f32::MAX, f32::min);
                    let cover = (half_line + 0.5 - d).clamp(0.0, 1.0);
                    rgb = [0, 1, 2].map(|i| rgb[i] + (wire[i] - rgb[i]) * cover);
                }
                tile.color[at] = rgb;
                tile.covered[at] = true;
            }
        }
    }
}

/// Lights are fixed to the camera, so the model reads well from any angle:
/// a warm key from the upper left, a cool fill from the right, a rim from
/// behind and a sky-to-ground ambient.
fn shade(mut n: Vec3, eye: Vec3, base: Vec3) -> Vec3 {
    const KEY: Vec3 = [-0.48, 0.62, -0.62];
    const FILL: Vec3 = [0.8, 0.12, -0.58];
    const RIM: Vec3 = [0.25, 0.45, 0.86];
    let facing = dot(n, eye);
    let back = facing < 0.0;
    if back {
        n = n.map(|v| -v);
    }
    let up = n[1] * 0.5 + 0.5;
    let sky = [0.30, 0.33, 0.38];
    let ground = [0.12, 0.11, 0.10];
    let key = dot(n, KEY).max(0.0) * 0.95;
    let fill = dot(n, FILL).max(0.0) * 0.32;
    let rim = dot(n, RIM).max(0.0) * 0.30;
    let half = normalize([KEY[0] + eye[0], KEY[1] + eye[1], KEY[2] + eye[2]]);
    let spec = {
        let s = dot(n, half).max(0.0);
        let s4 = (s * s) * (s * s);
        let s16 = (s4 * s4) * (s4 * s4);
        s16 * s16 * s4 * 0.35 // s^36
    };
    let fresnel = (1.0 - facing.abs()).powi(3) * 0.22;
    let warm = [1.0, 0.96, 0.9];
    let cool = [0.78, 0.86, 1.0];
    let shade = if back { 0.55 } else { 1.0 };
    [0, 1, 2].map(|i| {
        let ambient = ground[i] + (sky[i] - ground[i]) * up;
        let light = ambient + key * warm[i] + fill * cool[i] + rim;
        (base[i] * light + spec * warm[i] + fresnel * sky[i] * 1.6) * shade
    })
}

/// Linear to display, with gamma 2 for speed.
fn encode(v: f32) -> f32 {
    v.clamp(0.0, 1.0).sqrt()
}

#[derive(Default)]
struct Tile {
    width: u32,
    rows: u32,
    /// First sample row.
    top: u32,
    depth: Vec<f32>,
    color: Vec<Vec3>,
    covered: Vec<bool>,
}

impl Tile {
    fn clear(&mut self, width: u32, rows: u32, top: u32) {
        let n = (width * rows) as usize;
        (self.width, self.rows, self.top) = (width, rows, top);
        self.depth.clear();
        self.depth.resize(n, 0.0);
        self.color.clear();
        self.color.resize(n, [0.0; 3]);
        self.covered.clear();
        self.covered.resize(n, false);
    }

    /// Averages each pixel's samples into straight-alpha BGRA.
    fn resolve(&self, out: &mut [u8], width: u32, ss: u32) {
        let per = (ss * ss) as f32;
        let (pixels, _) = out.as_chunks_mut::<4>();
        for (i, px) in pixels.iter_mut().enumerate() {
            let (x, y) = (i as u32 % width, i as u32 / width);
            let (mut sum, mut hits) = ([0.0f32; 3], 0.0);
            for sy in 0..ss {
                let row = ((y * ss + sy) * self.width) as usize;
                for sx in 0..ss {
                    let at = row + (x * ss + sx) as usize;
                    if self.covered[at] {
                        let c = self.color[at];
                        sum = [sum[0] + c[0], sum[1] + c[1], sum[2] + c[2]];
                        hits += 1.0;
                    }
                }
            }
            if hits > 0.0 {
                let byte = |v: f32| (v / hits * 255.0 + 0.5) as u8;
                px.copy_from_slice(&[
                    byte(sum[2]),
                    byte(sum[1]),
                    byte(sum[0]),
                    (hits / per * 255.0 + 0.5) as u8,
                ]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::mesh;
    use super::*;

    fn cube() -> Mesh {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cube.obj");
        std::fs::write(
            &path,
            "v -1 -1 -1\nv 1 -1 -1\nv 1 1 -1\nv -1 1 -1\nv -1 -1 1\nv 1 -1 1\nv 1 1 1\nv -1 1 1\n\
             f 1 4 3 2\nf 5 6 7 8\nf 1 2 6 5\nf 2 3 7 6\nf 3 4 8 7\nf 5 8 4 1\n",
        )
        .unwrap();
        mesh::load(&path).unwrap()
    }

    fn style(wire: bool) -> Style {
        Style {
            base: [0.6, 0.6, 0.6],
            wire: wire.then_some([1.0, 0.0, 0.0]),
        }
    }

    fn alpha(f: &Frame, x: u32, y: u32) -> u8 {
        f.bgra[((y * f.width + x) * 4 + 3) as usize]
    }

    #[test]
    fn cube_fills_the_middle_and_leaves_corners_clear() {
        let never = AtomicBool::new(false);
        let f = render(
            &cube(),
            &Camera::default(),
            &style(false),
            (120, 80),
            2,
            &never,
        )
        .unwrap();
        assert_eq!(f.bgra.len(), 120 * 80 * 4);
        assert_eq!(alpha(&f, 60, 40), 255);
        assert_eq!(alpha(&f, 0, 0), 0);
        // Faces facing the key light are brighter than the others, so the
        // shading varies across the cube.
        let lit: Vec<u8> = f
            .bgra
            .chunks(4)
            .filter(|p| p[3] == 255)
            .map(|p| p[1])
            .collect();
        let (lo, hi) = (lit.iter().min().unwrap(), lit.iter().max().unwrap());
        assert!(hi - lo > 40, "{lo}..{hi}");
    }

    #[test]
    fn wireframe_draws_edges_in_its_color() {
        let never = AtomicBool::new(false);
        let f = render(
            &cube(),
            &Camera::default(),
            &style(true),
            (160, 120),
            1,
            &never,
        )
        .unwrap();
        let red = f
            .bgra
            .chunks(4)
            .filter(|p| p[3] > 0 && p[2] > 200 && p[1] < 80)
            .count();
        assert!(red > 100, "{red}");
    }

    #[test]
    fn camera_inside_the_model_clips_without_panicking() {
        let never = AtomicBool::new(false);
        let camera = Camera {
            distance: 0.2,
            ..Camera::default()
        };
        let f = render(&cube(), &camera, &style(false), (64, 48), 1, &never).unwrap();
        // The cube surrounds the eye, so every pixel is covered.
        assert!(f.bgra.chunks(4).all(|p| p[3] == 255));
    }

    #[test]
    fn zooming_out_shrinks_the_silhouette() {
        let never = AtomicBool::new(false);
        let count = |cam: &Camera| {
            let f = render(&cube(), cam, &style(false), (100, 100), 1, &never).unwrap();
            f.bgra.chunks(4).filter(|p| p[3] > 0).count()
        };
        let mut far = Camera::default();
        far.zoom(2.0);
        assert!(count(&far) * 3 < count(&Camera::default()));
    }

    #[test]
    fn fitted_camera_fills_most_of_the_view_without_cropping() {
        let never = AtomicBool::new(false);
        let mesh = cube();
        let f = render(
            &mesh,
            &Camera::fitted(&mesh, 2.0),
            &style(false),
            (200, 100),
            1,
            &never,
        )
        .unwrap();
        let rows: Vec<u32> = (0..100)
            .filter(|&y| (0..200).any(|x| alpha(&f, x, y) > 0))
            .collect();
        let cols: Vec<u32> = (0..200)
            .filter(|&x| (0..100).any(|y| alpha(&f, x, y) > 0))
            .collect();
        // The binding side spans most of the view, centered.
        let fill = (rows.len() as f32 / 100.0).max(cols.len() as f32 / 200.0);
        assert!((0.7..=0.85).contains(&fill), "{fill}");
        let (top, bottom) = (rows[0], 99 - rows.last().unwrap());
        let (left, right) = (cols[0], 199 - cols.last().unwrap());
        assert!(
            top.abs_diff(bottom) <= 2 && left.abs_diff(right) <= 2,
            "{rows:?} {cols:?}"
        );
    }

    #[test]
    fn cancel_stops_the_render() {
        let cancelled = AtomicBool::new(true);
        assert!(render(
            &cube(),
            &Camera::default(),
            &style(false),
            (64, 64),
            1,
            &cancelled
        )
        .is_none());
    }
}
