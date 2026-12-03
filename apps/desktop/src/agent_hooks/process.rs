use super::{CommandHook, EventData};
use std::{process::Stdio, time::Duration};
use tokio::{
    io::AsyncWriteExt,
    process::{Child, Command},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Outcome {
    Passed,
    Blocked,
    TimedOut,
    Failed,
}

pub(super) async fn run(hook: &CommandHook, event: &EventData, deadline: Duration) -> Outcome {
    match execute(
        hook,
        event,
        deadline.min(Duration::from_secs(u64::from(hook.timeout))),
    )
    .await
    {
        Ok(outcome) => outcome,
        Err(_) => Outcome::Failed,
    }
}

async fn execute(
    hook: &CommandHook,
    event: &EventData,
    timeout: Duration,
) -> std::io::Result<Outcome> {
    let cwd = tempfile::tempdir()?;
    let mut process = Command::new(&hook.executable);
    process
        .args(&hook.args)
        .current_dir(cwd.path())
        .env_clear()
        .env("OMICFLOW_HOOK_EVENT", event.hook_event_name.label())
        .env("TMP", cwd.path())
        .env("TEMP", cwd.path())
        .env("TMPDIR", cwd.path())
        .kill_on_drop(true)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        if let Some(root) = std::env::var_os("SystemRoot") {
            process.env("SystemRoot", &root).env("WINDIR", root);
        }
        use windows_sys::Win32::System::Threading::{CREATE_NO_WINDOW, CREATE_SUSPENDED};
        process.creation_flags(CREATE_NO_WINDOW | CREATE_SUSPENDED);
    }
    #[cfg(unix)]
    process.process_group(0);
    let mut child = process.spawn()?;
    let _group = Group::attach(&child)?;
    let mut input = serde_json::to_vec(event)?;
    input.push(b'\n');
    let work = async {
        if let Some(mut stdin) = child.stdin.take() {
            // Hooks that use only their fixed arguments may exit before reading metadata.
            if let Err(error) = stdin.write_all(&input).await {
                if error.kind() != std::io::ErrorKind::BrokenPipe {
                    return Err(error);
                }
            }
        }
        let status = child.wait().await?;
        Ok(match status.code() {
            Some(0) => Outcome::Passed,
            Some(2) => Outcome::Blocked,
            _ => Outcome::Failed,
        })
    };
    tokio::time::timeout(timeout, work)
        .await
        .unwrap_or(Ok(Outcome::TimedOut))
}

#[cfg(unix)]
struct Group(i32);
#[cfg(unix)]
impl Group {
    fn attach(child: &Child) -> std::io::Result<Self> {
        child
            .id()
            .and_then(|v| i32::try_from(v).ok())
            .map(Self)
            .ok_or_else(|| std::io::Error::other("missing process group"))
    }
}
#[cfg(unix)]
impl Drop for Group {
    fn drop(&mut self) {
        // SAFETY: process_group(0) made this child leader of its own group.
        unsafe {
            libc::kill(-self.0, libc::SIGKILL);
        }
    }
}

#[cfg(windows)]
struct Group {
    _handle: std::os::windows::io::OwnedHandle,
}
#[cfg(windows)]
impl Group {
    fn attach(child: &Child) -> std::io::Result<Self> {
        use std::{
            io::Error,
            mem::size_of,
            os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
            ptr,
        };
        use windows_sys::Win32::{
            Foundation::INVALID_HANDLE_VALUE,
            System::{
                Diagnostics::ToolHelp::{
                    CreateToolhelp32Snapshot, Thread32First, Thread32Next, TH32CS_SNAPTHREAD,
                    THREADENTRY32,
                },
                JobObjects::{
                    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
                    SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
                    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
                },
                Threading::{OpenThread, ResumeThread, THREAD_SUSPEND_RESUME},
            },
        };
        let pid = child
            .id()
            .ok_or_else(|| Error::other("missing hook process"))?;
        let process = child
            .raw_handle()
            .ok_or_else(|| Error::other("missing hook handle"))?;
        // The OS starts the process suspended. Assign the job before any
        // user code can run or spawn descendants. Closing our only job handle
        // terminates every process remaining in it, including on cancellation.
        unsafe {
            let job = CreateJobObjectW(ptr::null(), ptr::null());
            if job.is_null() {
                return Err(Error::last_os_error());
            }
            let job = OwnedHandle::from_raw_handle(job);
            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            if SetInformationJobObject(
                job.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            ) == 0
                || AssignProcessToJobObject(job.as_raw_handle(), process) == 0
            {
                return Err(Error::last_os_error());
            }
            let threads = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
            if threads == INVALID_HANDLE_VALUE {
                return Err(Error::last_os_error());
            }
            let threads = OwnedHandle::from_raw_handle(threads);
            let mut row = THREADENTRY32::default();
            row.dwSize = size_of::<THREADENTRY32>() as u32;
            let mut more = Thread32First(threads.as_raw_handle(), &mut row);
            while more != 0 {
                if row.th32OwnerProcessID == pid {
                    let thread = OpenThread(THREAD_SUSPEND_RESUME, 0, row.th32ThreadID);
                    if thread.is_null() {
                        return Err(Error::last_os_error());
                    }
                    let thread = OwnedHandle::from_raw_handle(thread);
                    if ResumeThread(thread.as_raw_handle()) == u32::MAX {
                        return Err(Error::last_os_error());
                    }
                    return Ok(Self { _handle: job });
                }
                more = Thread32Next(threads.as_raw_handle(), &mut row);
            }
            Err(Error::other("suspended hook thread disappeared"))
        }
    }
}
