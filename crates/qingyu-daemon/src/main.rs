// Windows 上作为纯 GUI 子系统程序运行：开机自启不会出现控制台黑窗。
#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

mod deploy;
mod http;
mod llm_manager;
mod log;
mod mailbox;
mod paths;
mod process;
mod service;
mod settings;
mod voice;
#[cfg(windows)]
#[path = "windows/mod.rs"]
mod ui;

use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const USAGE: &str = "\
qingyu-daemon                               启动后台
qingyu-daemon --settings                    启动后台并打开轻语设置（仅 Windows）
qingyu-daemon --osk                         启动后台并打开屏幕键盘（仅 Windows）
qingyu-daemon deploy --source <配置包> [--user-dir <Rime 用户目录>]
qingyu-daemon undeploy [--user-dir <Rime 用户目录>]
qingyu-daemon --version";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let option = |name: &str| {
        args.iter()
            .position(|a| a == name)
            .and_then(|i| args.get(i + 1))
            .map(PathBuf::from)
    };
    match args.first().map(String::as_str) {
        None | Some("--osk") | Some("--settings") => run(
            args.iter().any(|a| a == "--osk"),
            args.iter().any(|a| a == "--settings"),
        ),
        Some("deploy") => match option("--source") {
            Some(source) => {
                let user = option("--user-dir").unwrap_or_else(deploy::default_user_dir);
                report("已部署到", &user, deploy::deploy(&source, &user, &timestamp()))
            }
            None => usage_error(),
        },
        Some("undeploy") => {
            let user = option("--user-dir").unwrap_or_else(deploy::default_user_dir);
            report("已清理", &user, deploy::undeploy(&user))
        }
        Some("--version") => {
            println!("qingyu-daemon {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        Some("--help" | "-h") => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        Some(_) => usage_error(),
    }
}

fn usage_error() -> ExitCode {
    eprintln!("{USAGE}");
    ExitCode::from(2)
}

fn timestamp() -> String {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
        .to_string()
}

fn report(done: &str, user: &Path, result: std::io::Result<deploy::Report>) -> ExitCode {
    match result {
        Ok(r) => {
            println!("{done} {}：写入 {}，移除 {}", user.display(), r.written, r.removed);
            for (label, files) in [
                ("已备份原文件", &r.backed_up),
                ("保留了你改过的", &r.kept),
                ("已恢复安装前的", &r.restored),
            ] {
                for f in files {
                    println!("  {label}: {f}");
                }
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("失败: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run(show_osk: bool, open_settings: bool) -> ExitCode {
    let home = paths::home_dir();
    let run_dir = home.join("run");
    let port = std::env::var("QINGYU_HTTP_PORT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(http::DEFAULT_PORT);
    if let Err(e) = std::fs::create_dir_all(&home).and_then(|()| paths::private_dir(&run_dir)) {
        eprintln!("无法创建 {}: {e}", home.display());
        return ExitCode::FAILURE;
    }
    let Some(_lock) = process::single_instance(&run_dir.join("daemon.lock")) else {
        #[cfg(windows)]
        {
            if show_osk {
                ui::tray::ask_running_instance_to_show_osk();
            }
            if open_settings {
                ui::tray::ask_running_instance_to_open_settings(port);
            }
        }
        eprintln!("qingyu-daemon 已在运行");
        return ExitCode::SUCCESS;
    };
    log::init(&home.join("logs"));
    process::install_signal_handlers();
    log!("[daemon] 启动 {}", env!("CARGO_PKG_VERSION"));

    let settings = settings::Settings::load(&home.join("config.json"));
    let llm = llm_manager::LlmManager::new(home.clone(), settings);
    let service = service::Service::new(llm.clone(), home.clone());
    let mailbox = match mailbox::Mailbox::new(&home, service.clone()) {
        Ok(m) => m,
        Err(e) => {
            log!("[ipc] 无法创建邮箱目录: {e}");
            return ExitCode::FAILURE;
        }
    };

    // HTTP 只是辅助入口：端口被占用时记日志继续跑，不影响打字。
    match TcpListener::bind(("127.0.0.1", port)) {
        Ok(listener) => {
            let service = service.clone();
            std::thread::spawn(move || http::serve(listener, service));
        }
        Err(e) => log!("[http] 端口 {port} 不可用: {e}"),
    }

    let watcher = llm.clone();
    std::thread::spawn(move || {
        while !process::quitting() {
            std::thread::sleep(Duration::from_secs(5));
            watcher.unload_if_idle();
        }
    });

    #[cfg(windows)]
    {
        let worker = std::thread::spawn(move || mailbox.run());
        ui::tray::run(service.clone(), show_osk, open_settings, port);
        process::request_quit();
        let _ = worker.join();
    }
    #[cfg(not(windows))]
    {
        let _ = (show_osk, open_settings);
        mailbox.run();
    }

    llm.stop();
    log!("[daemon] 退出");
    ExitCode::SUCCESS
}
