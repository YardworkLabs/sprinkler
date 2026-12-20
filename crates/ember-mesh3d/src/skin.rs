use ember_gfx::{Mat4, MeshData, Vec3};

use crate::cache::Vertex;

pub fn skin(mesh: &MeshData, bind_pose: &[Vertex], joints: &[Mat4], out: &mut [Vertex]) {
    for (i, (v, o)) in bind_pose.iter().zip(out).enumerate() {
        let (indices, weights) = (
            mesh.joints.get(i).copied().unwrap_or_default(),
            mesh.weights.get(i).copied().unwrap_or_default(),
        );
        let mut m = Mat4::ZERO;
        for (j, w) in indices.into_iter().zip(weights.to_array()) {
            if w != 0.0 {
                m += joints
                    .get(usize::from(j))
                    .copied()
                    .unwrap_or(Mat4::IDENTITY)
                    * w;
            }
        }
        *o = Vertex {
            position: m.transform_point3(v.position.into()).to_array(),
            normal: m
                .transform_vector3(v.normal.into())
                .normalize_or(Vec3::Y)
                .to_array(),
            ..*v
        };
    }
}

#[cfg(test)]
mod tests {
    use ember_gfx::{Quat, Vec4};

    use super::*;

    #[test]
    fn vertices_blend_their_joints() {
        let mesh = MeshData {
            positions: vec![Vec3::X, Vec3::X, Vec3::X],
            joints: vec![[0, 0, 0, 0], [0, 1, 0, 0], [5, 0, 0, 0]],
            weights: vec![Vec4::X, Vec4::new(0.5, 0.5, 0.0, 0.0), Vec4::X],
            ..Default::default()
        };
        let bind_pose = [Vertex {
            position: [1.0, 0.0, 0.0],
            normal: [1.0, 0.0, 0.0],
            uv: [0.5, 0.25],
            color: [1, 2, 3, 4],
        }; 3];
        let joints = [
            Mat4::from_translation(Vec3::Y),
            Mat4::from_rotation_translation(
                Quat::from_rotation_z(std::f32::consts::FRAC_PI_2),
                Vec3::ZERO,
            ),
        ];
        let mut out = [Vertex::default(); 3];
        skin(&mesh, &bind_pose, &joints, &mut out);
        let position = |i: usize| Vec3::from(out[i].position);
        assert_eq!(position(0), Vec3::new(1.0, 1.0, 0.0));
        assert!(
            position(1).abs_diff_eq(Vec3::new(0.5, 1.0, 0.0), 1e-6),
            "{}",
            position(1)
        );
        assert_eq!(position(2), Vec3::X, "an unknown joint is the identity");
        assert!(
            Vec3::from(out[1].normal).abs_diff_eq(Vec3::new(1.0, 1.0, 0.0).normalize(), 1e-6),
            "{:?}",
            out[1].normal
        );
        assert_eq!(out[0].normal, [1.0, 0.0, 0.0]);
        assert_eq!((out[2].uv, out[2].color), ([0.5, 0.25], [1, 2, 3, 4]));
    }
}
