//! What the Plex process itself uses (CPU, GPU, memory), read from the OS; its terminals'
//! shells and agents are other processes and don't count. No gpui.

use std::time::{Duration, Instant};

/// Plex's totals at one moment; two of them give its `Usage` in between.
#[derive(Clone, Debug)]
pub struct Sample {
    pub at: Instant,
    pub cpu_time: Duration,
    // `None` where it can't be read (not macOS, or not Apple silicon's GPU driver).
    pub gpu_time: Option<Duration>,
    pub memory: u64,
}

/// Plex's usage between two samples: CPU and GPU as percents of one core / the whole GPU
/// (CPU can go over 100 on several cores, as in Activity Monitor), memory in bytes at the later.
#[derive(Clone, Debug, PartialEq)]
pub struct Usage {
    pub cpu: f32,
    pub gpu: Option<f32>,
    pub memory: u64,
}

/// Reads Plex's totals now. Blocks for a moment (runs `ioreg` on macOS).
pub fn sample() -> Sample {
    Sample {
        at: Instant::now(),
        cpu_time: cpu_time(),
        gpu_time: gpu_time(),
        memory: memory(),
    }
}

/// Usage between `before` and `after`; no CPU / GPU yet (zero) when they're the same moment.
pub fn usage(before: &Sample, after: &Sample) -> Usage {
    let elapsed = after.at.duration_since(before.at).as_secs_f32();
    let percent = |from: Duration, to: Duration| {
        if elapsed <= 0. {
            return 0.;
        }
        to.saturating_sub(from).as_secs_f32() / elapsed * 100.
    };
    Usage {
        cpu: percent(before.cpu_time, after.cpu_time),
        gpu: before
            .gpu_time
            .zip(after.gpu_time)
            // Several GPU clients can overlap, but the GPU as a whole is at most fully busy.
            .map(|(from, to)| percent(from, to).min(100.)),
        memory: after.memory,
    }
}

/// Usage only `sample` knows yet: memory, with no CPU / GPU until a second sample.
pub fn first(sample: &Sample) -> Usage {
    usage(sample, sample)
}

/// `bytes` as MB under a GB, else GB with one decimal: "412 MB", "1.3 GB".
pub fn format_bytes(bytes: u64) -> String {
    const MB: f64 = 1024. * 1024.;
    let mb = bytes as f64 / MB;
    if mb < 1024. {
        format!("{mb:.0} MB")
    } else {
        format!("{:.1} GB", mb / 1024.)
    }
}

/// CPU time (user + system) of this process's threads so far.
fn cpu_time() -> Duration {
    // SAFETY: a plain C struct of integers, for which all zeroes is valid.
    let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
    // SAFETY: the kernel fills `usage`, which is a valid, writable rusage.
    if unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut usage) } != 0 {
        return Duration::ZERO;
    }
    let time = |t: libc::timeval| Duration::new(t.tv_sec as u64, t.tv_usec as u32 * 1000);
    time(usage.ru_utime) + time(usage.ru_stime)
}

/// This process's memory footprint, what Activity Monitor's Memory column shows (GPU buffers
/// included, as memory is shared on Apple silicon); 0 if it can't be read.
#[cfg(target_os = "macos")]
fn memory() -> u64 {
    // SAFETY: a plain C struct of integers, for which all zeroes is valid.
    let mut info: libc::rusage_info_v2 = unsafe { std::mem::zeroed() };
    // SAFETY: with RUSAGE_INFO_V2 the kernel writes one rusage_info_v2 into `info`.
    let result = unsafe {
        libc::proc_pid_rusage(
            std::process::id() as libc::c_int,
            libc::RUSAGE_INFO_V2,
            (&mut info as *mut libc::rusage_info_v2).cast(),
        )
    };
    if result != 0 {
        return 0;
    }
    info.ri_phys_footprint
}

/// This process's resident memory; 0 if it can't be read.
#[cfg(not(target_os = "macos"))]
fn memory() -> u64 {
    // statm: total pages, then resident pages, …
    let Ok(statm) = std::fs::read_to_string("/proc/self/statm") else {
        return 0;
    };
    let pages: u64 = statm
        .split_whitespace()
        .nth(1)
        .and_then(|pages| pages.parse().ok())
        .unwrap_or(0);
    // SAFETY: sysconf only reads a system setting.
    let page_size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) }.max(0) as u64;
    pages * page_size
}

/// GPU time of this process so far. macOS has no API for it short of IOKit: Apple silicon's
/// GPU driver lists each process's GPU time in the IO registry, as `ioreg` prints it (the
/// task_info GPU field stays 0).
#[cfg(target_os = "macos")]
fn gpu_time() -> Option<Duration> {
    // No test needs it, and every test window would run it.
    if crate::IN_TESTS {
        return None;
    }
    let output = std::process::Command::new("/usr/sbin/ioreg")
        .args(["-r", "-c", "AGXDeviceUserClient", "-d", "1", "-w", "0"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    parse_gpu_time(&String::from_utf8_lossy(&output.stdout), std::process::id())
}

#[cfg(not(target_os = "macos"))]
fn gpu_time() -> Option<Duration> {
    None
}

/// Sum of `accumulatedGPUTime` (ns) over the GPU clients `ioreg` lists for process `pid`;
/// `None` when it lists none for it (it never drew yet, or another GPU driver).
pub fn parse_gpu_time(ioreg: &str, pid: u32) -> Option<Duration> {
    let creator = format!("\"IOUserClientCreator\" = \"pid {pid},");
    let mut found = false;
    let mut total = 0u64;
    // Each client starts at a "+-o" line, followed by its properties.
    for client in ioreg.split("+-o").skip(1) {
        if !client.contains(&creator) {
            continue;
        }
        found = true;
        for part in client.split("\"accumulatedGPUTime\"=").skip(1) {
            let digits: String = part.chars().take_while(char::is_ascii_digit).collect();
            total += digits.parse::<u64>().unwrap_or(0);
        }
    }
    found.then(|| Duration::from_nanos(total))
}

#[cfg(test)]
mod tests {
    use super::*;

    const IOREG: &str = r#"+-o AGXDeviceUserClient  <class AGXDeviceUserClient, id 0x1>
    {
      "AppUsage" = ()
      "IOUserClientCreator" = "pid 571, WindowServer"
    }

+-o AGXDeviceUserClient  <class AGXDeviceUserClient, id 0x2>
    {
      "AppUsage" = ({"API"="Metal","lastSubmittedTime"=18046,"accumulatedGPUTime"=2000000000},{"API"="Metal","lastSubmittedTime"=1800,"accumulatedGPUTime"=500})
      "IOUserClientCreator" = "pid 83337, plex"
    }

+-o AGXDeviceUserClient  <class AGXDeviceUserClient, id 0x3>
    {
      "AppUsage" = ({"API"="Metal","lastSubmittedTime"=1,"accumulatedGPUTime"=1000})
      "IOUserClientCreator" = "pid 83337, plex"
    }

+-o AGXDeviceUserClient  <class AGXDeviceUserClient, id 0x4>
    {
      "AppUsage" = ({"API"="Metal","lastSubmittedTime"=1,"accumulatedGPUTime"=7})
      "IOUserClientCreator" = "pid 833370, other"
    }
"#;

    #[test]
    fn gpu_time_sums_the_processes_clients() {
        assert_eq!(
            parse_gpu_time(IOREG, 83337),
            Some(Duration::from_nanos(2_000_001_500))
        );
        assert_eq!(parse_gpu_time(IOREG, 571), Some(Duration::ZERO));
        assert_eq!(parse_gpu_time(IOREG, 1), None);
        assert_eq!(parse_gpu_time("", 83337), None);
    }

    #[test]
    fn usage_is_time_used_over_time_passed() {
        let at = Instant::now();
        let before = Sample {
            at,
            cpu_time: Duration::from_millis(1000),
            gpu_time: Some(Duration::from_millis(100)),
            memory: 1,
        };
        let after = Sample {
            at: at + Duration::from_secs(2),
            cpu_time: Duration::from_millis(4000),
            gpu_time: Some(Duration::from_millis(600)),
            memory: 2,
        };
        assert_eq!(
            usage(&before, &after),
            Usage {
                cpu: 150.,
                gpu: Some(25.),
                memory: 2
            }
        );
        let no_gpu = Sample {
            gpu_time: None,
            ..after.clone()
        };
        assert_eq!(usage(&before, &no_gpu).gpu, None);
        assert_eq!(first(&after).cpu, 0.);
    }

    #[test]
    fn bytes_read_as_mb_then_gb() {
        assert_eq!(format_bytes(412 * 1024 * 1024), "412 MB");
        assert_eq!(format_bytes(1363 * 1024 * 1024), "1.3 GB");
    }

    #[test]
    fn samples_this_process() {
        let sample = sample();
        assert!(sample.memory > 0);
        assert!(sample.cpu_time > Duration::ZERO);
    }
}
