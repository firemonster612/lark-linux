//! glTF and GLB: the scene's triangles with node transforms applied, from
//! embedded, GLB or sibling-file buffers.

use std::fs;
use std::path::Path;

use serde_json::Value;

use super::super::math::{Mat4, Vec3};
use super::{
    check_size, read_bounded, too_large, Geometry, MAX_BYTES, MAX_NODE_VISITS, MAX_TRIANGLES,
};

pub(super) fn gltf(bytes: &[u8], folder: &Path) -> Result<Geometry, String> {
    let bad = || "Malformed glTF file".to_string();
    let (json, bin) = if bytes.starts_with(b"glTF") {
        glb_chunks(bytes).ok_or_else(bad)?
    } else {
        (bytes, None)
    };
    let doc: Value = serde_json::from_slice(json).map_err(|_| bad())?;
    for ext in list(&doc, "extensionsRequired") {
        let name = ext.as_str().unwrap_or_default();
        if name.contains("draco") || name.contains("meshopt") || name.contains("quantization") {
            return Err("Compressed glTF meshes aren't supported".into());
        }
    }
    let mut total = 0u64;
    let buffers = list(&doc, "buffers")
        .iter()
        .map(|b| {
            let data = match b["uri"].as_str() {
                None => bin.map(<[u8]>::to_vec).ok_or_else(bad)?,
                Some(uri) => buffer_uri(uri, folder)?,
            };
            total += data.len() as u64;
            if total > MAX_BYTES {
                return Err(too_large());
            }
            Ok(data)
        })
        .collect::<Result<Vec<_>, String>>()?;
    let mut out = Gltf {
        doc: &doc,
        buffers,
        positions: Vec::new(),
        triangles: Vec::new(),
        visits: 0,
    };
    let scene = doc["scene"].as_u64().unwrap_or(0) as usize;
    match list(&doc, "scenes").get(scene) {
        Some(s) => {
            for root in list(s, "nodes") {
                out.node(index(root)?, Mat4::IDENTITY, 0)?;
            }
        }
        None => {
            for m in 0..list(&doc, "meshes").len() {
                out.mesh(m, &Mat4::IDENTITY)?;
            }
        }
    }
    Ok((out.positions, out.triangles))
}

fn list<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v[key].as_array().map(Vec::as_slice).unwrap_or_default()
}

fn index(v: &Value) -> Result<usize, String> {
    v.as_u64()
        .map(|i| i as usize)
        .ok_or_else(|| "Malformed glTF file".into())
}

fn glb_chunks(bytes: &[u8]) -> Option<(&[u8], Option<&[u8]>)> {
    let word = |at: usize| Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
    let json_len = word(12)? as usize;
    (word(16)? == 0x4E4F534A).then_some(())?;
    let json = bytes.get(20..20 + json_len)?;
    let at = 20 + json_len;
    let bin = match (word(at), word(at + 4)) {
        (Some(len), Some(0x004E4942)) => Some(bytes.get(at + 8..at + 8 + len as usize)?),
        _ => None,
    };
    Some((json, bin))
}

/// Reads a base64 data URI, or a file inside `folder` named by a plain
/// relative path. Anything else, such as `http:` or `../`, is refused.
fn buffer_uri(uri: &str, folder: &Path) -> Result<Vec<u8>, String> {
    if let Some(rest) = uri.strip_prefix("data:") {
        let (_, data) = rest
            .split_once(";base64,")
            .ok_or("glTF buffer encoding isn't supported")?;
        return base64(data).ok_or_else(|| "Malformed glTF buffer".into());
    }
    let refused = || "glTF buffer is outside the model's folder".to_string();
    let relative = Path::new(uri);
    let plain = relative
        .components()
        .all(|c| matches!(c, std::path::Component::Normal(_)));
    if uri.contains(':') || uri.contains('\\') || !plain {
        return Err(refused());
    }
    let folder = fs::canonicalize(folder).map_err(|_| refused())?;
    let file = fs::canonicalize(folder.join(relative))
        .map_err(|_| "glTF buffer file is missing".to_string())?;
    if !file.starts_with(&folder) {
        return Err(refused());
    }
    read_bounded(&file)
}

fn base64(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0);
    for c in text.bytes().filter(|&c| c != b'=') {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return None,
        };
        acc = acc << 6 | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

struct Gltf<'a> {
    doc: &'a Value,
    buffers: Vec<Vec<u8>>,
    positions: Vec<Vec3>,
    triangles: Vec<[u32; 3]>,
    /// Nodes walked so far. Nodes may share children, so the walk is capped.
    visits: usize,
}

impl Gltf<'_> {
    fn node(&mut self, n: usize, parent: Mat4, depth: usize) -> Result<(), String> {
        self.visits += 1;
        if depth > 64 || self.visits > MAX_NODE_VISITS {
            return Err("glTF node tree is too large".into());
        }
        let node = list(self.doc, "nodes")
            .get(n)
            .ok_or("Malformed glTF file")?;
        let world = parent.mul(&node_matrix(node));
        if let Some(m) = node["mesh"].as_u64() {
            self.mesh(m as usize, &world)?;
        }
        for child in list(node, "children") {
            self.node(index(child)?, world, depth + 1)?;
        }
        Ok(())
    }

    fn mesh(&mut self, m: usize, world: &Mat4) -> Result<(), String> {
        let doc = self.doc;
        let mesh = list(doc, "meshes").get(m).ok_or("Malformed glTF file")?;
        for prim in list(mesh, "primitives") {
            let mode = prim["mode"].as_u64().unwrap_or(4);
            let Some(pos) = prim["attributes"]["POSITION"].as_u64() else {
                continue;
            };
            if !(4..=6).contains(&mode) {
                continue;
            }
            let base = self.positions.len() as u32;
            let local = self.accessor(pos as usize, Some(5126), "VEC3")?;
            let (points, _) = local.as_chunks::<3>();
            let count = points.len();
            check_size(self.positions.len() + count, self.triangles.len())?;
            self.positions
                .extend(points.iter().map(|p| world.transform(p.map(|v| v as f32))));
            let order: Vec<u32> = match prim["indices"].as_u64() {
                Some(i) => self
                    .accessor(i as usize, None, "SCALAR")?
                    .into_iter()
                    .map(|i| i as u32)
                    .collect(),
                None => (0..count as u32).collect(),
            };
            if order.iter().any(|&i| i as usize >= count) {
                return Err("Malformed glTF indices".into());
            }
            let flip = world.determinant() < 0.0;
            let tri = |a: u32, b: u32, c: u32| {
                let t = [base + a, base + b, base + c];
                if flip {
                    [t[0], t[2], t[1]]
                } else {
                    t
                }
            };
            let added: Vec<[u32; 3]> = match mode {
                4 => order
                    .as_chunks::<3>()
                    .0
                    .iter()
                    .map(|&[a, b, c]| tri(a, b, c))
                    .collect(),
                5 => (2..order.len())
                    .map(|k| {
                        let (a, b) = if k % 2 == 0 {
                            (k - 2, k - 1)
                        } else {
                            (k - 1, k - 2)
                        };
                        tri(order[a], order[b], order[k])
                    })
                    .collect(),
                _ => (2..order.len())
                    .map(|k| tri(order[0], order[k - 1], order[k]))
                    .collect(),
            };
            self.triangles.extend(added);
            check_size(self.positions.len(), self.triangles.len())?;
        }
        Ok(())
    }

    /// Reads an accessor's components as f64. `float` restricts the component
    /// type; integer types are read as unnormalized values.
    fn accessor(&self, a: usize, float: Option<u64>, shape: &str) -> Result<Vec<f64>, String> {
        let bad = || "Malformed glTF accessor".to_string();
        let acc = list(self.doc, "accessors").get(a).ok_or_else(bad)?;
        let kind = acc["componentType"].as_u64().ok_or_else(bad)?;
        if acc["type"].as_str() != Some(shape) || float.is_some_and(|f| f != kind) {
            return Err("glTF mesh data type isn't supported".into());
        }
        let size = match kind {
            5121 => 1,
            5123 => 2,
            5125 | 5126 => 4,
            _ => return Err("glTF mesh data type isn't supported".into()),
        };
        let width = if shape == "VEC3" { 3 } else { 1 };
        let count = acc["count"].as_u64().ok_or_else(bad)? as usize;
        if count > 3 * MAX_TRIANGLES {
            return Err(check_size(count, count).unwrap_err());
        }
        let view = list(self.doc, "bufferViews")
            .get(index(&acc["bufferView"])?)
            .ok_or_else(bad)?;
        let buffer = self.buffers.get(index(&view["buffer"])?).ok_or_else(bad)?;
        // Offsets come from the file, so every sum is checked. glTF allows
        // strides from one element up to 252 bytes.
        let element = (size * width) as u64;
        let view_start = view["byteOffset"].as_u64().unwrap_or(0);
        let start = view_start.checked_add(acc["byteOffset"].as_u64().unwrap_or(0));
        let end = view_start.checked_add(view["byteLength"].as_u64().ok_or_else(bad)?);
        let stride = match &view["byteStride"] {
            Value::Null => element,
            s => s
                .as_u64()
                .filter(|s| (element..=252).contains(s))
                .ok_or_else(bad)?,
        };
        let needed = match count {
            0 => start,
            _ => stride
                .checked_mul(count as u64 - 1)
                .and_then(|n| n.checked_add(start?))
                .and_then(|n| n.checked_add(element)),
        };
        let (Some(start), Some(end), Some(needed)) = (start, end, needed) else {
            return Err(bad());
        };
        if needed > end || end > buffer.len() as u64 {
            return Err(bad());
        }
        let (start, stride) = (start as usize, stride as usize);
        let mut out = Vec::with_capacity(count * width);
        for e in 0..count {
            for c in 0..width {
                let o = start + e * stride + c * size;
                let b = &buffer[o..o + size];
                out.push(match kind {
                    5121 => b[0] as f64,
                    5123 => u16::from_le_bytes([b[0], b[1]]) as f64,
                    5125 => u32::from_le_bytes(b.try_into().unwrap()) as f64,
                    _ => {
                        let v = f32::from_le_bytes(b.try_into().unwrap());
                        if !v.is_finite() {
                            return Err(bad());
                        }
                        v as f64
                    }
                });
            }
        }
        Ok(out)
    }
}

fn node_matrix(node: &Value) -> Mat4 {
    let floats = |key: &str, n: usize| -> Option<Vec<f32>> {
        let v: Vec<f32> = list(node, key)
            .iter()
            .filter_map(|x| x.as_f64().map(|x| x as f32))
            .collect();
        (v.len() == n && v.iter().all(|x| x.is_finite())).then_some(v)
    };
    if let Some(m) = floats("matrix", 16) {
        return Mat4(m.try_into().unwrap());
    }
    let t = floats("translation", 3).unwrap_or(vec![0.0; 3]);
    let r = floats("rotation", 4).unwrap_or(vec![0.0, 0.0, 0.0, 1.0]);
    let s = floats("scale", 3).unwrap_or(vec![1.0; 3]);
    Mat4::from_trs(
        [t[0], t[1], t[2]],
        [r[0], r[1], r[2], r[3]],
        [s[0], s[1], s[2]],
    )
}

#[cfg(test)]
mod tests {
    use super::super::load;
    use super::super::tests::write;
    use super::*;

    /// A triangle in a glTF whose node moves it +10 on x.
    fn triangle_gltf(uri: &str) -> String {
        format!(
            r#"{{"asset":{{"version":"2.0"}},"scene":0,"scenes":[{{"nodes":[0]}}],
            "nodes":[{{"mesh":0,"translation":[10,0,0]}}],
            "meshes":[{{"primitives":[{{"attributes":{{"POSITION":0}},"indices":1}}]}}],
            "buffers":[{{"uri":"{uri}","byteLength":42}}],
            "bufferViews":[{{"buffer":0,"byteOffset":0,"byteLength":36}},
                           {{"buffer":0,"byteOffset":36,"byteLength":6}}],
            "accessors":[{{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3"}},
                         {{"bufferView":1,"componentType":5123,"count":3,"type":"SCALAR"}}]}}"#
        )
    }

    fn triangle_bin() -> Vec<u8> {
        let mut bin = Vec::new();
        for v in [0.0f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0] {
            bin.extend(v.to_le_bytes());
        }
        for i in [0u16, 1, 2] {
            bin.extend(i.to_le_bytes());
        }
        bin
    }

    fn encode64(bytes: &[u8]) -> String {
        const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        bytes
            .chunks(3)
            .flat_map(|c| {
                let n = (c[0] as u32) << 16
                    | (*c.get(1).unwrap_or(&0) as u32) << 8
                    | *c.get(2).unwrap_or(&0) as u32;
                (0..=c.len()).map(move |k| A[(n >> (18 - 6 * k)) as usize & 63] as char)
            })
            .collect()
    }

    #[test]
    fn gltf_reads_data_uris_sibling_files_and_node_transforms() {
        let dir = tempfile::tempdir().unwrap();
        let data = format!(
            "data:application/octet-stream;base64,{}",
            encode64(&triangle_bin())
        );
        let (p, t) = gltf(triangle_gltf(&data).as_bytes(), dir.path()).unwrap();
        assert_eq!(t, vec![[0, 1, 2]]);
        assert_eq!(p[1], [11.0, 0.0, 0.0]);

        write(dir.path(), "tri.bin", &triangle_bin());
        let path = write(dir.path(), "tri.gltf", triangle_gltf("tri.bin").as_bytes());
        assert_eq!(load(&path).unwrap().triangles.len(), 1);
    }

    #[test]
    fn gltf_refuses_buffers_outside_its_folder() {
        let root = tempfile::tempdir().unwrap();
        let inner = root.path().join("inner");
        fs::create_dir(&inner).unwrap();
        write(root.path(), "tri.bin", &triangle_bin());
        for uri in ["../tri.bin", "https://example.com/tri.bin", "/etc/passwd"] {
            let err = gltf(triangle_gltf(uri).as_bytes(), &inner).unwrap_err();
            assert!(err.contains("outside"), "{uri}: {err}");
        }
        std::os::unix::fs::symlink(root.path().join("tri.bin"), inner.join("link.bin")).unwrap();
        assert!(gltf(triangle_gltf("link.bin").as_bytes(), &inner).is_err());
    }

    #[test]
    fn gltf_buffer_fifo_is_refused_without_blocking() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pipe.bin");
        let fifo = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()).unwrap();
        // SAFETY: `fifo` is a valid NUL-terminated path for the call's duration.
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        let folder = dir.path().to_path_buf();
        let (send, recv) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            send.send(gltf(triangle_gltf("pipe.bin").as_bytes(), &folder))
                .ok();
        });
        let result = recv
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("reading a FIFO buffer blocked");
        assert!(result.is_err());
    }

    #[test]
    fn gltf_malformed_strides_and_offsets_are_errors() {
        let data = format!(
            "data:application/octet-stream;base64,{}",
            encode64(&triangle_bin())
        );
        let good = triangle_gltf(&data);
        let view = r#"{"buffer":0,"byteOffset":0,"byteLength":36}"#;
        let max = u64::MAX;
        for bad_view in [
            format!(r#"{{"buffer":0,"byteOffset":0,"byteLength":36,"byteStride":{max}}}"#),
            r#"{"buffer":0,"byteOffset":0,"byteLength":36,"byteStride":4}"#.to_string(),
            r#"{"buffer":0,"byteOffset":0,"byteLength":36,"byteStride":-12}"#.to_string(),
            format!(r#"{{"buffer":0,"byteOffset":{max},"byteLength":36}}"#),
            format!(r#"{{"buffer":0,"byteOffset":1,"byteLength":{max}}}"#),
        ] {
            let doc = good.replacen(view, &bad_view, 1);
            assert_ne!(doc, good);
            let err = gltf(doc.as_bytes(), Path::new(".")).unwrap_err();
            assert!(err.contains("Malformed"), "{bad_view}: {err}");
        }
        let offset = format!(r#""componentType":5126,"byteOffset":{max},"#);
        let doc = good.replacen(r#""componentType":5126,"#, &offset, 1);
        assert!(gltf(doc.as_bytes(), Path::new(".")).is_err());
    }

    #[test]
    fn gltf_shared_children_stop_at_the_visit_bound() {
        // Each node lists the next one twice, so a full walk visits 2^40 nodes.
        let nodes: Vec<String> = (0..40)
            .map(|i| format!(r#"{{"children":[{0},{0}]}}"#, i + 1))
            .chain(["{}".to_string()])
            .collect();
        let doc = format!(
            r#"{{"scenes":[{{"nodes":[0]}}],"nodes":[{}]}}"#,
            nodes.join(",")
        );
        let err = gltf(doc.as_bytes(), Path::new(".")).unwrap_err();
        assert!(err.contains("too large"), "{err}");
    }

    #[test]
    fn glb_reads_its_binary_chunk() {
        let mut json = triangle_gltf("").replace(r#""uri":"","#, "").into_bytes();
        while !json.len().is_multiple_of(4) {
            json.push(b' ');
        }
        let bin = {
            let mut b = triangle_bin();
            b.resize(44, 0);
            b
        };
        let mut glb = b"glTF".to_vec();
        glb.extend(2u32.to_le_bytes());
        glb.extend(((12 + 8 + json.len() + 8 + bin.len()) as u32).to_le_bytes());
        glb.extend((json.len() as u32).to_le_bytes());
        glb.extend(0x4E4F534Au32.to_le_bytes());
        glb.extend(&json);
        glb.extend((bin.len() as u32).to_le_bytes());
        glb.extend(0x004E4942u32.to_le_bytes());
        glb.extend(&bin);
        let dir = tempfile::tempdir().unwrap();
        let mesh = load(&write(dir.path(), "tri.glb", &glb)).unwrap();
        assert_eq!(mesh.triangles.len(), 1);
    }
}
