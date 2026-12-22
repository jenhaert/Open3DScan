use super::*;
use std::io::{self, Cursor, Read};

fn invalid(s: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, s)
}
fn bytes<const N: usize>(r: &mut impl Read) -> io::Result<[u8; N]> {
    let mut b = [0; N];
    r.read_exact(&mut b)?;
    Ok(b)
}

pub(crate) fn encode_sources(sources: &[TsdfSource]) -> io::Result<Vec<u8>> {
    if sources.is_empty() {
        return Ok(Vec::new());
    }
    let mut out = b"SCNSRC01".to_vec();
    out.extend_from_slice(&(sources.len() as u32).to_le_bytes());
    for s in sources {
        out.extend_from_slice(&s.origin.0.to_le_bytes());
        out.push(u8::from(s.original));
        for f in s.pose.r.iter().flatten().chain(&s.pose.t) {
            out.extend_from_slice(&f.to_le_bytes());
        }
        out.extend_from_slice(&(s.support.len() as u64).to_le_bytes());
        for (p, owner) in s.support.iter().zip(&s.owners) {
            for f in p.iter().chain(owner) {
                out.extend_from_slice(&f.to_le_bytes());
            }
        }
        s.volume
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .write_snapshot(&mut out)?;
    }
    Ok(out)
}

pub(crate) fn decode_sources(data: &[u8]) -> io::Result<Vec<TsdfSource>> {
    if data.is_empty() {
        return Ok(Vec::new());
    }
    let mut r = Cursor::new(data);
    if &bytes::<8>(&mut r)? != b"SCNSRC01" {
        return Err(invalid("unsupported reconstruction payload"));
    }
    let count = u32::from_le_bytes(bytes(&mut r)?);
    let mut sources = Vec::new();
    for _ in 0..count {
        let origin = SceneNodeId(u64::from_le_bytes(bytes(&mut r)?));
        let original = bytes::<1>(&mut r)?[0];
        if original > 1 {
            return Err(invalid("invalid source provenance"));
        }
        let mut pose = Pose3::identity();
        for f in pose.r.iter_mut().flatten().chain(&mut pose.t) {
            *f = f64::from_le_bytes(bytes(&mut r)?);
            if !f.is_finite() {
                return Err(invalid("invalid source pose"));
            }
        }
        // inverse() assumes SE(3), not a general affine matrix.
        for i in 0..3 {
            for j in 0..3 {
                let dot: f64 = (0..3).map(|k| pose.r[i][k] * pose.r[j][k]).sum();
                if (dot - if i == j { 1.0 } else { 0.0 }).abs() > 1e-5 {
                    return Err(invalid("non-rigid source pose"));
                }
            }
        }
        let r0 = pose.r[0];
        let r1 = pose.r[1];
        let r2 = pose.r[2];
        let det = r0[0] * (r1[1] * r2[2] - r1[2] * r2[1]) - r0[1] * (r1[0] * r2[2] - r1[2] * r2[0])
            + r0[2] * (r1[0] * r2[1] - r1[1] * r2[0]);
        if (det - 1.0).abs() > 1e-5 {
            return Err(invalid("improper source rotation"));
        }
        let n = u64::from_le_bytes(bytes(&mut r)?);
        if n > (data.len() as u64 - r.position()) / 24 {
            return Err(invalid("truncated source support"));
        }
        let mut support = Vec::new();
        let mut owners = Vec::new();
        for _ in 0..n {
            let mut p = [0.0; 3];
            let mut owner = [0.0; 3];
            for f in p.iter_mut().chain(&mut owner) {
                *f = f32::from_le_bytes(bytes(&mut r)?);
                if !f.is_finite() {
                    return Err(invalid("invalid source support"));
                }
            }
            support.push(p);
            owners.push(owner);
        }
        let volume = Arc::new(Mutex::new(TsdfVolume::read_snapshot(&mut r)?));
        sources.push(TsdfSource {
            origin,
            original: original != 0,
            pose,
            support,
            owners,
            volume,
        });
    }
    if r.position() != data.len() as u64 {
        return Err(invalid("trailing reconstruction data"));
    }
    Ok(sources)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    #[test]
    fn reconstruction_roundtrips_retained_volume_snapshot_and_source_metadata() {
        let mut volume = TsdfVolume::new(1.0);
        let points = [[1.0, 2.0, 3.0]];
        let normals = [[0.0, 0.0, 1.0]];
        volume.integrate_points(&points, &normals, None, &Pose3::identity());
        let voxel_count = volume.voxel_count();
        let mut pose = Pose3::identity();
        pose.t = [4.0, 5.0, 6.0];
        let source = TsdfSource {
            origin: SceneNodeId(41),
            volume: Arc::new(Mutex::new(volume)),
            pose,
            support: vec![[1.0, 2.0, 3.0]],
            owners: vec![[5.0, 7.0, 9.0]],
            original: true,
        };

        let restored = decode_sources(&encode_sources(&[source]).unwrap()).unwrap();
        assert_eq!(restored.len(), 1);
        let restored = &restored[0];
        assert_eq!(restored.origin, SceneNodeId(41));
        assert!(restored.original);
        assert_eq!(restored.pose.t, [4.0, 5.0, 6.0]);
        assert_eq!(restored.support, vec![[1.0, 2.0, 3.0]]);
        assert_eq!(restored.owners, vec![[5.0, 7.0, 9.0]]);
        assert_eq!(
            restored
                .volume
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .voxel_count(),
            voxel_count
        );
    }

    #[test]
    fn reconstruction_rejects_reflections_as_nonrigid_scan_poses() {
        let mut pose = Pose3::identity();
        pose.r[0][0] = -1.0;
        let source = TsdfSource {
            origin: SceneNodeId(1),
            volume: Arc::new(Mutex::new(TsdfVolume::new(1.0))),
            pose,
            support: vec![],
            owners: vec![],
            original: true,
        };
        let bytes = encode_sources(&[source]).unwrap();
        assert!(
            decode_sources(&bytes).is_err(),
            "reflection is not an SE(3) scan alignment"
        );
    }

    #[test]
    fn frozen_snapshot_is_independent_of_later_volume_pose_and_support_mutation() {
        let volume = Arc::new(Mutex::new(TsdfVolume::new(1.0)));
        let mut source = TsdfSource {
            origin: SceneNodeId(7),
            volume: volume.clone(),
            pose: Pose3::identity(),
            support: vec![[1.0, 2.0, 3.0]],
            owners: vec![[1.0, 2.0, 3.0]],
            original: true,
        };
        volume.lock().unwrap().integrate_points(
            &[[1.0, 2.0, 3.0]],
            &[[0.0, 0.0, 1.0]],
            None,
            &Pose3::identity(),
        );
        let frozen = encode_sources(&[source.clone()]).unwrap();
        let frozen_hash: [u8; 32] = Sha256::digest(&frozen).into();
        source.pose.t = [99.0, 98.0, 97.0];
        source.support.clear();
        source.owners.clear();
        volume.lock().unwrap().integrate_points(
            &[[8.0, 9.0, 10.0]],
            &[[0.0, 1.0, 0.0]],
            None,
            &Pose3::identity(),
        );
        let decoded = decode_sources(&frozen).unwrap();
        assert_eq!(Sha256::digest(&frozen).as_slice(), frozen_hash);
        assert_eq!(decoded[0].pose.t, [0.0, 0.0, 0.0]);
        assert_eq!(decoded[0].support, vec![[1.0, 2.0, 3.0]]);
        assert_ne!(
            decoded[0].volume.lock().unwrap().voxel_count(),
            volume.lock().unwrap().voxel_count()
        );
    }
}
