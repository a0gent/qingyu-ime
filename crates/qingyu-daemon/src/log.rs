//! 写到 `<home>/logs/daemon.log`。约定：绝不记录用户输入、上文或识别出的文字。

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_LOG_BYTES: u64 = 1024 * 1024;
static FILE: Mutex<Option<File>> = Mutex::new(None);

pub fn init(dir: &Path) {
    let _ = std::fs::create_dir_all(dir);
    let path = dir.join("daemon.log");
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > MAX_LOG_BYTES) {
        let _ = std::fs::rename(&path, dir.join("daemon.log.1"));
    }
    *FILE.lock().unwrap() = OpenOptions::new().create(true).append(true).open(path).ok();
}

pub fn write(args: std::fmt::Arguments) {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    match FILE.lock().unwrap().as_mut() {
        Some(f) => {
            let _ = writeln!(f, "{ts} {args}");
        }
        None => eprintln!("{args}"),
    }
}

#[macro_export]
macro_rules! log {
    ($($arg:tt)*) => { $crate::log::write(format_args!($($arg)*)) };
}
