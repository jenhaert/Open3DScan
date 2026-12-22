//! Immutable per-device snapshots. Only `active` is replaced; no legacy driver fallback.
use super::{SavedCalibrationOverride, valid_label};
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

fn encode(s: &str) -> String {
    s.as_bytes().iter().map(|b| format!("{b:02x}")).collect()
}

fn directory(driver: &str, scanner: &str) -> Result<PathBuf, String> {
    if !valid_label(driver) || !valid_label(scanner) {
        return Err("Missing driver or scanner ID".into());
    }
    if scanner.starts_with("usb:") {
        let serial = scanner.splitn(4, ':').nth(3).unwrap_or_default();
        if !valid_label(serial) || (serial.starts_with("bus") && serial.contains(":dev")) {
            return Err("CBR1 requires a stable scanner serial number".into());
        }
    }
    let root = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .map(|p| p.join("open3dscan/calibrations"))
        .or_else(super::default_calibration_dir)
        .ok_or("No calibration config directory")?;
    Ok(root.join("cbr1").join(encode(driver)).join(encode(scanner)))
}

fn check_id(id: &str) -> Result<(), String> {
    if id.len() != 16
        || !id
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    {
        return Err("Invalid CBR1 version ID".into());
    }
    Ok(())
}
fn read_version(
    dir: &Path,
    driver: &str,
    scanner: &str,
    id: &str,
) -> Result<SavedCalibrationOverride, String> {
    check_id(id)?;
    let raw =
        fs::read_to_string(dir.join(format!("{id}.cal"))).map_err(|e| format!("CBR1 {id}: {e}"))?;
    let text = raw
        .strip_prefix(&format!("# CBR1 {id} {}\n", encode(scanner)))
        .ok_or("CBR1 scanner or version mismatch")?;
    let ov = SavedCalibrationOverride::from_text(text)?;
    if ov.driver_id != driver {
        return Err("CBR1 driver mismatch".into());
    }
    Ok(ov)
}
fn active(dir: &Path) -> Result<Option<String>, String> {
    match fs::read_to_string(dir.join("active")) {
        Ok(id) if id == "factory" => Ok(None),
        Ok(id) => {
            check_id(&id)?;
            Ok(Some(id))
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}
/// Read the pointer once and validate its exact snapshot before applying it.
pub fn selected_override(
    driver: &str,
    scanner: &str,
) -> Result<Option<(String, SavedCalibrationOverride)>, String> {
    let dir = directory(driver, scanner)?;
    let Some(id) = active(&dir)? else {
        return Ok(None);
    };
    let mut ov = read_version(&dir, driver, scanner, &id)?;
    ov.active = true;
    Ok(Some((id, ov)))
}
pub fn selected_version(driver: &str, scanner: &str) -> Result<Option<String>, String> {
    Ok(selected_override(driver, scanner)?.map(|(id, _)| id))
}
/// Newest first. `active` reflects the pointer, not a stale field in a snapshot.
pub fn list_versions(
    driver: &str,
    scanner: &str,
) -> Result<Vec<(String, SavedCalibrationOverride)>, String> {
    let dir = directory(driver, scanner)?;
    let selected = active(&dir)?;
    let entries = match fs::read_dir(&dir) {
        Ok(it) => it,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(e.to_string()),
    };
    let mut out = vec![];
    for entry in entries {
        let name = entry.map_err(|e| e.to_string())?.file_name();
        let Some(id) = name.to_str().and_then(|n| n.strip_suffix(".cal")) else {
            continue;
        };
        let mut ov = read_version(&dir, driver, scanner, id)?;
        ov.active = selected.as_deref() == Some(id);
        out.push((id.to_owned(), ov));
    }
    out.sort_unstable_by(|a, b| b.0.cmp(&a.0));
    Ok(out)
}

// A private temporary inode avoids sharing a writer across threads/processes.
fn publish(path: &Path, data: &str, replace: bool) -> io::Result<()> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let dir = path.parent().unwrap();
    fs::create_dir_all(dir)?;
    let (tmp, mut file) = loop {
        let tmp = dir.join(format!(
            ".tmp-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        match fs::File::create_new(&tmp) {
            Ok(f) => break (tmp, f),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    };
    let result = (|| {
        file.write_all(data.as_bytes())?;
        file.sync_all()?;
        if replace {
            fs::rename(&tmp, path)
        } else {
            fs::hard_link(&tmp, path)
        }
    })();
    if !replace || result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}
/// `None` selects factory even if the old pointer is corrupt.
pub fn select_version(driver: &str, scanner: &str, id: Option<&str>) -> Result<(), String> {
    let dir = directory(driver, scanner)?;
    if let Some(id) = id {
        read_version(&dir, driver, scanner, id)?;
    }
    publish(&dir.join("active"), id.unwrap_or("factory"), true).map_err(|e| e.to_string())
}
/// Publish without replacement, then atomically switch this scanner's selection.
pub fn save_version(scanner: &str, ov: &SavedCalibrationOverride) -> Result<PathBuf, String> {
    ov.validate()?;
    let dir = directory(&ov.driver_id, scanner)?;
    let text = ov.to_text();
    SavedCalibrationOverride::from_text(&text)?;
    let mut stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_nanos();
    loop {
        let id = format!("{stamp:016x}");
        check_id(&id)?;
        let path = dir.join(format!("{id}.cal"));
        let data = format!("# CBR1 {id} {}\n{text}", encode(scanner));
        match publish(&path, &data, false) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => stamp += 1,
            Err(e) => return Err(e.to_string()),
            Ok(()) => {
                select_version(&ov.driver_id, scanner, Some(&id))?;
                return Ok(path);
            }
        }
    }
}
