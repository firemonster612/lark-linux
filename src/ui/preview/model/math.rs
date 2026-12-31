//! The little vector math the mesh readers and rasterizer share.

pub type Vec3 = [f32; 3];

pub fn sub(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

pub fn dot(a: Vec3, b: Vec3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

pub fn cross(a: Vec3, b: Vec3) -> Vec3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

pub fn length(a: Vec3) -> f32 {
    dot(a, a).sqrt()
}

/// The unit vector along `a`, or zero for a zero vector.
pub fn normalize(a: Vec3) -> Vec3 {
    let l = length(a);
    if l > 0.0 {
        a.map(|v| v / l)
    } else {
        [0.0; 3]
    }
}

/// A column-major 4x4 affine transform, as glTF stores it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mat4(pub [f32; 16]);

impl Mat4 {
    pub const IDENTITY: Mat4 = Mat4([
        1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
    ]);

    fn at(&self, row: usize, col: usize) -> f32 {
        self.0[col * 4 + row]
    }

    pub fn mul(&self, other: &Mat4) -> Mat4 {
        let mut m = [0.0; 16];
        for col in 0..4 {
            for row in 0..4 {
                m[col * 4 + row] = (0..4).map(|k| self.at(row, k) * other.at(k, col)).sum();
            }
        }
        Mat4(m)
    }

    pub fn transform(&self, p: Vec3) -> Vec3 {
        [0, 1, 2].map(|r| {
            self.at(r, 0) * p[0] + self.at(r, 1) * p[1] + self.at(r, 2) * p[2] + self.at(r, 3)
        })
    }

    /// The determinant of the linear part. Negative means a mirror, which
    /// flips triangle winding.
    pub fn determinant(&self) -> f32 {
        let c = |i: usize| [self.at(0, i), self.at(1, i), self.at(2, i)];
        dot(c(0), cross(c(1), c(2)))
    }

    /// Translation, then rotation by the unit quaternion `[x, y, z, w]`, then
    /// scale, composed as glTF's T * R * S.
    pub fn from_trs(t: Vec3, q: [f32; 4], s: Vec3) -> Mat4 {
        let [x, y, z, w] = q;
        let r = [
            [
                1.0 - 2.0 * (y * y + z * z),
                2.0 * (x * y + z * w),
                2.0 * (x * z - y * w),
            ],
            [
                2.0 * (x * y - z * w),
                1.0 - 2.0 * (x * x + z * z),
                2.0 * (y * z + x * w),
            ],
            [
                2.0 * (x * z + y * w),
                2.0 * (y * z - x * w),
                1.0 - 2.0 * (x * x + y * y),
            ],
        ];
        let mut m = Mat4::IDENTITY.0;
        for col in 0..3 {
            for row in 0..3 {
                m[col * 4 + row] = r[col][row] * s[col];
            }
            m[12 + col] = t[col];
        }
        Mat4(m)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trs_rotates_then_translates() {
        // A quarter turn about z takes x to y.
        let h = std::f32::consts::FRAC_1_SQRT_2;
        let m = Mat4::from_trs([1.0, 0.0, 0.0], [0.0, 0.0, h, h], [2.0, 2.0, 2.0]);
        let p = m.transform([1.0, 0.0, 0.0]);
        assert!(length(sub(p, [1.0, 2.0, 0.0])) < 1e-5, "{p:?}");
        assert!(
            Mat4::from_trs([0.0; 3], [0.0, 0.0, 0.0, 1.0], [-1.0, 1.0, 1.0]).determinant() < 0.0
        );
        assert_eq!(Mat4::IDENTITY.mul(&m), m);
    }
}
