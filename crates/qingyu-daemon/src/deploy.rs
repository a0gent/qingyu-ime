//! 把配置包装进 Rime 用户目录，以及干净地卸载。Windows 和 macOS 安装脚本都调用这里。
//!
//! 原则：不丢用户的任何东西。
//! - 覆盖别人的文件前先备份到 `qingyu-backup/<时间>/`，卸载时放回去；
//! - 用户改过的配置（`*.custom.yaml` 等）升级时保留，新版另存为 `*.qingyu-new`；
//! - 词频、用户词典（`*.userdb`）从不触碰。

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

const MANIFEST: &str = "qingyu-manifest.json";
const BACKUPS: &str = "qingyu-backup";

#[derive(Debug, Default, Serialize, Deserialize)]
struct Manifest {
    version: String,
    /// 相对路径 -> 我们写入时的内容指纹
    files: BTreeMap<String, String>,
    /// 相对路径 -> 首次安装前原文件的备份位置
    originals: BTreeMap<String, String>,
}

impl Manifest {
    fn load(user: &Path) -> io::Result<Self> {
        match std::fs::read(user.join(MANIFEST)) {
            Ok(raw) => serde_json::from_slice(&raw).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e),
        }
    }
}

#[derive(Debug, Default, PartialEq)]
pub struct Report {
    pub written: usize,
    pub backed_up: Vec<String>,
    pub kept: Vec<String>,
    pub removed: usize,
    pub restored: Vec<String>,
}

pub fn default_user_dir() -> PathBuf {
    let base = |name: &str| std::env::var_os(name).map_or_else(PathBuf::new, PathBuf::from);
    if cfg!(windows) {
        base("APPDATA").join("Rime")
    } else {
        base("HOME").join("Library/Rime")
    }
}

/// 用来判断「文件是否被改过」，不承担安全用途，FNV-1a 足够。
fn fingerprint(data: &[u8]) -> String {
    let hash = data
        .iter()
        .fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3));
    format!("{hash:016x}-{}", data.len())
}

fn user_editable(rel: &str) -> bool {
    rel.ends_with(".custom.yaml") || rel == "custom_phrase.txt" || rel == "rime.lua"
}

fn list_files(root: &Path) -> io::Result<Vec<String>> {
    fn walk(dir: &Path, prefix: &str, out: &mut Vec<String>) -> io::Result<()> {
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let rel = if prefix.is_empty() { name } else { format!("{prefix}/{name}") };
            let kind = entry.file_type()?;
            if kind.is_dir() {
                walk(&entry.path(), &rel, out)?;
            } else if kind.is_file() {
                out.push(rel);
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    walk(root, "", &mut out)?;
    out.sort();
    Ok(out)
}

fn put(path: &Path, data: &[u8]) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    crate::paths::write_atomic(path, data)
}

pub fn deploy(source: &Path, user: &Path, stamp: &str) -> io::Result<Report> {
    if !source.join("rime_ice.schema.yaml").is_file() || !source.join("lua/qingyu_ai.lua").is_file() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("{} 不是完整的配置包，请先运行 scripts/fetch_rime_ice.py", source.display()),
        ));
    }
    std::fs::create_dir_all(user)?;
    let old = Manifest::load(user)?;
    let mut new = Manifest {
        version: env!("CARGO_PKG_VERSION").into(),
        originals: old.originals.clone(),
        ..Default::default()
    };
    let mut report = Report::default();

    for rel in list_files(source)? {
        let data = std::fs::read(source.join(&rel))?;
        let dest = user.join(&rel);
        let ours = old.files.get(&rel);
        if let Ok(current) = std::fs::read(&dest) {
            if current != data {
                let touched = ours.is_none_or(|h| *h != fingerprint(&current));
                if let (true, Some(hash), true) = (touched, ours, user_editable(&rel)) {
                    put(&user.join(format!("{rel}.qingyu-new")), &data)?;
                    new.files.insert(rel.clone(), hash.clone());
                    report.kept.push(rel);
                    continue;
                }
                if touched {
                    let backup = format!("{BACKUPS}/{stamp}/{rel}");
                    put(&user.join(&backup), &current)?;
                    if ours.is_none() {
                        new.originals.entry(rel.clone()).or_insert(backup);
                    }
                    report.backed_up.push(rel.clone());
                }
            }
        }
        put(&dest, &data)?;
        let _ = std::fs::remove_file(user.join(format!("{rel}.qingyu-new")));
        new.files.insert(rel, fingerprint(&data));
        report.written += 1;
    }

    // 旧版本带来、新版本不再需要的文件：没被改过才删。
    for (rel, hash) in &old.files {
        if !new.files.contains_key(rel) {
            report.removed += usize::from(remove_if_untouched(user, rel, hash));
        }
    }
    put(&user.join(MANIFEST), &serde_json::to_vec_pretty(&new)?)?;
    Ok(report)
}

pub fn undeploy(user: &Path) -> io::Result<Report> {
    let manifest = Manifest::load(user)?;
    let mut report = Report::default();
    for (rel, hash) in &manifest.files {
        if remove_if_untouched(user, rel, hash) {
            report.removed += 1;
        } else if user.join(rel).exists() {
            report.kept.push(rel.clone());
        }
        let _ = std::fs::remove_file(user.join(format!("{rel}.qingyu-new")));
    }
    for (rel, backup) in &manifest.originals {
        let (from, to) = (user.join(backup), user.join(rel));
        if from.is_file() && !to.exists() {
            if let Some(dir) = to.parent() {
                std::fs::create_dir_all(dir)?;
            }
            std::fs::copy(&from, &to)?;
            report.restored.push(rel.clone());
        }
    }
    for dir in ["lua", "opencc", "cn_dicts", "en_dicts"] {
        let _ = std::fs::remove_dir(user.join(dir)); // 只会删空目录
    }
    let _ = std::fs::remove_file(user.join(MANIFEST));
    Ok(report)
}

fn remove_if_untouched(user: &Path, rel: &str, hash: &str) -> bool {
    let path = user.join(rel);
    std::fs::read(&path).is_ok_and(|d| fingerprint(&d) == hash) && std::fs::remove_file(&path).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::test_dir;

    fn package(files: &[(&str, &str)]) -> PathBuf {
        let dir = test_dir("pkg");
        for (rel, text) in [("rime_ice.schema.yaml", "schema"), ("lua/qingyu_ai.lua", "lua")].iter().chain(files) {
            put(&dir.join(rel), text.as_bytes()).unwrap();
        }
        dir
    }

    fn read(user: &Path, rel: &str) -> Option<String> {
        std::fs::read_to_string(user.join(rel)).ok()
    }

    #[test]
    fn fresh_install_then_uninstall_leaves_nothing_of_ours() {
        let user = test_dir("user").join("Rime");
        let pkg = package(&[("default.custom.yaml", "v1")]);
        assert_eq!(deploy(&pkg, &user, "t1").unwrap().written, 3);
        std::fs::create_dir_all(user.join("rime_ice.userdb")).unwrap();
        let r = undeploy(&user).unwrap();
        assert_eq!(r.removed, 3);
        assert_eq!(list_files(&user).unwrap(), Vec::<String>::new());
        assert!(user.join("rime_ice.userdb").exists(), "用户词典必须保留");
    }

    #[test]
    fn preexisting_config_is_backed_up_and_restored() {
        let user = test_dir("user");
        put(&user.join("default.custom.yaml"), "我的旧配置".as_bytes()).unwrap();
        let r = deploy(&package(&[("default.custom.yaml", "v1")]), &user, "t1").unwrap();
        assert_eq!(r.backed_up, ["default.custom.yaml"]);
        assert_eq!(read(&user, "default.custom.yaml").as_deref(), Some("v1"));
        // 升级不能让「最初的原文件」记录丢失
        deploy(&package(&[("default.custom.yaml", "v2")]), &user, "t2").unwrap();
        let r = undeploy(&user).unwrap();
        assert_eq!(r.restored, ["default.custom.yaml"]);
        assert_eq!(read(&user, "default.custom.yaml").as_deref(), Some("我的旧配置"));
    }

    #[test]
    fn upgrade_keeps_user_edits_and_offers_new_version() {
        let user = test_dir("user");
        deploy(&package(&[("weasel.custom.yaml", "v1"), ("a.dict.yaml", "d1")]), &user, "t1").unwrap();
        put(&user.join("weasel.custom.yaml"), b"edited").unwrap();
        put(&user.join("a.dict.yaml"), b"edited dict").unwrap();
        let v2 = package(&[("weasel.custom.yaml", "v2"), ("a.dict.yaml", "d2")]);
        for stamp in ["t2", "t3"] {
            // 重复安装也要稳定
            let r = deploy(&v2, &user, stamp).unwrap();
            assert_eq!(r.kept, ["weasel.custom.yaml"]);
        }
        assert_eq!(read(&user, "weasel.custom.yaml").as_deref(), Some("edited"));
        assert_eq!(read(&user, "weasel.custom.yaml.qingyu-new").as_deref(), Some("v2"));
        assert_eq!(read(&user, "a.dict.yaml").as_deref(), Some("d2"));
        assert_eq!(read(&user, "qingyu-backup/t2/a.dict.yaml").as_deref(), Some("edited dict"));
        let r = undeploy(&user).unwrap();
        assert_eq!(r.kept, ["weasel.custom.yaml"]);
        assert!(read(&user, "weasel.custom.yaml.qingyu-new").is_none());
    }

    #[test]
    fn upgrade_removes_obsolete_files() {
        let user = test_dir("user");
        deploy(&package(&[("old.lua", "x"), ("old2.lua", "y")]), &user, "t1").unwrap();
        put(&user.join("old2.lua"), b"user changed").unwrap();
        assert_eq!(deploy(&package(&[]), &user, "t2").unwrap().removed, 1);
        assert!(!user.join("old.lua").exists() && user.join("old2.lua").exists());
    }

    #[test]
    fn refuses_incomplete_package_and_corrupt_manifest() {
        let user = test_dir("user");
        assert!(deploy(&test_dir("empty"), &user, "t").is_err());
        std::fs::write(user.join(MANIFEST), "{broken").unwrap();
        assert!(deploy(&package(&[]), &user, "t").is_err());
        assert!(undeploy(&user).is_err());
    }

    #[test]
    fn repo_overlay_is_consistent() {
        let rime = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../rime");
        let schema = std::fs::read_to_string(rime.join("rime_ice.custom.yaml")).unwrap();
        for part in ["processor", "translator", "filter"] {
            assert!(schema.contains(&format!("@*qingyu_ai*{part}")));
        }
        assert!(schema.contains(r#"recognizer/patterns/qingyu_ai: "^vxx$""#) && schema.contains("trigger: vxx"));
        for skin in ["weasel.custom.yaml", "squirrel.custom.yaml"] {
            let text = std::fs::read_to_string(rime.join(skin)).unwrap();
            assert!(text.contains("color_scheme: qingyu_light") && text.contains("color_scheme_dark: qingyu_dark"));
            assert!(text.contains("ascii_mode: true"));
        }
    }
}
