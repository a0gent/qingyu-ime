use std::path::{Path, PathBuf};

/// 轻语自己的数据目录。`rime/lua/qingyu_ai.lua` 用同样的规则推导，两边必须一致。
pub fn home_dir() -> PathBuf {
    if let Some(p) = std::env::var_os("QINGYU_HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(p);
    }
    if cfg!(windows) {
        env_path("LOCALAPPDATA").join("Qingyu")
    } else {
        env_path("HOME").join("Library/Application Support/Qingyu")
    }
}

fn env_path(name: &str) -> PathBuf {
    std::env::var_os(name).map_or_else(|| PathBuf::from("."), PathBuf::from)
}

pub fn exe_name(stem: &str) -> String {
    format!("{stem}{}", std::env::consts::EXE_SUFFIX)
}

/// 创建仅当前用户可读的目录。Windows 的 %LOCALAPPDATA% 本身已按用户隔离。
pub fn private_dir(path: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// 先写临时文件再改名，读者永远看不到半个文件。
/// Windows 上目标正被 Lua 打开时改名会短暂失败，重试几次即可。
pub fn write_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension(format!("tmp{:?}", std::thread::current().id()));
    std::fs::write(&tmp, data)?;
    let mut last = Ok(());
    for _ in 0..10 {
        last = std::fs::rename(&tmp, path);
        if last.is_ok() {
            return last;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    let _ = std::fs::remove_file(&tmp);
    last
}

#[cfg(test)]
pub fn test_dir(name: &str) -> PathBuf {
    use std::sync::atomic::{AtomicU32, Ordering};
    static N: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!(
        "qingyu-{name}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}
