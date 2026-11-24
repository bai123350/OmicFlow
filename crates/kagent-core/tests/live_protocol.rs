use kagent_core::job_output::{follow_output, JobEvent, Level, Offsets, Outcome, Stream};
use std::io::{BufReader, Write};
use std::process::{Command, Stdio};

// The job cannot exit successfully through the test path until Rust acknowledges
// its live diagnostic. The timeout makes a buffered-until-exit reader fail.
const FIXTURE: &str = r#"
import os, pathlib, subprocess, sys, tempfile, threading
job = '''
import os, pathlib, time
os.write(2, b"ERROR: invalid input")
limit = time.monotonic() + 10
while not pathlib.Path("ack").exists() and time.monotonic() < limit:
    time.sleep(0.05)
raise SystemExit(7 if pathlib.Path("ack").exists() else 11)
'''
with tempfile.TemporaryDirectory() as root:
    env = dict(os.environ, KAGENT_STATE_DIR=root + "/state", TMUX_TMPDIR=root)
    env.pop("TMUX", None)
    helper = [sys.executable, "-B", "kagent_tmux.py"]
    subprocess.run(helper + ["start", "bridge", root, sys.executable, "-c", job],
                   check=True, env=env, stdout=subprocess.DEVNULL, timeout=10)
    def acknowledge():
        if os.read(0, 1) == b"1":
            pathlib.Path(root, "ack").touch()
    threading.Thread(target=acknowledge, daemon=True).start()
    subprocess.run(helper + ["follow", "bridge"], check=True, env=env, timeout=20)
"#;

#[test]
#[ignore = "requires Linux with tmux and Python 3, or KAGENT_TEST_WSL_DISTRO on Windows"]
fn live_tmux_error_reaches_rust_before_job_can_exit() {
    let mut command = if cfg!(windows) {
        let distro = std::env::var("KAGENT_TEST_WSL_DISTRO").expect("set KAGENT_TEST_WSL_DISTRO");
        let mut cmd = Command::new("wsl.exe");
        cmd.args(["-d", &distro, "--", "python3"]);
        cmd
    } else {
        Command::new("python3")
    };
    let mut child = command
        .current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../remote"))
        .args(["-B", "-c", FIXTURE])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut ack = child.stdin.take().unwrap();
    let reader = BufReader::new(child.stdout.take().unwrap());
    let mut cursor = Offsets::default();
    let result = follow_output(reader, &mut cursor, |event| {
        if matches!(
            event,
            JobEvent::Output {
                stream: Stream::Stderr,
                level: Level::ErrorHint,
                ..
            }
        ) {
            ack.write_all(b"1")?;
        }
        Ok(())
    });
    drop(ack);
    assert!(child.wait().unwrap().success());
    assert_eq!(result.unwrap(), Outcome::Finished(7));
    assert_eq!(cursor.stderr, b"ERROR: invalid input".len() as u64);
}
