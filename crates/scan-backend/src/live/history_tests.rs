use super::*;
use scan_api::{NoiseFilter, ProjectCmd};
use scan_io::raw_recording::RawReader;

fn finish(b: &mut LiveScannerBackend) {
    b.state.device.session_state = ScanSessionState::Ready;
    b.finish_resume();
    b.publish_surface();
    b.clear_stream_preview_state();
    b.fusion.share_volume().unwrap();
    b.poll_fusion_updates();
    b.poll_final_surface();
    assert!(b.final_surface.is_none());
}

#[test]
#[ignore = "SCAN_BLUE_RAW and SCAN_BLUE_START_US: calibrated seven-line recording with visible markers"]
fn timeline_real_recording() {
    let mut b = LiveScannerBackend::offline();
    let mode = ScanMode::BlueLaser7Line;
    let id = b.store.alloc_id();
    b.state.device.scan_mode = mode;
    b.state.device.capabilities.apply_mode_distance_bounds(mode);
    b.state.device.tracking_mode = TrackingMode::Marker;
    b.state.device.driver_id = "creality-raptor".into();
    let device = ScannerId("offline-replay".into());
    b.state.device.active_scanner_id = Some(device.clone());
    let driver = b.registry.driver_for("creality-raptor").unwrap();
    b.pipeline =
        DepthPipeline::cpu_reference(profile_from_overrides(&driver.compute_overrides(mode)));
    let mm = 0.1;
    b.state.device.live_resolution = ResolutionMode::Fixed { voxel_mm: mm };
    b.state.device.noise_filter = NoiseFilter::Classic;
    b.pipeline.profile.tsdf.voxel_size_mm = mm;
    b.reset_live_fusion(mm).unwrap();
    b.store.volumes.insert(id, b.fusion.share_volume().unwrap());
    b.state.scene.push(SceneNode {
        id,
        name: "test".into(),
        kind: SceneNodeKind::PointCloud,
        visible: true,
        locked: false,
        vertex_count: 0,
        triangle_count: 0,
        bounds_mm: [[0.; 3]; 2],
        transform: identity_mat4(),
    });
    b.store
        .clouds
        .insert(id, Arc::new(PointCloudBuffer::default()));
    b.active_scan_node = Some(id);
    b.state.active_node = Some(id);
    b.state.device.session_state = ScanSessionState::Scanning;
    b.capture_after_us = 0;
    let src = std::env::var_os("SCAN_BLUE_RAW").unwrap();
    let after = std::env::var("SCAN_BLUE_START_US")
        .unwrap()
        .parse::<i64>()
        .unwrap();
    let mut r =
        RawReader::open(std::io::BufReader::new(std::fs::File::open(src).unwrap())).unwrap();
    let mut sync = StereoSynchronizer::default();
    let path =
        std::env::temp_dir().join(format!("timeline-test-{}.raptor-proj", std::process::id()));
    assert!(!path.exists());
    let mut n = 0;
    let mut old_len = 0;
    while let Some(rec) = r.next_record().unwrap() {
        if rec.kind == StreamKind::CalibBlob
            && rec.sequence == scan_cal::capture::ACTIVE_CALIBRATION_RECORD_ID
        {
            b.calibration =
                Some(scan_cal::capture::decode_active_calibration(&rec.payload).unwrap());
            b.timeline_start(id);
        }
        if rec.timestamp_us < after || !matches!(rec.kind, StreamKind::Ir1 | StreamKind::Ir2) {
            continue;
        }
        let (width, height) = (u32::from(rec.width), u32::from(rec.height));
        let Ok(gray8) =
            scan_driver::rle::decode_mjpg_gray(&rec.payload, width as usize, height as usize)
        else {
            continue;
        };
        let (sequence, timestamp_us) = (rec.sequence, rec.timestamp_us);
        let pkt = if rec.kind == StreamKind::Ir1 {
            SessionPacket::Ir1 {
                sequence,
                timestamp_us,
                width,
                height,
                gray8,
                is_laser_frame: true,
            }
        } else {
            SessionPacket::Ir2 {
                sequence,
                timestamp_us,
                width,
                height,
                gray8,
            }
        };
        let Some(pair) = sync.push(pkt) else { continue };
        b.process_pair(pair);
        n += 1;
        if ![70, 120, 165].contains(&n) {
            continue;
        }
        finish(&mut b);
        let t = b.snapshot().timelines[0].clone();
        eprintln!(
            "pairs={n} frames={} points={} markers={}",
            t.frames,
            b.store.clouds[&id].positions.len(),
            b.store.clouds[&id].markers.len()
        );
        assert!(t.frames > old_len && t.cursor == t.frames);
        assert_eq!(b.state.scene.len(), 1);
        assert_eq!(b.state.scene[0].id, id);
        if old_len > 0 {
            assert_eq!(
                t.steps[old_len].parent,
                old_len - 10,
                "discarded tail must not be re-integrated"
            );
        }
        if n == 165 {
            break;
        }
        old_len = t.frames;
        b.send_inner(UiCommand::Project(ProjectCmd::SaveProject(path.clone())))
            .unwrap();
        eprintln!(
            "compressed project bytes={}",
            path.metadata().unwrap().len()
        );
        b.send_inner(UiCommand::Project(ProjectCmd::OpenProject(path.clone())))
            .unwrap();
        assert_eq!(b.snapshot().timelines[0].frames, t.frames);
        let epoch = b.state.project_epoch;
        assert!(b.seek_scan(id, epoch + 1, 1).is_err());
        let previous = b.store.clouds[&id].clone();
        b.seek_scan(id, epoch, t.frames - 10).unwrap();
        assert_eq!(b.snapshot().timelines[0].cursor, t.frames - 10);
        assert_ne!(b.store.clouds[&id].positions, previous.positions);
        b.send_inner(UiCommand::Scene(SceneCmd::Undo)).unwrap();
        assert_eq!(b.store.clouds[&id].positions, previous.positions);
        b.send_inner(UiCommand::Scene(SceneCmd::Redo)).unwrap();
        b.state.device.live_resolution = ResolutionMode::Fixed { voxel_mm: 0.5 };
        assert!(b.prepare_resume(id, epoch).is_err());
        b.state.device.live_resolution = ResolutionMode::Fixed { voxel_mm: mm };
        let unchanged = b.store.clouds[&id].clone();
        let attempt = b.prepare_resume(id, epoch).unwrap();
        b.fusion.adopt(attempt.volume.clone()).unwrap();
        b.resume_setup(attempt);
        finish(&mut b);
        assert!(Arc::ptr_eq(&unchanged, &b.store.clouds[&id]));
        assert_eq!(b.snapshot().timelines[0].cursor, t.frames - 10);
        let p = b.prepare_resume(id, epoch).unwrap();
        let cal = b.calibration.as_ref().unwrap();
        assert!(p.compatible(&ScannerId("other".into()), cal, 2.).is_err());
        p.compatible(&device, cal, b.pipeline.profile.tsdf.truncation_voxels)
            .unwrap();
        b.fusion.adopt(p.volume.clone()).unwrap();
        b.resume_setup(p);
        b.current_marker_pose = None;
        b.last_marker_timestamp = None;
        b.registration = LiveRegistration::default();
        b.reloc.reset();
        b.state.device.tracking_health = TrackingHealth::Idle;
        b.state.device.session_state = ScanSessionState::Scanning;
    }
    assert_eq!(n, 165);
    std::fs::remove_file(path).unwrap();
}
