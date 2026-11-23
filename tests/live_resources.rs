use kagent_core::resources::{parse_counters, Counters, LINUX_PROC_PROBE};
use std::process::Command;
use std::time::Duration;

// Exercise the exact probe string used over SSH, including procfs field units.
fn sample() -> Counters {
    let mut process = if cfg!(windows) {
        let distro = std::env::var("KAGENT_TEST_WSL_DISTRO").expect("set KAGENT_TEST_WSL_DISTRO");
        let mut cmd = Command::new("wsl.exe");
        cmd.args(["-d", &distro, "--", "sh"]);
        cmd
    } else {
        Command::new("sh")
    };
    let output = process.args(["-c", LINUX_PROC_PROBE]).output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    parse_counters(std::str::from_utf8(&output.stdout).unwrap()).unwrap()
}

#[test]
#[ignore = "requires Linux procfs, or KAGENT_TEST_WSL_DISTRO on Windows"]
fn measures_live_linux_memory_load_and_cpu_delta() {
    let first = sample();
    assert!(first.resources(None).cpu_percent.is_none());
    std::thread::sleep(Duration::from_millis(250));
    let metrics = sample().resources(Some(&first));
    let total = metrics.memory_total_bytes.unwrap();
    assert!(total > 0 && metrics.memory_available_bytes.unwrap() <= total);
    assert!(metrics.load_one.unwrap() >= 0.0);
    assert!((0.0..=100.0).contains(&metrics.cpu_percent.unwrap()));
}
