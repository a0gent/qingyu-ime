//! 本地 HTTP API（127.0.0.1:18766）。给设置工具、脚本、调试用；打字走邮箱，不经过这里。
//!
//! 只绑回环地址还不够：网页里的 JS 也能请求 127.0.0.1。因此拒绝一切带 `Origin` /
//! 跨站 `Sec-Fetch-Site` 的请求，并校验 `Host`，防止网页读取上下文或开启麦克风（含 DNS 重绑定）。

use crate::process::quitting;
use crate::service::{Outcome, Service};
use crate::settings::{DeviceMode, ModelTier};
use serde::Deserialize;
use serde_json::{json, Value};
use std::io::{ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const DEFAULT_PORT: u16 = 18766;
const MAX_HEAD: usize = 8 * 1024;
const MAX_BODY: usize = 64 * 1024;
const MAX_CONNECTIONS: usize = 16;
const IO_DEADLINE: Duration = Duration::from_secs(3);
const MAX_WAIT_MS: u64 = 10_000;

#[derive(Debug, Default)]
struct Request {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Request {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }
}

const SETTINGS_HTML: &str = include_str!("settings_ui.html");

fn session_token() -> &'static str {
    static TOKEN: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    TOKEN.get_or_init(|| {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        format!("{:x}-{:x}", std::process::id(), nanos)
    })
}

type Reply = (u16, Value);

fn error(status: u16, message: &str) -> Reply {
    (status, json!({ "ok": false, "error": message }))
}

pub fn serve(listener: TcpListener, service: Arc<Service>) {
    if listener.set_nonblocking(true).is_err() {
        return;
    }
    let live = Arc::new(AtomicUsize::new(0));
    while !quitting() {
        match listener.accept() {
            Ok((stream, _)) => {
                if live.load(Ordering::SeqCst) >= MAX_CONNECTIONS {
                    continue; // 直接断开
                }
                live.fetch_add(1, Ordering::SeqCst);
                let (service, live) = (service.clone(), live.clone());
                std::thread::spawn(move || {
                    let _ = handle(stream, &service);
                    live.fetch_sub(1, Ordering::SeqCst);
                });
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(15)),
            Err(_) => std::thread::sleep(Duration::from_millis(100)),
        }
    }
}

fn handle(mut stream: TcpStream, service: &Service) -> std::io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_write_timeout(Some(IO_DEADLINE))?;
    let (status, content_type, body) = match read_request(&mut stream) {
        Ok(req) => match guard(&req) {
            Some(denied) => (denied.0, "application/json; charset=utf-8", denied.1.to_string()),
            None if req.method == "GET" && req.path == "/settings" => (
                200,
                "text/html; charset=utf-8",
                SETTINGS_HTML.replace("__QINGYU_TOKEN__", session_token()),
            ),
            None => {
                let (s, v) = route(&req, service);
                (s, "application/json; charset=utf-8", v.to_string())
            }
        },
        Err(reply) => (reply.0, "application/json; charset=utf-8", reply.1.to_string()),
    };
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        411 => "Length Required",
        413 => "Payload Too Large",
        _ => "Error",
    };
    write!(
        stream,
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )?;
    stream.flush()?;
    // 提前拒绝时对方可能还在发送；直接关闭会触发 RST，让它收不到错误说明。先读掉一点再关。
    if status != 200 {
        let _ = stream.shutdown(std::net::Shutdown::Write);
        let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
        let mut sink = [0u8; 4096];
        for _ in 0..16 {
            if !matches!(stream.read(&mut sink), Ok(n) if n > 0) {
                break;
            }
        }
    }
    Ok(())
}

fn read_request(stream: &mut TcpStream) -> Result<Request, Reply> {
    let deadline = Instant::now() + IO_DEADLINE;
    let mut buf = Vec::new();
    let mut more = |buf: &mut Vec<u8>| -> Result<(), Reply> {
        // 整个请求共用一个截止时间，逐字节慢发也拖不住线程。
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(error(408, "timeout"));
        }
        let _ = stream.set_read_timeout(Some(left));
        let mut chunk = [0u8; 4096];
        match stream.read(&mut chunk) {
            Ok(0) => Err(error(400, "connection closed")),
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                Ok(())
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => Ok(()),
            Err(_) => Err(error(408, "timeout")),
        }
    };

    let head_end = loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i;
        }
        if buf.len() > MAX_HEAD {
            return Err(error(413, "header too large"));
        }
        more(&mut buf)?;
    };
    let head = std::str::from_utf8(&buf[..head_end]).map_err(|_| error(400, "bad header"))?;
    let mut lines = head.split("\r\n");
    let mut first = lines.next().unwrap_or("").split(' ');
    let (Some(method), Some(target), Some(version)) = (first.next(), first.next(), first.next()) else {
        return Err(error(400, "bad request line"));
    };
    if !version.starts_with("HTTP/1.") || !target.starts_with('/') {
        return Err(error(400, "bad request line"));
    }
    let mut req = Request {
        method: method.to_string(),
        path: target.split('?').next().unwrap_or("/").to_string(),
        ..Default::default()
    };
    for line in lines {
        let (k, v) = line.split_once(':').ok_or_else(|| error(400, "bad header"))?;
        req.headers.push((k.trim().to_ascii_lowercase(), v.trim().to_string()));
    }
    if req.header("transfer-encoding").is_some() {
        return Err(error(411, "chunked body not supported"));
    }
    let len = match req.header("content-length") {
        Some(v) => v.parse::<usize>().map_err(|_| error(400, "bad content-length"))?,
        None => 0,
    };
    if len > MAX_BODY {
        return Err(error(413, "body too large"));
    }
    let mut body = buf.split_off(head_end + 4);
    while body.len() < len {
        more(&mut body)?;
    }
    body.truncate(len);
    req.body = body;
    Ok(req)
}

fn is_local_origin(origin: &str) -> bool {
    let rest = origin.strip_prefix("http://").unwrap_or("");
    let host = rest.rsplit_once(':').map_or(rest, |(h, _)| h);
    matches!(host, "127.0.0.1" | "localhost")
}

fn guard(req: &Request) -> Option<Reply> {
    let host = req.header("host").unwrap_or("");
    let name = host.rsplit_once(':').map_or(host, |(h, _)| h);
    if !matches!(name, "127.0.0.1" | "localhost") {
        return Some(error(403, "bad host"));
    }
    let cross_site = req
        .header("sec-fetch-site")
        .is_some_and(|v| !matches!(v, "none" | "same-origin"));
    if cross_site {
        return Some(error(403, "browser requests are not allowed"));
    }
    if let Some(origin) = req.header("origin") {
        if !is_local_origin(origin) || req.header("x-qingyu-token") != Some(session_token()) {
            return Some(error(403, "browser requests are not allowed"));
        }
    }
    None
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RerankBody {
    #[serde(default)]
    context: Option<String>,
    candidates: Vec<String>,
    #[serde(default)]
    wait_ms: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PredictBody {
    #[serde(default)]
    context: Option<String>,
    #[serde(default)]
    wait_ms: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum ContextOp {
    Set,
    Append,
    Clear,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ContextBody {
    op: ContextOp,
    #[serde(default)]
    text: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ConfigBody {
    tier: Option<ModelTier>,
    device: Option<DeviceMode>,
    idle_unload_secs: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DownloadBody {
    target: String,
}

fn parse<'a, T: Deserialize<'a>>(req: &'a Request) -> Result<T, Reply> {
    serde_json::from_slice(&req.body).map_err(|e| error(400, &format!("bad json: {e}")))
}

fn route(req: &Request, service: &Service) -> Reply {
    let result = match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/health") => Ok((200, json!({ "ok": true, "version": env!("CARGO_PKG_VERSION") }))),
        ("GET", "/v1/status") => Ok(status(service)),
        ("POST", "/v1/rerank") => rerank(req, service),
        ("POST", "/v1/predict") => predict(req, service),
        ("GET", "/v1/context") => Ok(context_info(service)),
        ("POST", "/v1/context") => context(req, service),
        ("POST", "/v1/config") => config(req, service),
        ("POST", "/v1/download") => download(req, service),
        ("POST", "/v1/actions/redeploy-weasel") => Ok(redeploy_weasel()),
        ("POST", "/v1/actions/open-logs") => Ok(open_logs(service)),
        ("POST", "/v1/actions/osk") => Ok(toggle_osk()),
        ("POST", "/v1/voice/toggle") => Ok(match service.voice.toggle() {
            Ok(state) => (200, json!({ "ok": true, "state": state })),
            Err(reason) => (200, json!({ "ok": false, "error": reason })),
        }),
        (
            _,
            "/health"
            | "/settings"
            | "/v1/status"
            | "/v1/rerank"
            | "/v1/predict"
            | "/v1/context"
            | "/v1/config"
            | "/v1/download"
            | "/v1/actions/redeploy-weasel"
            | "/v1/actions/open-logs"
            | "/v1/actions/osk"
            | "/v1/voice/toggle",
        ) => Err(error(405, "method not allowed")),
        _ => Err(error(404, "not found")),
    };
    result.unwrap_or_else(|e| e)
}

fn status(service: &Service) -> Reply {
    let settings = service.llm.settings();
    let (state, backend) = service.llm.status();
    let (smart_ready, light_ready) = service.model_presence();
    let (dl_active, dl_target, dl_message) = service.download_status();
    let home = service.home();
    (
        200,
        json!({
            "ok": true,
            "version": env!("CARGO_PKG_VERSION"),
            "settings": settings,
            "llm": {
                "available": service.llm.available(),
                "state": state,
                "backend": backend,
                "model": service.llm.model_name(),
                "last_latency_ms": service.last_latency_ms(),
            },
            "models": { "smart": smart_ready, "light": light_ready },
            "voice": { "available": service.voice.available(), "state": service.voice.state() },
            "download": { "active": dl_active, "target": dl_target, "message": dl_message },
            "paths": {
                "home": home.display().to_string(),
                "config": home.join("config.json").display().to_string(),
                "logs": home.join("logs").display().to_string(),
            },
        }),
    )
}

fn rerank(req: &Request, service: &Service) -> Result<Reply, Reply> {
    let body: RerankBody = parse(req)?;
    let context = body.context.unwrap_or_else(|| service.context());
    let wait = Duration::from_millis(body.wait_ms.min(MAX_WAIT_MS));
    Ok((
        200,
        match service.rerank(&context, &body.candidates, wait, quitting) {
            Outcome::Done { value: Some(r), cached } => json!({
                "ok": true, "degraded": false, "best": r.text, "index": r.index,
                "latency_ms": r.latency_ms, "cached": cached,
            }),
            Outcome::Done { value: None, .. } => json!({ "ok": true, "degraded": false, "best": null }),
            Outcome::Unavailable => json!({ "ok": true, "degraded": true, "best": null }),
        },
    ))
}

fn predict(req: &Request, service: &Service) -> Result<Reply, Reply> {
    let body: PredictBody = parse(req)?;
    let context = body.context.unwrap_or_else(|| service.context());
    let wait = Duration::from_millis(body.wait_ms.min(MAX_WAIT_MS));
    Ok((
        200,
        match service.predict(&context, wait, quitting) {
            Outcome::Done { value: Some(p), cached } => json!({
                "ok": true, "degraded": false, "texts": p.texts, "latency_ms": p.latency_ms, "cached": cached,
            }),
            Outcome::Done { value: None, .. } => json!({ "ok": true, "degraded": false, "texts": [] }),
            Outcome::Unavailable => json!({ "ok": true, "degraded": true, "texts": [] }),
        },
    ))
}

/// 只报字数，不回显内容：其他本机进程不该能从这里读到用户打了什么。
fn context_info(service: &Service) -> Reply {
    (200, json!({ "ok": true, "chars": service.context().chars().count() }))
}

fn context(req: &Request, service: &Service) -> Result<Reply, Reply> {
    let body: ContextBody = parse(req)?;
    match body.op {
        ContextOp::Set => service.set_context(&body.text),
        ContextOp::Append => service.append_context(&body.text),
        ContextOp::Clear => service.set_context(""),
    }
    Ok(context_info(service))
}

fn config(req: &Request, service: &Service) -> Result<Reply, Reply> {
    let body: ConfigBody = parse(req)?;
    let settings = service.llm.update_settings(|s| {
        s.tier = body.tier.unwrap_or(s.tier);
        s.device = body.device.unwrap_or(s.device);
        s.idle_unload_secs = body.idle_unload_secs.unwrap_or(s.idle_unload_secs);
    });
    if body.tier.is_some() {
        service.clear_cache();
    }
    Ok((200, json!({ "ok": true, "settings": settings })))
}

fn download(req: &Request, service: &Service) -> Result<Reply, Reply> {
    let body: DownloadBody = parse(req)?;
    Ok(match service.start_download(&body.target) {
        Ok(()) => (200, json!({ "ok": true })),
        Err(msg) => (200, json!({ "ok": false, "error": msg })),
    })
}

fn redeploy_weasel() -> Reply {
    #[cfg(windows)]
    {
        match crate::ui::tray::redeploy_weasel() {
            Ok(()) => (200, json!({ "ok": true, "message": "已触发小狼毫重新部署" })),
            Err(e) => (200, json!({ "ok": false, "error": e })),
        }
    }
    #[cfg(not(windows))]
    {
        (200, json!({ "ok": false, "error": "仅 Windows 支持小狼毫重新部署" }))
    }
}

fn open_logs(service: &Service) -> Reply {
    let dir = service.home().join("logs");
    let _ = std::fs::create_dir_all(&dir);
    #[cfg(windows)]
    {
        crate::ui::tray::open_dir(&dir);
        (200, json!({ "ok": true, "message": "已打开日志目录" }))
    }
    #[cfg(not(windows))]
    {
        (200, json!({ "ok": true, "message": dir.display().to_string() }))
    }
}

fn toggle_osk() -> Reply {
    #[cfg(windows)]
    {
        crate::ui::osk::toggle();
        (200, json!({ "ok": true }))
    }
    #[cfg(not(windows))]
    {
        (200, json!({ "ok": false, "error": "仅 Windows 支持屏幕键盘" }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm_manager::LlmManager;
    use crate::settings::Settings;

    fn start() -> u16 {
        let home = crate::paths::test_dir("http");
        let service = Service::new(LlmManager::new(home.clone(), Settings::default()), home);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || serve(listener, service));
        port
    }

    fn raw(port: u16, request: &str) -> (u16, Value) {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.write_all(request.as_bytes()).unwrap();
        let mut out = String::new();
        let _ = s.read_to_string(&mut out);
        let status = out.split(' ').nth(1).and_then(|v| v.parse().ok()).unwrap_or(0);
        let body = out.split_once("\r\n\r\n").map_or("", |x| x.1);
        (status, serde_json::from_str(body).unwrap_or(Value::Null))
    }

    fn call(port: u16, method: &str, path: &str, extra: &str, body: &str) -> (u16, Value) {
        raw(
            port,
            &format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{extra}Content-Length: {}\r\n\r\n{body}", body.len()),
        )
    }

    #[test]
    fn health_and_status() {
        let p = start();
        assert_eq!(call(p, "GET", "/health", "", "").1["ok"], true);
        let (code, v) = call(p, "GET", "/v1/status", "", "");
        assert_eq!(code, 200);
        assert_eq!(v["llm"]["state"], "idle");
        assert_eq!(v["llm"]["available"], false);
        assert_eq!(v["voice"]["state"], "idle");
    }

    #[test]
    fn ai_endpoints_degrade_instead_of_failing() {
        let p = start();
        let (code, v) = call(p, "POST", "/v1/rerank", "", r#"{"context":"他说的都是","candidates":["实时","事实"]}"#);
        assert_eq!((code, &v["degraded"], &v["best"]), (200, &json!(true), &Value::Null));
        let (code, v) = call(p, "POST", "/v1/predict", "", r#"{"context":"今天天气"}"#);
        assert_eq!((code, &v["degraded"], &v["texts"]), (200, &json!(true), &json!([])));
        assert_eq!(call(p, "POST", "/v1/voice/toggle", "", "").1["ok"], false);
    }

    #[test]
    fn context_never_echoes_text() {
        let p = start();
        assert_eq!(call(p, "POST", "/v1/context", "", r#"{"op":"set","text":"秘密内容"}"#).1["chars"], 4);
        assert_eq!(call(p, "POST", "/v1/context", "", r#"{"op":"append","text":"啊"}"#).1["chars"], 5);
        let v = call(p, "GET", "/v1/context", "", "").1;
        assert!(!v.to_string().contains("秘密"));
        assert_eq!(call(p, "POST", "/v1/context", "", r#"{"op":"clear"}"#).1["chars"], 0);
    }

    #[test]
    fn config_updates_and_validates() {
        let p = start();
        let v = call(p, "POST", "/v1/config", "", r#"{"tier":"light","idle_unload_secs":60}"#).1;
        assert_eq!(v["settings"], json!({"tier":"light","device":"auto","idle_unload_secs":60}));
        assert_eq!(call(p, "POST", "/v1/config", "", r#"{"tier":"huge"}"#).0, 400);
        assert_eq!(call(p, "POST", "/v1/config", "", r#"{"nope":1}"#).0, 400);
    }

    #[test]
    fn browsers_and_foreign_hosts_are_refused() {
        let p = start();
        assert_eq!(call(p, "POST", "/v1/voice/toggle", "Origin: https://evil.example\r\n", "").0, 403);
        assert_eq!(call(p, "GET", "/v1/context", "Sec-Fetch-Site: cross-site\r\n", "").0, 403);
        assert_eq!(raw(p, "GET /health HTTP/1.1\r\nHost: evil.example:18766\r\n\r\n").0, 403);
        assert_eq!(raw(p, "GET /health HTTP/1.1\r\n\r\n").0, 403);
    }

    #[test]
    fn malformed_requests_get_clean_errors() {
        let p = start();
        assert_eq!(raw(p, "garbage\r\n\r\n").0, 400);
        assert_eq!(call(p, "GET", "/nope", "", "").0, 404);
        assert_eq!(call(p, "GET", "/v1/rerank", "", "").0, 405);
        assert_eq!(call(p, "POST", "/v1/rerank", "", "{").0, 400);
        let h = format!("Host: localhost:{p}\r\n");
        assert_eq!(raw(p, &format!("POST /v1/rerank HTTP/1.1\r\n{h}Content-Length: 99999999\r\n\r\n")).0, 413);
        assert_eq!(raw(p, &format!("POST /v1/rerank HTTP/1.1\r\n{h}Transfer-Encoding: chunked\r\n\r\n")).0, 411);
        assert_eq!(raw(p, &format!("GET /health HTTP/1.1\r\n{h}X: {}\r\n\r\n", "a".repeat(20_000))).0, 413);
    }

    #[test]
    fn body_split_across_packets() {
        let p = start();
        let body = r#"{"op":"set","text":"今天"}"#;
        let mut s = TcpStream::connect(("127.0.0.1", p)).unwrap();
        write!(s, "POST /v1/context HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n", body.len()).unwrap();
        for part in body.as_bytes().chunks(5) {
            std::thread::sleep(Duration::from_millis(5));
            s.write_all(part).unwrap();
        }
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        assert!(out.contains("\"chars\":2"), "{out}");
    }
}
