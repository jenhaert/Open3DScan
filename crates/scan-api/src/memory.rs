//! Advisory live fusion limits. No reservation or allocation of the budget.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MemoryReading {
    pub available_mib: u64,
    pub rss_mib: u64,
}

impl MemoryReading {
    /// Total volume target, not additional space. Pass 20 for automatic
    /// reserve. Zero means pause integration; retain existing data.
    pub fn budget(self, baseline_rss_mib: u64, manual_mib: Option<u32>, reserve_pct: u8) -> u32 {
        // Reconstruct the pool before scan growth, so our own allocations
        // don't shrink the target each time we poll.
        let growth = self.rss_mib.saturating_sub(baseline_rss_mib);
        let pool = self.available_mib.saturating_add(growth);
        let reserve = (u128::from(pool) * u128::from(reserve_pct.min(100))).div_ceil(100) as u64;
        let reserve = reserve.max(4096);
        if self.available_mib <= reserve {
            return 0;
        }
        // Keep one MiB of extraction scratch for every MiB of volume.
        let volume = (pool - reserve) / 2;
        volume.min(u64::from(manual_mib.unwrap_or(u32::MAX))) as u32
    }

    /// None on unsupported hosts or when a required proc field is unavailable.
    pub fn read() -> Option<Self> {
        #[cfg(target_os = "linux")]
        {
            use std::fs::read_to_string;
            let available_mib = field_mib(&read_to_string("/proc/meminfo").ok()?, "MemAvailable:")?;
            let rss_mib = field_mib(&read_to_string("/proc/self/status").ok()?, "VmRSS:")?;
            let groups = read_to_string("/proc/self/cgroup").unwrap_or_default();
            let available_mib = cgroup_available(available_mib, &groups, |file| {
                read_to_string(std::path::Path::new("/sys/fs/cgroup").join(file)).ok()
            })?;
            Some(Self {
                available_mib,
                rss_mib,
            })
        }
        #[cfg(not(target_os = "linux"))]
        None
    }
}

#[cfg(target_os = "linux")]
fn field_mib(text: &str, name: &str) -> Option<u64> {
    let mut fields = text
        .lines()
        .find_map(|line| line.strip_prefix(name))?
        .split_whitespace();
    let kib = fields.next()?.parse::<u64>().ok()?;
    (fields.next()? == "kB").then_some(kib / 1024)
}

// A parent may be constrained even when the process's own group is unlimited.
// Missing v2 files leave the host estimate intact. Never ignore a known finite
// cap whose current usage is unreadable.
#[cfg(target_os = "linux")]
fn cgroup_available(
    mut available: u64,
    groups: &str,
    read: impl Fn(&std::path::Path) -> Option<String>,
) -> Option<u64> {
    use std::path::{Component, Path};
    let Some(group) = groups.lines().find_map(|s| s.strip_prefix("0::/")) else {
        return Some(available);
    };
    let path = Path::new(group);
    // Namespace-relative paths may refer to an inaccessible ancestor.
    let path = if path.components().all(|c| matches!(c, Component::Normal(_))) {
        path
    } else {
        Path::new("")
    };
    for dir in path.ancestors() {
        let Some(max) = read(&dir.join("memory.max")) else {
            continue;
        };
        if max.trim() == "max" {
            continue;
        }
        let limit = max.trim().parse::<u64>().ok()?;
        let used = read(&dir.join("memory.current"))?
            .trim()
            .parse::<u64>()
            .ok()?;
        available = available.min(limit.saturating_sub(used) / (1024 * 1024));
    }
    Some(available)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protects_system_and_mesh_even_in_manual_mode() {
        let budget = |available_mib, rss_mib, manual| {
            MemoryReading {
                available_mib,
                rss_mib,
            }
            .budget(100, manual, 20)
        };
        assert_eq!(budget(8192, 100, None), 2048);
        assert_eq!(budget(8192, 100, Some(9999)), 2048);
        assert_eq!(budget(8192, 100, Some(512)), 512);
        assert_eq!(budget(4096, 100, Some(512)), 0);
        assert_eq!(budget(25000, 100, None), 10000);
        assert_eq!(budget(23000, 2100, None), 10000);
        assert!(budget(26000, 2100, None) > 10000);
        assert_eq!(budget(8192, 0, None), 2048);
        assert_eq!(budget(u64::MAX, u64::MAX, None), u32::MAX);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_reading_and_fallbacks() {
        assert_eq!(
            field_mib("MemFree: 1 kB\nMemAvailable: 3073 kB", "MemAvailable:"),
            Some(3)
        );
        assert_eq!(field_mib("VmRSS: invalid kB", "VmRSS:"), None);
        assert_eq!(field_mib("MemFree: 123 kB", "MemAvailable:"), None);
        assert!(MemoryReading::read().is_some());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn cgroup_uses_tightest_remaining_limit() {
        let remaining = |child: &str| {
            cgroup_available(9000, "0::/parent/leaf", |path| match path.to_str()? {
                "parent/leaf/memory.max" => Some(child.to_owned()),
                "parent/leaf/memory.current" => Some("1048576".into()),
                "parent/memory.max" => Some("4194304".into()),
                "parent/memory.current" => Some("2097152".into()),
                _ => None,
            })
        };
        assert_eq!(remaining("max"), Some(2));
        assert_eq!(remaining("2097152"), Some(1));
        assert_eq!(remaining("1"), Some(0));
        assert_eq!(remaining("invalid"), None);
        assert_eq!(cgroup_available(42, "0::/", |_| None), Some(42));
    }
}
