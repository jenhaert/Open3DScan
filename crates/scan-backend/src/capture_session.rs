//! Bounded, lossless derived sidecar archival, separate from immutable raw capture.
use std::{fs::{File, OpenOptions}, io::{self, BufReader, BufWriter, Read}, path::{Path, PathBuf}, sync::mpsc::{self, SyncSender}, thread::{self, JoinHandle}};
use scan_io::derived::{DerivedRecord, DerivedWriter, FrameDerived, RawReference};

/// Publish a complete report without replacing any file or following a target
/// symlink. A same-directory hard link gives atomic no-clobber publication.
pub(super) fn publish_integrity_report(path: &Path, text: &str) -> io::Result<()> {
    use std::io::Write;
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let temp = path.with_extension(format!("integrity-tmp-{}-{}", std::process::id(), NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    let mut file = OpenOptions::new().write(true).create_new(true).open(&temp)?;
    let result = (|| {
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        std::fs::hard_link(&temp, path)
    })();
    drop(file);
    let cleanup = std::fs::remove_file(&temp);
    result.and(cleanup)
}

/// Four queued frames impose backpressure; no `try_send`, pruning, or silent drop.
pub(super) struct DerivedArchive {
    pub path: PathBuf,
    sender: Option<SyncSender<FrameDerived>>,
    worker: Option<JoinHandle<io::Result<()>>>,
}
impl DerivedArchive {
    pub fn create(raw: &Path) -> io::Result<Self> {
        let path = raw.with_extension("raptor-derv");
        let file = OpenOptions::new().write(true).create_new(true).open(&path)?;
        let reference = RawReference { name: raw.file_name().and_then(|s| s.to_str()).ok_or_else(|| io::Error::other("raw name is not UTF-8"))?.into(), size_bytes: 0, crc32: 0 };
        let mut writer = DerivedWriter::create(BufWriter::new(file), &reference)?;
        let raw = raw.to_path_buf();
        let (sender, receiver) = mpsc::sync_channel(4);
        let worker = thread::Builder::new().name("capture-derived".into()).spawn(move || {
            for frame in receiver { writer.write_record(&DerivedRecord::Frame(frame))?; }
            let (size, crc) = raw_fingerprint(&raw)?;
            writer.finish_with_raw(size, crc)
        })?;
        Ok(Self { path, sender: Some(sender), worker: Some(worker) })
    }
    pub fn submit(&mut self, frame: FrameDerived) -> io::Result<()> {
        self.sender.as_ref().ok_or_else(|| io::Error::other("derived capture sealed"))?.send(frame).map_err(|_| io::Error::other("derived writer failed"))
    }
    pub fn finish(mut self) -> io::Result<()> {
        self.sender.take();
        self.worker.take().unwrap().join().map_err(|_| io::Error::other("derived writer panicked"))?
    }
}

/// Effective active calibration after host overrides. Factory blobs remain separate.
/// ACTCAL01: three (u32 width,height; f64 fx,fy,cx,cy), three eight-f64
/// Brown models, stereo/RGB transforms (nine row-major f64 + three translation),
/// u32 laser count + (u8 index + five f64), six IMU bias f64 + IMU transform,
/// u8 swap-cameras, u8 flip-x. All numeric payloads are little endian.
pub(super) fn active_calibration_payload(cal: &scan_cal::ScannerCalibration) -> Vec<u8> {
    scan_cal::capture::encode_active_calibration(cal)
}

/// IEEE CRC32 with a fixed table and 64 KiB read buffer, independent of file size.
fn raw_fingerprint(path: &Path) -> io::Result<(u64, u32)> {
    let mut table = [0u32;256];
    for (i, entry) in table.iter_mut().enumerate() {
        let mut v = i as u32;
        for _ in 0..8 { v = (v >> 1) ^ (0xedb88320 & (v & 1).wrapping_neg()); }
        *entry = v;
    }
    let mut reader = BufReader::new(File::open(path)?);
    let mut bytes = [0u8;65536];
    let mut size = 0;
    let mut crc = !0u32;
    loop {
        let n = reader.read(&mut bytes)?;
        if n == 0 { break; }
        size += n as u64;
        for &b in &bytes[..n] { crc = (crc >> 8) ^ table[((crc as u8) ^ b) as usize]; }
    }
    Ok((size, !crc))
}
#[cfg(test)]
mod tests {
    use super::*;
    use scan_io::derived::{DerivedReader, FrameDerived};
    #[test]
    fn active_calibration_preserves_effective_f64_values_and_frame_mapping() {
        let k = scan_cal::CameraIntrinsics { width:128, height:64, fx:100.123456789123, fy:100., cx:64., cy:32. };
        let cal = scan_cal::ScannerCalibration { ir1_intrinsics:k, ir2_intrinsics:k, rgb_intrinsics:k,
            ir1_distortion:Default::default(), ir2_distortion:Default::default(), rgb_distortion:Default::default(),
            ir1_to_ir2:Default::default(), ir1_to_rgb:Default::default(), laser_planes:vec![], imu:Default::default(),
            frame_mapping:scan_cal::StereoFrameMapping { swap_cameras:true, flip_x:true } };
        let payload = active_calibration_payload(&cal);
        assert_eq!(&payload[..8], b"ACTCAL01");
        assert_eq!(f64::from_le_bytes(payload[16..24].try_into().unwrap()), k.fx);
        assert_eq!(&payload[payload.len()-2..], &[1,1]);
        let mut changed=cal.clone(); changed.ir1_to_ir2.translation[0]=1.23456789012345;
        assert_ne!(payload, active_calibration_payload(&changed));
    }

    #[test]
    fn bounded_archive_drains_all_frames_and_binds_sealed_raw() {
        let dir = std::env::temp_dir().join(format!("capture-sidecar-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let raw = dir.join("capture.raw");
        std::fs::write(&raw, b"123456789").unwrap();
        let mut archive = DerivedArchive::create(&raw).unwrap();
        for seq in 0..20 {
            archive.submit(FrameDerived { frame_seq: seq, timestamp_us: seq as i64,
                pose: [0.;12], tracking_quality: 1., points: vec![[1.,2.,3.]],
                sigmas_mm: vec![], normals: vec![[0.,0.,1.]] }).unwrap();
        }
        let path = archive.path.clone();
        archive.finish().unwrap();
        let mut reader = DerivedReader::open(std::fs::File::open(path).unwrap()).unwrap();
        assert_eq!(reader.reference.crc32, 0xcbf43926);
        assert_eq!(reader.reference.size_bytes, 9);
        for seq in 0..20 { assert_eq!(reader.next_record().unwrap().unwrap().frame().unwrap().frame_seq, seq); }
        assert!(reader.next_record().unwrap().is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
