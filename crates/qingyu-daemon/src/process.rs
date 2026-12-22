//! 子进程与进程生命周期：无黑窗、随后台一起退出、单实例锁、退出信号。

use std::fs::File;
use std::path::Path;
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

static QUIT: AtomicBool = AtomicBool::new(false);

pub fn quitting() -> bool {
    QUIT.load(Ordering::SeqCst)
}

#[cfg(windows)]
pub fn request_quit() {
    QUIT.store(true, Ordering::SeqCst);
}

/// Windows 上给子进程加 CREATE_NO_WINDOW，否则每次启动都会闪控制台黑窗。
pub fn hide_window(cmd: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    cmd
}

/// 带超时地跑完一个命令并收集输出；超时会杀掉它。
pub fn run_with_timeout(cmd: &mut Command, timeout: Duration) -> std::io::Result<Output> {
    use std::io::Read;
    let mut child = hide_window(cmd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    adopt(&child);
    // 两个管道要并行读，否则日志写满其中一个时子进程会卡死。
    let mut out = child.stdout.take().unwrap();
    let mut err = child.stderr.take().unwrap();
    let out = std::thread::spawn(move || {
        let mut v = Vec::new();
        let _ = out.read_to_end(&mut v);
        v
    });
    let err = std::thread::spawn(move || {
        let mut v = Vec::new();
        let _ = err.read_to_end(&mut v);
        v
    });
    let deadline = Instant::now() + timeout;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(std::io::ErrorKind::TimedOut.into());
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    Ok(Output {
        status,
        stdout: out.join().unwrap_or_default(),
        stderr: err.join().unwrap_or_default(),
    })
}

/// 把子进程绑到本进程的生命周期。Windows 用 Job Object：后台哪怕被强杀，
/// 系统也会一并结束 llama-server。macOS 没有等价机制，靠启动时的 [`reap_orphan`] 兜底。
pub fn adopt(_child: &Child) {
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use std::sync::OnceLock;
        use windows_sys::Win32::System::JobObjects::*;
        static JOB: OnceLock<usize> = OnceLock::new();
        let job = *JOB.get_or_init(|| unsafe {
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const _,
                std::mem::size_of_val(&info) as u32,
            );
            job as usize
        });
        unsafe { AssignProcessToJobObject(job as _, _child.as_raw_handle() as _) };
    }
}

/// 上次后台被强杀时可能留下 llama-server。按 pid 文件找，并核对命令行确实是我们启动的才结束它。
pub fn reap_orphan(pid_file: &Path) {
    #[cfg(unix)]
    if let Some(pid) = std::fs::read_to_string(pid_file)
        .ok()
        .and_then(|s| s.trim().parse::<u32>().ok())
    {
        let cmdline = Command::new("/bin/ps")
            .args(["-o", "command=", "-p", &pid.to_string()])
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default();
        if cmdline.contains("llama-server") && cmdline.contains(crate::llm_manager::ALIAS) {
            crate::log!("[llm] 清理上次遗留的 llama-server (pid {pid})");
            let _ = Command::new("/bin/kill").arg(pid.to_string()).status();
        }
    }
    let _ = std::fs::remove_file(pid_file);
}

/// 拿不到锁说明已有一个后台在运行。锁随进程退出自动释放，崩溃也不会残留。
pub fn single_instance(lock: &Path) -> Option<File> {
    let file = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(lock)
        .ok()?;
    file.try_lock().ok()?;
    Some(file)
}

/// launchd 停止服务时发 SIGTERM；转成退出标志，让主循环有机会先关掉 llama-server。
pub fn install_signal_handlers() {
    #[cfg(unix)]
    {
        extern "C" fn on_signal(_: i32) {
            QUIT.store(true, Ordering::SeqCst);
        }
        extern "C" {
            fn signal(sig: i32, handler: extern "C" fn(i32)) -> usize;
        }
        const SIGHUP: i32 = 1;
        const SIGINT: i32 = 2;
        const SIGTERM: i32 = 15;
        for sig in [SIGHUP, SIGINT, SIGTERM] {
            unsafe { signal(sig, on_signal) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lock_is_exclusive_and_released() {
        let path = crate::paths::test_dir("lock").join("daemon.lock");
        let first = single_instance(&path).expect("首次应拿到锁");
        assert!(single_instance(&path).is_none());
        drop(first);
        assert!(single_instance(&path).is_some());
    }

    #[cfg(unix)]
    #[test]
    fn captures_both_streams_and_enforces_timeout() {
        let out = run_with_timeout(
            Command::new("/bin/sh").args(["-c", "echo o; echo e >&2"]),
            Duration::from_secs(5),
        )
        .unwrap();
        assert_eq!((out.stdout.as_slice(), out.stderr.as_slice()), (&b"o\n"[..], &b"e\n"[..]));
        let t = Instant::now();
        let err = run_with_timeout(Command::new("/bin/sleep").arg("5"), Duration::from_millis(100));
        assert_eq!(err.unwrap_err().kind(), std::io::ErrorKind::TimedOut);
        assert!(t.elapsed() < Duration::from_secs(2));
    }
}
