// Windows test transport. Accept only the two test aliases and the normal OpenSSH argv shape.
use std::{
    env,
    io::Write,
    process::{Command, Stdio},
};

fn main() {
    let args: Vec<_> = env::args().skip(1).collect();
    let pos = args
        .iter()
        .position(|s| s == "--")
        .expect("missing SSH target");
    assert_eq!(args.len(), pos + 3);
    let host = &args[pos + 1];
    assert!(matches!(host.as_str(), "smoke-a" | "smoke-b"));
    let mut wsl = Command::new("wsl.exe")
        .args([
            "-d",
            &env::var("KAGENT_TEST_WSL_DISTRO").unwrap(),
            "--exec",
            "python3",
            "-B",
            &env::var("OMICFLOW_SMOKE_BRIDGE").unwrap(),
            host,
            &env::var("OMICFLOW_SMOKE_FIXTURE").unwrap(),
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .spawn()
        .unwrap();
    wsl.stdin
        .take()
        .unwrap()
        .write_all(args[pos + 2].as_bytes())
        .unwrap();
    std::process::exit(wsl.wait().unwrap().code().unwrap_or(1));
}
