use super::super::{handle_project_cmd, sources};
use super::*;
use scan_api::{FusionAction, FusionRecipe, PointCloudBuffer, ProjectCmd, ScanSessionState};
use std::sync::Mutex;

fn sample() -> (SceneStore, AppStateSnapshot) {
    let mut store = SceneStore::new();
    let id = store.alloc_id();
    let mut v = TsdfVolume::new(0.5);
    let mut pts = vec![];
    for i in -12..=12 {
        for j in -12..=12 {
            for k in -2..=1 {
                pts.push([
                    i as f32,
                    j as f32,
                    k as f32,
                    0.5 * (k as f32 + 0.5) + if i % 3 == 0 { 0.034 } else { -0.034 },
                ]);
            }
        }
    }
    for _ in 0..6 {
        v.integrate_samples(&pts);
    }
    let m = v.extract_mesh(1.0);
    let count = m.vertices.len();
    let mut s = AppStateSnapshot {
        active_node: Some(id),
        ..Default::default()
    };
    s.scene.push(SceneNode {
        id,
        kind: SceneNodeKind::PointCloud,
        name: "Plane".into(),
        visible: true,
        locked: false,
        vertex_count: count,
        triangle_count: 0,
        bounds_mm: compute_bounds(&m.vertices),
        transform: identity_mat4(),
    });
    store.volumes.insert(id, Arc::new(Mutex::new(v)));
    store.clouds.insert(
        id,
        Arc::new(PointCloudBuffer {
            positions: m.vertices,
            normals: m.normals,
            colors_rgba: vec![[128, 128, 128, 255]; count],
            selected: vec![false; count],
            revision: 12,
            point_spacing_mm: 0.5,
            ..Default::default()
        }),
    );
    (store, s)
}

#[test]
fn fusion_preview_merged_copies_keep_independent_fields_and_pose() {
    let (mut store, mut state) = sample();
    let source = state.active_node.unwrap();
    let mut fields = store.sources_for(source);
    let mut other = fields[0].clone();
    other.origin = store.alloc_id();
    other.pose.r = [[0., 0., 1.], [0., 1., 0.], [-1., 0., 0.]];
    other.pose.t = [123., 0., -50.];
    fields.push(other);
    store.merged_sources.insert(source, fields);
    let mut events = vec![];
    let mut results = vec![];
    for flat in [0.2, 0.9] {
        state.active_node = Some(source);
        state.scene[0].visible = true;
        let cmd = |action| MeshCmd::SmoothFusion {
            source,
            project_epoch: 0,
            recipe: FusionRecipe {
                flat,
                round: flat,
                ..Default::default()
            },
            action,
        };
        handle_mesh_cmd(
            &mut store,
            &mut state,
            &mut events,
            cmd(FusionAction::Preview),
        )
        .unwrap();
        let p = state.fusion_preview.as_ref().unwrap();
        assert!(
            p.cloud
                .positions
                .iter()
                .zip(&store.clouds[&source].positions)
                .any(|(q, r)| {
                    let dx = q[0] - r[0];
                    let dz = q[2] - r[2];
                    dx.abs() > 0.00001 && (dx - dz).abs() < 0.000001
                })
        );
        let apply = cmd(FusionAction::Apply(p.cloud.revision));
        handle_mesh_cmd(&mut store, &mut state, &mut events, apply).unwrap();
        results.push(state.active_node.unwrap());
    }
    super::super::handle_edit_cmd(
        &mut store,
        &mut state,
        &mut events,
        scan_api::EditCmd::MergeScans {
            sources: results,
            voxel_mm: 0.5,
        },
    )
    .unwrap();
    assert_eq!(store.sources_for(state.active_node.unwrap()).len(), 4);
}

#[test]
fn fusion_preview_is_atomic_and_filters_a_real_volume_not_just_colors() {
    let (mut store, mut state) = sample();
    let source = state.active_node.unwrap();
    let recipe = FusionRecipe::default();
    let cmd = |action| MeshCmd::SmoothFusion {
        source,
        project_epoch: 0,
        recipe,
        action,
    };
    let base = sources::encode_sources(&store.sources_for(source)).unwrap();
    let mut events = vec![];
    state.device.session_state = ScanSessionState::Paused;
    assert!(
        handle_mesh_cmd(
            &mut store,
            &mut state,
            &mut events,
            cmd(FusionAction::Preview)
        )
        .is_err()
    );
    state.device.session_state = ScanSessionState::Ready;
    handle_mesh_cmd(
        &mut store,
        &mut state,
        &mut events,
        cmd(FusionAction::Preview),
    )
    .unwrap();
    assert_eq!(store.clouds.len(), 1);
    assert!(!state.can_undo);
    let p = state.fusion_preview.clone().unwrap();
    assert!(p.changed_voxels > 0 && p.peak_mm > 0. && p.peak_mm <= recipe.limit_mm);
    assert_ne!(p.cloud.positions, store.clouds[&source].positions);
    assert_ne!(p.cloud.colors_rgba, store.clouds[&source].colors_rgba);
    let wrong = MeshCmd::SmoothFusion {
        source,
        project_epoch: 0,
        recipe: FusionRecipe { edge: 0., ..recipe },
        action: FusionAction::Apply(p.cloud.revision),
    };
    assert!(handle_mesh_cmd(&mut store, &mut state, &mut events, wrong).is_err());
    let apply = cmd(FusionAction::Apply(p.cloud.revision));
    let v = store.volumes[&source].clone();
    let old = v.lock().unwrap().clone();
    v.lock().unwrap().integrate_samples(&[[1., 1., 0., 0.07]]);
    assert!(handle_mesh_cmd(&mut store, &mut state, &mut events, apply.clone()).is_err());
    assert_eq!(store.clouds.len(), 1);
    *v.lock().unwrap() = old;
    handle_mesh_cmd(&mut store, &mut state, &mut events, apply).unwrap();
    let id = state.active_node.unwrap();
    assert_ne!(source, id);
    assert_eq!(p.cloud.positions, store.clouds[&id].positions);
    assert_eq!(
        store.clouds[&id].colors_rgba,
        store.clouds[&source].colors_rgba
    );
    assert!(state.fusion_preview.is_none());
    assert_eq!(
        base,
        sources::encode_sources(&store.sources_for(source)).unwrap()
    );
    let copy = store.sources_for(id);
    assert!(!copy[0].original);
    assert_eq!(copy[0].support, store.sources_for(source)[0].support);
    assert_eq!(copy[0].owners, store.clouds[&id].positions);
    assert_ne!(
        copy[0].volume.lock().unwrap().extract_mesh(1.).vertices,
        v.lock().unwrap().extract_mesh(1.).vertices
    );
    let path = std::env::temp_dir().join(format!("fusion-test-{}.raptor-proj", std::process::id()));
    assert!(!path.exists());
    handle_project_cmd(
        &mut store,
        &mut state,
        &mut events,
        ProjectCmd::SaveProject(path.clone()),
    )
    .unwrap();
    assert!(store.undo(&mut state, &mut events));
    assert!(state.scene[0].visible && !store.clouds.contains_key(&id));
    handle_project_cmd(
        &mut store,
        &mut state,
        &mut events,
        ProjectCmd::OpenProject(path.clone()),
    )
    .unwrap();
    std::fs::remove_file(path).unwrap();
    assert_eq!(
        sources::encode_sources(&copy).unwrap(),
        sources::encode_sources(&store.sources_for(id)).unwrap()
    );
    handle_mesh_cmd(
        &mut store,
        &mut state,
        &mut events,
        MeshCmd::GoalMesh {
            source: id,
            goals: scan_api::MeshGoals::METROLOGY,
            method: Some(scan_api::ReconstructionMethod::SurfaceNets),
            topology: None,
        },
    )
    .unwrap();
    assert!(!store.meshes[&state.active_node.unwrap()].indices.is_empty());
}

#[test]
#[ignore = "private project supplied via SCAN_FUSION_PROJECT"]
fn fusion_private_roundtrip() {
    let path = std::path::PathBuf::from(std::env::var_os("SCAN_FUSION_PROJECT").unwrap());
    let mut store = SceneStore::new();
    let mut s = AppStateSnapshot::default();
    let mut ev = vec![];
    handle_project_cmd(
        &mut store,
        &mut s,
        &mut ev,
        ProjectCmd::OpenProject(path.clone()),
    )
    .unwrap();
    let source = s
        .scene
        .iter()
        .filter(|n| n.kind == SceneNodeKind::PointCloud && n.vertex_count > 0)
        .max_by_key(|n| n.vertex_count)
        .unwrap()
        .id;
    let n = s.scene.iter_mut().find(|n| n.id == source).unwrap();
    n.locked = false;
    n.visible = true;
    s.active_node = Some(source);
    let epoch = s.project_epoch;
    let cmd = |action| MeshCmd::SmoothFusion {
        source,
        project_epoch: epoch,
        recipe: Default::default(),
        action,
    };
    println!(
        "{} points, {} retained sources",
        store.clouds[&source].positions.len(),
        store.sources_for(source).len()
    );
    handle_mesh_cmd(&mut store, &mut s, &mut ev, cmd(FusionAction::Preview)).unwrap();
    let p = s.fusion_preview.clone().unwrap();
    println!(
        "changed voxels {} coverage {} peak {} rms {}",
        p.changed_voxels, p.supported, p.peak_mm, p.rms_mm
    );
    handle_mesh_cmd(
        &mut store,
        &mut s,
        &mut ev,
        cmd(FusionAction::Apply(p.cloud.revision)),
    )
    .unwrap();
    let id = s.active_node.unwrap();
    assert_eq!(p.cloud.positions, store.clouds[&id].positions);
    handle_mesh_cmd(
        &mut store,
        &mut s,
        &mut ev,
        MeshCmd::GoalMesh {
            source: id,
            goals: scan_api::MeshGoals::METROLOGY,
            method: Some(scan_api::ReconstructionMethod::SurfaceNets),
            topology: None,
        },
    )
    .unwrap();
    let mesh = s.active_node.unwrap();
    println!("triangles {}", store.meshes[&mesh].indices.len());
    let out = path.with_file_name("fusion-output.raptor-proj");
    assert!(!out.exists());
    handle_project_cmd(
        &mut store,
        &mut s,
        &mut ev,
        ProjectCmd::SaveProject(out.clone()),
    )
    .unwrap();
    handle_project_cmd(&mut store, &mut s, &mut ev, ProjectCmd::OpenProject(out)).unwrap();
    assert!(!store.sources_for(id).is_empty());
    assert_eq!(p.cloud.positions, store.clouds[&id].positions);
    assert!(!store.meshes[&mesh].indices.is_empty());
}
