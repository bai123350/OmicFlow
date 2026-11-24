//! Read-only sampling of the desktop machine, independent of SSH and tmux.
use kagent_core::resources::Counters;

#[cfg(windows)]
pub async fn read_counters() -> Result<Counters, String> {
    use windows_sys::Win32::{
        Foundation::FILETIME,
        System::{
            SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX},
            Threading::{GetActiveProcessorGroupCount, GetSystemTimes},
        },
    };

    let mut memory = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: the buffer is writable for exactly dwLength bytes.
    let memory = (unsafe { GlobalMemoryStatusEx(&mut memory) } != 0)
        .then_some((memory.ullTotalPhys, memory.ullAvailPhys));
    let mut idle = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    // GetSystemTimes only covers the caller's group on machines with multiple
    // processor groups. Do not publish a partial group as whole-machine CPU.
    // SAFETY: all three output buffers are distinct and valid for one FILETIME.
    let whole_machine = unsafe {
        GetActiveProcessorGroupCount() == 1
            && GetSystemTimes(&mut idle, &mut kernel, &mut user) != 0
    };
    let ticks =
        |time: FILETIME| (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime);
    let cpu = whole_machine.then(|| [ticks(idle), ticks(kernel), ticks(user)]);
    let cores = std::thread::available_parallelism()
        .ok()
        .and_then(|count| count.get().try_into().ok());
    Counters::from_windows(cpu, cores, memory)
}

#[cfg(not(windows))]
pub async fn read_counters() -> Result<Counters, String> {
    Err("本机资源监测需要 Windows。".into())
}

#[cfg(all(test, windows))]
#[tokio::test]
async fn reads_actual_windows_physical_memory_and_interval_counters() {
    let first = read_counters().await.unwrap();
    let resources = first.resources(None);
    assert!(resources.memory_total_bytes.unwrap() > 0);
    assert!(resources.memory_available_bytes.unwrap() <= resources.memory_total_bytes.unwrap());
    assert!(resources.logical_cpus.unwrap() > 0);
    assert_eq!(resources.cpu_percent, None);
    assert_eq!(resources.load_one, None);
    tokio::time::sleep(std::time::Duration::from_millis(120)).await;
    let next = read_counters().await.unwrap().resources(Some(&first));
    // SAFETY: this read-only API takes no arguments.
    if unsafe { windows_sys::Win32::System::Threading::GetActiveProcessorGroupCount() } == 1 {
        assert!((0.0..=100.0).contains(&next.cpu_percent.unwrap()));
    } else {
        assert!(next.cpu_percent.is_none());
    }
}
