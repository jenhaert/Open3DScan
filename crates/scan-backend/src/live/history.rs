//! Continue and rewind fixed Raptor marker scans without mutating earlier revisions.
use super::*;
use crate::timeline::{Shared, Stamp, Timeline};
use scan_slam::TsdfVolume;
use sha2::{Digest, Sha256};
use std::sync::Mutex;

pub(super) struct Pending {
    pub id: SceneNodeId,
    pub log: Shared,
    pub volume: Arc<Mutex<TsdfVolume>>,
    initial: usize,
    undo: crate::ops::SceneSnapshot,
}

fn geometry(c: &PointCloudBuffer) -> [u8; 32] {
    let mut hash = Sha256::new();
    hash.update((c.positions.len() as u64).to_le_bytes());
    for &v in c.positions.iter().flatten() {
        hash.update(v.to_le_bytes());
    }
    for m in &c.markers {
        for x in m
            .position_mm
            .into_iter()
            .chain(m.normal)
            .chain([m.diameter_mm])
        {
            hash.update(x.to_le_bytes());
        }
    }
    hash.finalize().into()
}

fn binding(id: &ScannerId, cal: &ScannerCalibration) -> [u8; 32] {
    let mut hash = Sha256::new();
    hash.update(id.0.as_bytes());
    hash.update(scan_cal::capture::encode_active_calibration(cal));
    hash.finalize().into()
}

fn markers_from(holes: &[MarkerHole]) -> Vec<DetectedMarker> {
    holes
        .iter()
        .map(|m| DetectedMarker {
            position_mm: m.center_mm.map(|v| v as f32),
            normal: m.normal.map(|v| v as f32),
            diameter_mm: m.inner_diameter_mm as f32,
            image_uv: [0.5; 2],
            distance_mm: 0.,
            curvature: [0.; 3],
            visible: false,
        })
        .collect()
}

impl LiveScannerBackend {
    pub(super) fn timeline_start(&mut self, node: SceneNodeId) {
        let d = &self.state.device;
        let (ResolutionMode::Fixed { voxel_mm }, Some(id), Some(cal)) = (
            d.live_resolution,
            d.active_scanner_id.as_ref(),
            self.calibration.as_ref(),
        ) else {
            return;
        };
        if d.scan_mode == ScanMode::BlueLaser7Line && d.tracking_mode == TrackingMode::Marker {
            let t = Timeline::new(
                voxel_mm,
                self.pipeline.profile.tsdf.truncation_voxels,
                binding(id, cal),
                d.noise_filter,
            );
            self.store.timelines.insert(node, Arc::new(Mutex::new(t)));
        }
    }

    pub(super) fn stamp(&self, timestamp: i64, holes: &[MarkerHole]) -> Option<Stamp> {
        let id = self.active_scan_node?;
        let log = if let Some(p) = &self.pending_resume {
            &p.log
        } else {
            self.store.timelines.get(&id)?
        };
        Some(Stamp {
            log: log.clone(),
            timestamp,
            markers: holes.iter().take(self.marker_map.len()).copied().collect(),
        })
    }

    pub(super) fn seal_history(&mut self, id: SceneNodeId) {
        if let (Some(t), Some(cloud)) = (self.store.timelines.get(&id), self.store.clouds.get(&id))
        {
            t.lock().unwrap().geometry = geometry(cloud);
        }
    }

    fn checked_log(&self, id: SceneNodeId, epoch: u64) -> Result<Timeline, String> {
        if self.session.is_some()
            || self.final_surface.is_some()
            || self.capture_finish.is_some()
            || self.recorder.is_some()
        {
            return Err("Scan zuerst beenden und Abschluss abwarten".into());
        }
        if self.state.project_epoch != epoch {
            return Err("Projekt wurde gewechselt".into());
        }
        let node = self
            .state
            .scene
            .iter()
            .find(|n| n.id == id)
            .ok_or("Scan fehlt")?;
        if node.locked
            || node.kind != SceneNodeKind::PointCloud
            || node.transform != identity_mat4()
        {
            return Err(
                "Nur unveränderte, entsperrte Scanquellen unterstützen die Zeitleiste".into(),
            );
        }
        let cloud = self.store.clouds.get(&id).ok_or("Punktwolke fehlt")?;
        let t = self
            .store
            .timelines
            .get(&id)
            .ok_or("Keine Messhistorie für diesen Scan")?
            .lock()
            .unwrap()
            .clone();
        if t.cursor == 0
            || geometry(cloud) != t.geometry
            || self.store.volume_poses.contains_key(&id)
        {
            return Err(
                "Geometrie oder Marker verändert – zuerst Bearbeitung rückgängig machen".into(),
            );
        }
        if let Some(s) = self.store.merged_sources.get(&id)
            && (s.len() != 1
                || s[0].origin != id
                || !s[0].original
                || s[0].pose != Pose3::identity())
        {
            return Err("Keine unveränderte Einzelquelle".into());
        }
        Ok(t)
    }

    pub(super) fn prepare_resume(&self, id: SceneNodeId, epoch: u64) -> Result<Pending, String> {
        let t = self.checked_log(id, epoch)?;
        let d = &self.state.device;
        if !matches!(d.live_resolution,ResolutionMode::Fixed{voxel_mm} if voxel_mm==t.voxel)
            || d.noise_filter != t.noise
            || d.scan_mode != ScanMode::BlueLaser7Line
            || d.tracking_mode != TrackingMode::Marker
        {
            return Err(format!(
                "Benötigt: 7 Linien, Marker, Fix {:.3} mm, Filter {:?}",
                t.voxel, t.noise
            ));
        }
        if self.store.clouds[&id].markers.len() < 4 {
            return Err("Mindestens vier gespeicherte Marker nötig".into());
        }
        let source = self
            .store
            .volumes
            .get(&id)
            .or_else(|| {
                self.store
                    .merged_sources
                    .get(&id)?
                    .first()
                    .map(|s| &s.volume)
            })
            .ok_or("TSDF fehlt")?;
        let v = source.lock().map_err(|_| "TSDF gesperrt")?;
        if v.voxel_size_mm != t.voxel || v.voxel_count() == 0 {
            return Err("Unpassendes TSDF".into());
        }
        if d.available_mb > 0 && v.chunk_bytes() as u64 / 1048576 + 512 > d.available_mb {
            return Err("Zu wenig freier Speicher für eine sichere Arbeitskopie".into());
        }
        let volume = Arc::new(Mutex::new(v.clone()));
        Ok(Pending {
            id,
            volume,
            initial: t.frames.len(),
            log: Arc::new(Mutex::new(t)),
            undo: self.store.capture_snapshot(&self.state, "Scan fortsetzen"),
        })
    }

    pub(super) fn resume_setup(&mut self, p: Pending) {
        self.marker_map.reset();
        self.marker_map_preloaded = true;
        self.resuming = true;
        self.gravity_locked = true;
        self.gravity_rot = Pose3::identity().r;
        self.world_origin_mm = Some([0.; 3]);
        self.scan_start_rot = Some(Pose3::identity().r);
        let cloud = &self.store.clouds[&p.id];
        self.marker_curvatures_cad.clear();
        for m in &cloud.markers {
            let opt = |v: [f32; 3]| [v[0] as f64, -(v[1] as f64), -(v[2] as f64)];
            self.marker_map
                .insert_frozen(opt(m.position_mm), opt(m.normal), m.diameter_mm.into());
            self.marker_curvatures_cad.push(m.curvature);
        }
        self.state.markers = cloud.markers.clone();
        self.state.device.total_points = cloud.positions.len();
        self.active_scan_node = Some(p.id);
        self.state.active_node = Some(p.id);
        if let Some(n) = self.state.scene.iter_mut().find(|n| n.id == p.id) {
            n.visible = true;
        }
        self.pending_resume = Some(p);
    }

    // Publish the private working volume only after the fusion worker has actually
    // integrated a relocalized frame. An empty attempt never replaces the source.
    pub(super) fn publish_resume(&mut self) -> bool {
        let Some(p) = &self.pending_resume else {
            return true;
        };
        if p.log.lock().unwrap().frames.len() == p.initial {
            return false;
        }
        let p = self.pending_resume.take().unwrap();
        self.store.push_undo(p.undo, &mut self.state);
        self.store.merged_sources.remove(&p.id);
        self.store.volumes.insert(p.id, p.volume);
        self.store.timelines.insert(p.id, p.log);
        true
    }

    pub(super) fn finish_resume(&mut self) {
        if self.pending_resume.is_some() {
            let _ = self.fusion.share_volume(); // FIFO barrier after the last admitted job
            if !self.publish_resume() {
                self.pending_resume = None;
                self.fusion.reset(self.fusion.voxel_size_mm());
                self.active_scan_node = None;
                push_log(
                    &mut self.state,
                    &mut self.events,
                    LogLevel::Info,
                    "Keine neue Messung integriert – Original unverändert",
                );
            }
        }
    }

    pub(super) fn seek_scan(
        &mut self,
        id: SceneNodeId,
        epoch: u64,
        frame: usize,
    ) -> Result<(), String> {
        let mut t = self.checked_log(id, epoch)?;
        if frame == t.cursor {
            return Ok(());
        }
        let mut v = t.rebuild(frame)?;
        let markers = &t.frames[frame - 1].markers;
        let (weight, obs, faces) = t.thresholds();
        if !markers.is_empty() {
            v.fill_marker_holes(markers, weight);
        }
        let mut mesh = v.extract_mesh_filtered(weight, obs, faces);
        if mesh.vertices.is_empty() && t.noise == scan_api::NoiseFilter::Classic {
            mesh = v.extract_mesh(1.);
        }
        if mesh.vertices.is_empty() {
            return Err("Noch keine Oberfläche an dieser Stelle – späteren Punkt wählen".into());
        }
        let undo = self.store.capture_snapshot(&self.state, "Zeitleiste");
        self.state.markers = markers_from(markers);
        self.state.device.detected_markers = self.state.markers.len();
        self.store.merged_sources.remove(&id);
        self.store.volumes.insert(id, Arc::new(Mutex::new(v)));
        t.cursor = frame;
        self.store.timelines.insert(id, Arc::new(Mutex::new(t)));
        self.active_scan_node = Some(id);
        self.state.active_node = Some(id);
        self.marker_map.reset();
        self.marker_map_preloaded = false;
        self.fusion
            .reset(self.store.timelines[&id].lock().unwrap().voxel);
        self.store.push_undo(undo, &mut self.state);
        self.apply_surface(mesh);
        self.active_scan_node = None;
        self.state.voxel_preview = None;
        Ok(())
    }
}
impl Pending {
    pub fn compatible(
        &self,
        id: &ScannerId,
        cal: &ScannerCalibration,
        trunc: f32,
    ) -> Result<(), String> {
        let t = self.log.lock().unwrap();
        if t.binding != binding(id, cal) || t.trunc != trunc {
            return Err("Scanner, Kalibrierung oder TSDF-Band weicht vom Original ab".into());
        }
        Ok(())
    }
}
