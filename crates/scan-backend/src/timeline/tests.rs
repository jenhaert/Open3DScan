use super::*;

fn sample(t: &mut Timeline, x: f64) {
    let pts: Vec<_> = (0..10)
        .flat_map(|i| (0..10).map(move |j| [x + i as f64 * 0.1, j as f64 * 0.1, 0.]))
        .collect();
    let rays = vec![[0., 0., 1.]; pts.len()];
    let markers = vec![
        MarkerHole {
            center_mm: [x, 0., 0.],
            normal: [0., 0., 1.],
            inner_diameter_mm: 3.
        };
        4
    ];
    t.push(20000, false, pts, rays, None, markers);
}

#[test]
fn rewind_removes_only_later_geometry_and_keeps_old_branch() {
    let mut t = Timeline::new(0.1, 2.0, [42; 32], NoiseFilter::Off);
    sample(&mut t, 0.);
    sample(&mut t, 30.);
    let before = t.rebuild(2).unwrap();
    let short = t.rebuild(1).unwrap();
    assert!(short.voxel_count() < before.voxel_count());
    assert!(short.extract_mesh(1.).vertices.iter().all(|p| p[0] < 10.));
    t.cursor = 1;
    sample(&mut t, -30.);
    assert_eq!(t.frames.len(), 3);
    let fork = t.rebuild(3).unwrap().extract_mesh(1.);
    assert!(fork.vertices.iter().any(|p| p[0] < -20.));
    assert!(fork.vertices.iter().all(|p| p[0] < 10.));
    assert!(
        t.rebuild(2)
            .unwrap()
            .extract_mesh(1.)
            .vertices
            .iter()
            .any(|p| p[0] > 20.)
    );
    assert!(t.rebuild(0).is_err() && t.rebuild(4).is_err());
}

#[test]
fn project_envelope_is_lossless_and_checks_corruption() {
    let mut t = Timeline::new(0.1, 2., [3; 32], NoiseFilter::Off);
    sample(&mut t, 1.);
    sample(&mut t, 3.);
    t.cursor = 1;
    let original = vec![123; 100000];
    let mut packed = pack(&original, &t).unwrap();
    assert!(packed.len() < original.len());
    let (source, restored) = unpack(&packed).unwrap();
    assert_eq!(source, original);
    assert_eq!(restored.cursor, 1);
    assert_eq!(restored.frames[1].points, t.frames[1].points);
    assert_eq!(restored.frames[1].markers[0].center_mm, [3., 0., 0.]);
    assert!(unpack(&packed[..packed.len() - 4]).is_err());
    packed[23] ^= 1;
    assert!(unpack(&packed).is_err());
}
