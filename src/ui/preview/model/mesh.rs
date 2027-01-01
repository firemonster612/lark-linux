//! Triangle meshes read from OBJ, STL and glTF (JSON or GLB). Readers ignore
//! materials and textures, never follow network URIs, and refuse files or
//! meshes past fixed bounds. A glTF may read `.bin` buffers beside it, but
//! nothing outside its own folder.

use std::collections::HashMap;
use std::io::Read;
use std::path::Path;

mod gltf;
use gltf::gltf;

use super::math::{cross, dot, length, normalize, sub, Vec3};

/// Largest file, or sum of glTF buffers, that a reader accepts.
pub const MAX_BYTES: u64 = 96 << 20;
/// Most triangles a preview renders. Rendering stays interactive below this.
pub const MAX_TRIANGLES: usize = 750_000;
/// Most glTF nodes walked, counting each instance of a shared node.
const MAX_NODE_VISITS: usize = 100_000;
/// Faces meeting at less than this angle share a smoothed normal.
const CREASE_COS: f32 = 0.82; // about 35 degrees
/// Most faces meeting at a point that are compared for smoothing. The cost
/// is their number squared; past this the faces stay flat.
const MAX_SMOOTHED: usize = 512;

/// A mesh centered on the origin and scaled to fit the unit sphere.
pub struct Mesh {
    pub positions: Vec<Vec3>,
    pub triangles: Vec<[u32; 3]>,
    /// One normal per triangle corner, smoothed across soft edges only.
    pub normals: Vec<[Vec3; 3]>,
}

pub fn load(path: &Path) -> Result<Mesh, String> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let bytes = read_bounded(path)?;
    let (positions, triangles) = match ext.as_str() {
        "obj" => obj(&bytes)?,
        "stl" => stl(&bytes)?,
        "gltf" | "glb" => gltf(&bytes, path.parent().unwrap_or(Path::new(".")))?,
        _ => return Err("Unsupported model format".into()),
    };
    Mesh::new(positions, triangles)
}

/// Reads a regular file of at most `MAX_BYTES`.
fn read_bounded(path: &Path) -> Result<Vec<u8>, String> {
    let unreadable = || "Can't read this model".to_string();
    let file = lark::media::open_regular(path).map_err(|_| unreadable())?;
    let len = file.metadata().map_err(|_| unreadable())?.len();
    if len > MAX_BYTES {
        return Err(too_large());
    }
    let mut bytes = Vec::with_capacity(len as usize);
    file.take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| unreadable())?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(too_large());
    }
    Ok(bytes)
}

fn too_large() -> String {
    "Model is too large to preview".into()
}

impl Mesh {
    fn new(mut positions: Vec<Vec3>, triangles: Vec<[u32; 3]>) -> Result<Mesh, String> {
        let triangles: Vec<[u32; 3]> = triangles
            .into_iter()
            .filter(|t| {
                let [a, b, c] = t.map(|i| positions[i as usize]);
                length(cross(sub(b, a), sub(c, a))) > 0.0
            })
            .collect();
        if triangles.is_empty() {
            return Err("Model has no visible faces".into());
        }
        let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
        for t in &triangles {
            for &i in t {
                let p = positions[i as usize];
                for k in 0..3 {
                    lo[k] = lo[k].min(p[k]);
                    hi[k] = hi[k].max(p[k]);
                }
            }
        }
        let center = [0, 1, 2].map(|k| (lo[k] + hi[k]) / 2.0);
        let radius = length(sub(hi, center)).max(f32::MIN_POSITIVE);
        for p in &mut positions {
            *p = [0, 1, 2].map(|k| (p[k] - center[k]) / radius);
        }
        let normals = corner_normals(&positions, &triangles);
        Ok(Mesh {
            positions,
            triangles,
            normals,
        })
    }
}

/// Averages the area-weighted normals of faces around each corner, skipping
/// faces across a crease. Corners are matched by position, so unwelded STL
/// facets still smooth.
fn corner_normals(positions: &[Vec3], triangles: &[[u32; 3]]) -> Vec<[Vec3; 3]> {
    let faces: Vec<Vec3> = triangles
        .iter()
        .map(|t| {
            let [a, b, c] = t.map(|i| positions[i as usize]);
            cross(sub(b, a), sub(c, a))
        })
        .collect();
    let units: Vec<Vec3> = faces.iter().map(|&n| normalize(n)).collect();
    let mut ids = HashMap::new();
    let welded: Vec<u32> = positions
        .iter()
        .map(|p| {
            let next = ids.len() as u32;
            *ids.entry(p.map(f32::to_bits)).or_insert(next)
        })
        .collect();
    let mut around = vec![Vec::new(); ids.len()];
    for (f, t) in triangles.iter().enumerate() {
        for &i in t {
            around[welded[i as usize] as usize].push(f as u32);
        }
    }
    triangles
        .iter()
        .enumerate()
        .map(|(f, t)| {
            t.map(|i| {
                let near = &around[welded[i as usize] as usize];
                if near.len() > MAX_SMOOTHED {
                    return units[f];
                }
                let mut sum = [0.0; 3];
                for &g in near {
                    if dot(units[f], units[g as usize]) >= CREASE_COS {
                        sum = [0, 1, 2].map(|k| sum[k] + faces[g as usize][k]);
                    }
                }
                normalize(sum)
            })
        })
        .collect()
}

fn check_size(positions: usize, triangles: usize) -> Result<(), String> {
    if triangles > MAX_TRIANGLES || positions > 3 * MAX_TRIANGLES {
        Err("Model has too many triangles to preview".into())
    } else {
        Ok(())
    }
}

type Geometry = (Vec<Vec3>, Vec<[u32; 3]>);

fn obj(bytes: &[u8]) -> Result<Geometry, String> {
    let text = String::from_utf8_lossy(bytes);
    let mut positions = Vec::new();
    let mut triangles = Vec::new();
    let mut corners = Vec::new();
    for line in text.lines() {
        let mut words = line.split_whitespace();
        match words.next() {
            Some("v") => {
                let mut p = [0.0f32; 3];
                for v in &mut p {
                    *v = words
                        .next()
                        .and_then(|w| w.parse().ok())
                        .filter(|v: &f32| v.is_finite())
                        .ok_or("Malformed OBJ vertex")?;
                }
                positions.push(p);
            }
            Some("f") => {
                corners.clear();
                for w in words {
                    let index: i64 = w
                        .split('/')
                        .next()
                        .and_then(|i| i.parse().ok())
                        .ok_or("Malformed OBJ face")?;
                    let n = positions.len() as i64;
                    let resolved = if index < 0 { n + index } else { index - 1 };
                    if !(0..n).contains(&resolved) {
                        return Err("OBJ face points past its vertices".into());
                    }
                    corners.push(resolved as u32);
                }
                for k in 1..corners.len().saturating_sub(1) {
                    triangles.push([corners[0], corners[k], corners[k + 1]]);
                }
            }
            _ => {}
        }
        check_size(positions.len(), triangles.len())?;
    }
    Ok((positions, triangles))
}

fn stl(bytes: &[u8]) -> Result<Geometry, String> {
    let binary_count = bytes
        .get(80..84)
        .map(|c| u32::from_le_bytes(c.try_into().unwrap()) as usize);
    // Some binary files start with "solid" too, so the length decides.
    if let Some(n) = binary_count.filter(|&n| bytes.len() == 84 + 50 * n) {
        check_size(0, n)?;
        let mut positions = Vec::with_capacity(3 * n);
        for facet in bytes[84..].as_chunks::<50>().0 {
            for v in 0..3 {
                let at = 12 + 12 * v;
                let p: Vec3 = [0, 1, 2].map(|k| {
                    let o = at + 4 * k;
                    f32::from_le_bytes(facet[o..o + 4].try_into().unwrap())
                });
                if !p.iter().all(|v| v.is_finite()) {
                    return Err("Malformed STL facet".into());
                }
                positions.push(p);
            }
        }
        return Ok(unwelded(positions));
    }
    let text = String::from_utf8_lossy(bytes);
    if !text.trim_start().starts_with("solid") {
        return Err("Malformed STL file".into());
    }
    let mut positions = Vec::new();
    for line in text.lines() {
        let mut words = line.split_whitespace();
        if words.next() == Some("vertex") {
            let mut p = [0.0f32; 3];
            for v in &mut p {
                *v = words
                    .next()
                    .and_then(|w| w.parse().ok())
                    .filter(|v: &f32| v.is_finite())
                    .ok_or("Malformed STL vertex")?;
            }
            positions.push(p);
            check_size(positions.len(), positions.len() / 3)?;
        }
    }
    positions.truncate(positions.len() / 3 * 3);
    Ok(unwelded(positions))
}

fn unwelded(positions: Vec<Vec3>) -> Geometry {
    let triangles = (0..positions.len() as u32 / 3)
        .map(|t| [3 * t, 3 * t + 1, 3 * t + 2])
        .collect();
    (positions, triangles)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const CUBE_OBJ: &str = "\
o cube
mtllib cube.mtl
v -1 -1 -1
v 1 -1 -1
v 1 1 -1
v -1 1 -1
v -1 -1 1
v 1 -1 1
v 1 1 1
v -1 1 1
f 1 4 3 2
f 5 6 7 8
f 1/1 2/1 6/1 5/1
f 2//1 3//1 7//1 6//1
f -5 -1 -2 -6
f 4 8 7 3
";

    pub(super) fn write(dir: &Path, name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let path = dir.join(name);
        fs::write(&path, bytes).unwrap();
        path
    }

    #[test]
    fn obj_cube_is_centered_and_creased() {
        let dir = tempfile::tempdir().unwrap();
        let mesh = load(&write(dir.path(), "cube.OBJ", CUBE_OBJ.as_bytes())).unwrap();
        assert_eq!(mesh.triangles.len(), 12);
        let far = mesh
            .positions
            .iter()
            .map(|&p| length(p))
            .fold(0.0, f32::max);
        assert!((far - 1.0).abs() < 1e-5);
        // The crease keeps each face's normals flat, pointing out of the cube.
        for (t, ns) in mesh.triangles.iter().zip(&mesh.normals) {
            let [a, b, c] = t.map(|i| mesh.positions[i as usize]);
            let center = [0, 1, 2].map(|k| (a[k] + b[k] + c[k]) / 3.0);
            for n in ns {
                assert!(dot(*n, normalize(center)) > 0.5);
                assert!((dot(*n, normalize(cross(sub(b, a), sub(c, a)))) - 1.0).abs() < 1e-4);
            }
        }
    }

    #[test]
    fn a_face_with_very_many_corners_loads_quickly() {
        let n = 50_000;
        let mut text = String::from("v 0 0 1\n");
        for i in 0..n {
            let a = i as f32 / n as f32 * std::f32::consts::TAU;
            text += &format!("v {} {} 0\n", a.cos(), a.sin());
        }
        text += "f";
        (1..=n + 1).for_each(|i| text += &format!(" {i}"));
        let (sent, loaded) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let (positions, triangles) = obj(text.as_bytes()).unwrap();
            sent.send(Mesh::new(positions, triangles).unwrap())
        });
        let mesh = loaded
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap();
        assert_eq!(mesh.normals.len(), n - 1);
        for ns in &mesh.normals {
            assert!(ns.iter().all(|&n| (length(n) - 1.0).abs() < 1e-3));
        }
    }

    #[test]
    fn obj_rejects_faces_past_the_vertices() {
        assert!(obj(b"v 0 0 0\nv 1 0 0\nf 1 2 3\n").is_err());
    }

    fn binary_stl(facets: &[[Vec3; 3]]) -> Vec<u8> {
        let mut out = vec![0u8; 80];
        out.extend((facets.len() as u32).to_le_bytes());
        for f in facets {
            out.extend([0u8; 12]);
            for v in f {
                for c in v {
                    out.extend(c.to_le_bytes());
                }
            }
            out.extend([0u8; 2]);
        }
        out
    }

    #[test]
    fn stl_reads_binary_and_ascii() {
        let facets = [
            [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            [[1.0, 0.0, 0.0], [1.0, 1.0, 0.0], [0.0, 1.0, 0.0]],
        ];
        let mut binary = binary_stl(&facets);
        binary[..5].copy_from_slice(b"solid");
        let (p, t) = stl(&binary).unwrap();
        assert_eq!((p.len(), t.len()), (6, 2));

        let ascii = "solid t\nfacet normal 0 0 1\nouter loop\nvertex 0 0 0\nvertex 1 0 0\n\
                     vertex 0 1 0\nendloop\nendfacet\nendsolid t\n";
        let (p, t) = stl(ascii.as_bytes()).unwrap();
        assert_eq!((p.len(), t.len()), (3, 1));
        assert!(stl(b"not a model").is_err());
    }

    #[test]
    fn stl_unwelded_flat_quad_smooths_into_one_normal() {
        let dir = tempfile::tempdir().unwrap();
        let facets = [
            [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            [[1.0, 0.0, 0.0], [1.0, 1.0, 0.0], [0.0, 1.0, 0.0]],
        ];
        let mesh = load(&write(dir.path(), "q.stl", &binary_stl(&facets))).unwrap();
        for ns in &mesh.normals {
            for n in ns {
                assert!((n[2] - 1.0).abs() < 1e-5);
            }
        }
    }

    #[test]
    fn stl_past_the_triangle_bound_is_refused() {
        let mut header = vec![0u8; 80];
        let n = MAX_TRIANGLES as u32 + 1;
        header.extend(n.to_le_bytes());
        header.resize(84 + 50 * n as usize, 0);
        assert!(stl(&header).unwrap_err().contains("triangles"));
    }
}
