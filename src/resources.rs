//! Host resource samples. CPU is an interval measurement across two samples.

use serde::Serialize;

/// A fixed, read-only probe for a non-interactive SSH channel. A missing procfs
/// field can leave other measurements available. All units and deltas are
/// interpreted in Rust on the client.
pub const LINUX_PROC_PROBE: &str = concat!(
    "export LC_ALL=C; ",
    "awk '/^cpu[[:space:]]/ || /^btime / {print} ",
    "/^cpu[0-9]+[[:space:]]/ {n++} END {if (n) print \"logical_cpus\", n}' /proc/stat; ",
    "sed -n '/^MemTotal:/p; /^MemAvailable:/p' /proc/meminfo; ",
    "sed 's/^/loadavg /' /proc/loadavg; ",
    "sed 's/^/boot_id /' /proc/sys/kernel/random/boot_id; :",
);

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Resources {
    pub cpu_percent: Option<f64>,
    pub logical_cpus: Option<u32>,
    pub memory_total_bytes: Option<u64>,
    pub memory_available_bytes: Option<u64>,
    pub load_one: Option<f64>,
}

#[derive(Clone, Debug, Default)]
pub struct Counters {
    local_windows: bool,
    boot_id: Option<String>,
    boot_time: Option<u64>,
    cpu: Option<CpuTicks>,
    readings: Resources,
}

#[derive(Clone, Debug)]
struct CpuTicks([u64; 8]);

impl CpuTicks {
    fn parse<'a>(fields: impl Iterator<Item = &'a str>) -> Option<Self> {
        // Four counters are mandatory. Newer kernels add iowait, irq, softirq,
        // steal, then guest/guest_nice, already included in user/nice.
        let mut ticks = [0; 8];
        let mut count = 0;
        for (i, word) in fields.take(ticks.len()).enumerate() {
            ticks[i] = word.parse().ok()?;
            count += 1;
        }
        (count >= 4).then_some(Self(ticks))
    }

    fn usage_since(&self, previous: &Self) -> Option<f64> {
        let mut total = 0_u128;
        let mut busy = 0_u128;
        for (i, (&now, &before)) in self.0.iter().zip(&previous.0).enumerate() {
            let delta = u128::from(now.checked_sub(before)?);
            total += delta;
            if i != 3 && i != 4 {
                busy += delta;
            }
        }
        (total != 0).then(|| 100.0 * busy as f64 / total as f64)
    }
}

fn kibibytes<'a>(mut fields: impl Iterator<Item = &'a str>) -> Option<u64> {
    let size = fields.next()?.parse::<u64>().ok()?;
    if fields.next()? != "kB" {
        return None;
    }
    size.checked_mul(1024)
}

pub fn parse_counters(raw: &str) -> Result<Counters, String> {
    let mut sample = Counters::default();
    for line in raw.lines() {
        let mut fields = line.split_ascii_whitespace();
        match fields.next() {
            Some("cpu") => sample.cpu = CpuTicks::parse(fields),
            Some("boot_id") => {
                sample.boot_id = fields.next().filter(|s| s.len() <= 64).map(str::to_owned);
            }
            Some("btime") => {
                sample.boot_time = fields
                    .next()
                    .and_then(|s| s.parse().ok())
                    .filter(|n| *n > 0);
            }
            Some("logical_cpus") => {
                sample.readings.logical_cpus = fields
                    .next()
                    .and_then(|s| s.parse().ok())
                    .filter(|n| *n > 0);
            }
            Some("MemTotal:") => {
                sample.readings.memory_total_bytes = kibibytes(fields).filter(|n| *n > 0)
            }
            Some("MemAvailable:") => sample.readings.memory_available_bytes = kibibytes(fields),
            Some("loadavg") => {
                sample.readings.load_one = fields
                    .next()
                    .and_then(|s| s.parse::<f64>().ok())
                    .filter(|n| n.is_finite() && *n >= 0.0);
            }
            _ => {}
        }
    }
    if let (Some(total), Some(available)) = (
        sample.readings.memory_total_bytes,
        sample.readings.memory_available_bytes,
    ) {
        if available > total {
            sample.readings.memory_available_bytes = None;
        }
    }
    if sample.cpu.is_none() && sample.readings == Resources::default() {
        return Err("未读取到有效的 Linux /proc 资源数据".into());
    }
    Ok(sample)
}

impl Counters {
    /// GetSystemTimes counts idle time as part of kernel time. Normalize its
    /// three counters before reusing the interval calculation for the dashboard.
    /// Local samples live only in this process and cannot span a Windows reboot.
    pub fn from_windows(
        idle_kernel_user: Option<[u64; 3]>,
        logical_cpus: Option<u32>,
        physical_memory_bytes: Option<(u64, u64)>,
    ) -> Result<Self, String> {
        let cpu = idle_kernel_user.and_then(|[idle, kernel, user]| {
            Some(CpuTicks([
                user,
                0,
                kernel.checked_sub(idle)?,
                idle,
                0,
                0,
                0,
                0,
            ]))
        });
        let memory = physical_memory_bytes.filter(|(total, _)| *total > 0);
        if cpu.is_none() && memory.is_none() {
            return Err("未读取到有效的 Windows 本机资源数据".into());
        }
        Ok(Self {
            local_windows: true,
            cpu,
            readings: Resources {
                logical_cpus: logical_cpus.filter(|n| *n > 0),
                memory_total_bytes: memory.map(|(total, _)| total),
                memory_available_bytes: memory
                    .filter(|(total, avail)| avail <= total)
                    .map(|(_, avail)| avail),
                ..Resources::default()
            },
            ..Self::default()
        })
    }

    pub fn resources(&self, previous: Option<&Self>) -> Resources {
        let mut result = self.readings.clone();
        result.cpu_percent = previous.and_then(|prev| {
            let same_boot = match (&self.boot_id, &prev.boot_id) {
                _ if self.local_windows || prev.local_windows => {
                    self.local_windows && prev.local_windows
                }
                (Some(now), Some(before)) => now == before,
                _ => self.boot_time.is_some() && self.boot_time == prev.boot_time,
            };
            if !same_boot || self.readings.logical_cpus != prev.readings.logical_cpus {
                return None;
            }
            self.cpu.as_ref()?.usage_since(prev.cpu.as_ref()?)
        });
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_intervals_exclude_idle_from_kernel_and_never_invent_a_load_average() {
        let prev = Counters::from_windows(Some([100, 120, 50]), Some(4), None).unwrap();
        let now = Counters::from_windows(Some([110, 145, 65]), Some(4), Some((8000, 500))).unwrap();
        assert_eq!(now.resources(None).cpu_percent, None);
        let data = now.resources(Some(&prev));
        assert_eq!(data.cpu_percent, Some(75.0));
        assert_eq!(
            (
                data.logical_cpus,
                data.memory_total_bytes,
                data.memory_available_bytes,
                data.load_one
            ),
            (Some(4), Some(8000), Some(500), None)
        );
        assert_eq!(now.resources(Some(&now)).cpu_percent, None);
        let linux = parse_counters("cpu 1 2 3 4\nlogical_cpus 4\nboot_id local").unwrap();
        assert_eq!(now.resources(Some(&linux)).cpu_percent, None);
        assert!(Counters::from_windows(Some([100, 80, 50]), Some(4), None).is_err());
        let mem_only = Counters::from_windows(None, Some(4), Some((800, 801)))
            .unwrap()
            .resources(Some(&now));
        assert_eq!(
            (mem_only.cpu_percent, mem_only.memory_available_bytes),
            (None, None)
        );
    }

    #[test]
    fn proc_fields_and_interval_cpu_ignore_double_counted_guests() {
        let previous =
            parse_counters("cpu 100 3 40 500 4 2 1 0 20 0\nboot_id boot-a\nlogical_cpus 8")
                .unwrap();
        let sample = parse_counters(concat!(
            "cpu  108 3 42 508 6 2 1 0 24 0\nlogical_cpus 8\nbtime 1700000000\n",
            "MemTotal:        8192 kB\nMemAvailable:    1024 kB\n",
            "loadavg 2.75 1.42 1.01 2/415 2103\nboot_id boot-a\n",
        ))
        .unwrap();
        assert_eq!(sample.resources(None).cpu_percent, None);
        assert_eq!(
            sample.resources(Some(&previous)),
            Resources {
                cpu_percent: Some(50.0),
                logical_cpus: Some(8),
                memory_total_bytes: Some(8_388_608),
                memory_available_bytes: Some(1_048_576),
                load_one: Some(2.75),
            }
        );
    }

    #[test]
    fn reboot_no_ticks_and_regressed_counters_make_cpu_unknown() {
        let previous = parse_counters("cpu 10 0 0 20\nbtime 50").unwrap();
        for raw in [
            "cpu 12 0 0 22\nbtime 60",
            "cpu 10 0 0 20\nbtime 50",
            "cpu 20 0 0 0\nbtime 50",
            "cpu 12 0 0 22",
        ] {
            assert_eq!(
                parse_counters(raw)
                    .unwrap()
                    .resources(Some(&previous))
                    .cpu_percent,
                None
            );
        }
        let same_boot = parse_counters("cpu 14 0 0 26\nbtime 50").unwrap();
        assert_eq!(same_boot.resources(Some(&previous)).cpu_percent, Some(40.0));
    }

    #[test]
    fn invalid_or_missing_fields_do_not_turn_into_zero_or_hide_valid_metrics() {
        let s = parse_counters(
            "cpu nope\nMemTotal: 18446744073709551615 kB\nMemAvailable: 7 KB\nloadavg 0.00",
        )
        .unwrap();
        assert_eq!(
            s.resources(None),
            Resources {
                load_one: Some(0.0),
                ..Default::default()
            }
        );
        let s = parse_counters("MemTotal: 5 kB\nMemAvailable: 6 kB\nloadavg NaN").unwrap();
        assert_eq!(
            s.resources(None),
            Resources {
                memory_total_bytes: Some(5120),
                ..Default::default()
            }
        );
        assert!(parse_counters("loadavg -1.0\nMemTotal: invalid\nboot_id abc").is_err());
    }
}
