//! Conservative batch filling: use the same validated contours as manual picking.
use scan_geom::hole_patch::{boundary_rims, compatible, preview};

pub(super) fn fill(
    positions: &mut Vec<[f32; 3]>,
    tris: &mut Vec<[u32; 3]>,
    quads: &[[u32; 4]],
    limit: f32,
    curved: bool,
) -> usize {
    let rims = boundary_rims(positions, tris, quads);
    if !rims.iter().any(|r| r.perimeter_mm <= f64::from(limit)) {
        return 0;
    }
    let normals = scan_geom::recompute_normals_mixed(positions, tris, quads);
    // Only faces incident to a rim can conflict with its new diagonals.
    let mut owner = vec![usize::MAX; positions.len()];
    for (i, rim) in rims.iter().enumerate() {
        for &v in &rim.vertices { owner[v as usize] = i; }
    }
    let mut adjacent = vec![(Vec::new(), Vec::new()); rims.len()];
    for &t in tris.iter() {
        for v in t { if let Some(a) = adjacent.get_mut(owner[v as usize]) { a.0.push(t); } }
    }
    for &q in quads {
        for v in q { if let Some(a) = adjacent.get_mut(owner[v as usize]) { a.1.push(q); } }
    }
    let mut filled = 0;
    for (rim, (local_tris, local_quads)) in rims.iter().zip(adjacent) {
        if rim.perimeter_mm > f64::from(limit) || rim.vertices.len() > 256 { continue; }
        let Ok(patch) = preview(positions, &normals, rim, if curved { 1. } else { 0. }) else { continue };
        if !compatible(rim, &patch, &local_tris, &local_quads) { continue; }
        // Exterior contours have opposite winding. A tube end has transverse normals.
        // Reject both, as well as folded or degenerate patches.
        let point = |v: u32| positions.get(v as usize).copied().or(patch.center).unwrap();
        let aligned = patch.triangles.iter().all(|&[a,b,c]| {
            let p = point(a);
            let delta = |v| -> [f32; 3] { let q = point(v); std::array::from_fn(|k| q[k]-p[k]) };
            let [x,y,z] = delta(b);
            let [u,v,w] = delta(c);
            let n = [y*w-z*v, z*u-x*w, x*v-y*u];
            let len = n.iter().map(|x| x*x).sum::<f32>().sqrt();
            len.is_finite() && len > 1e-10 && [a,b,c].iter().all(|&i| {
                normals.get(i as usize).is_none_or(|m| (0..3).map(|k| n[k]*m[k]).sum::<f32>() > 0.5*len)
            })
        });
        if !aligned { continue; }
        if let Some(center) = patch.center { positions.push(center); }
        tris.extend(patch.triangles);
        filled += 1;
    }
    filled
}
