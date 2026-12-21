mod llm_manager;
mod osk;
mod playground;
mod touchbar;
mod tray;
mod voice;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use qingyu_core::{
    AiConfig, DaemonRequest, DaemonResponse, Dictionary, EngineConfig, ImeEngine, IpcCandidate,
    LlmClient,
};

use crate::llm_manager::{DeviceMode, LlmManager, ModelTier, SharedLlm};

const DEFAULT_LLM_PORT: u16 = 18765;

#[derive(Default)]
struct AsyncSlot {
    ai_candidate: Option<IpcCandidate>,
    ghost_text: String,
    ready: bool,
    latency_ms: u64,
}

struct SharedState {
    engine: Mutex<ImeEngine>,
    llm: SharedLlm,
    ai_enabled: Arc<AtomicBool>,
    async_slots: Mutex<HashMap<u64, AsyncSlot>>,
    last_latency_ms: AtomicU64,
    next_commit_seq: AtomicU64,
}

fn resolve_base_dir() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            if dir.join("data").exists() || dir.join("models").exists() {
                return dir.to_path_buf();
            }
        }
    }
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

fn load_dictionary(base_dir: &PathBuf) -> Dictionary {
    let candidates = [
        base_dir.join("data").join("qingyu_dict.tsv"),
        base_dir.join("qingyu_dict.tsv"),
    ];
    for p in candidates {
        if p.exists() {
            match Dictionary::load_from_file(&p) {
                Ok(mut d) => {
                    d.load_user_dict(base_dir.join("data").join("user_dict.tsv"));
                    eprintln!("[dict] loaded {:?}", p);
                    return d;
                }
                Err(e) => eprintln!("[dict] failed to load {:?}: {}", p, e),
            }
        }
    }
    eprintln!("[dict] using built-in fallback dictionary");
    Dictionary::load_fallback()
}

impl SharedState {
    fn start_async(&self, seq: u64) {
        let mut slots = self.async_slots.lock().unwrap();
        if slots.len() >= 64 {
            slots.retain(|_, slot| !slot.ready);
            if slots.len() >= 64 {
                slots.clear();
            }
        }
        slots.insert(seq, AsyncSlot::default());
    }

    fn finish_async(&self, seq: u64, slot: AsyncSlot) {
        if let Some(pending) = self.async_slots.lock().unwrap().get_mut(&seq) {
            *pending = slot;
        }
    }

    fn ready_llm(&self, still_current: impl Fn() -> bool) -> Option<LlmClient> {
        let mut manager = self.llm.lock().unwrap();
        if !still_current() || !manager.ensure_started() {
            return None;
        }
        Some(LlmClient::new(AiConfig {
            endpoint: manager.endpoint(),
            ..Default::default()
        }))
    }
}

fn handle_request(
    state: &Arc<SharedState>,
    latest_input: &Arc<AtomicU64>,
    req: DaemonRequest,
) -> DaemonResponse {
    match req {
        DaemonRequest::Query {
            seq,
            pinyin,
            context,
            page,
            page_size,
        } => {
            let (fast, ai_pool, ctx_snapshot) = {
                let mut eng = state.engine.lock().unwrap();
                if !context.is_empty() {
                    eng.set_context(&context);
                }
                let q = eng.query_fast(&pinyin, page, page_size);
                // Give AI rerank a wider candidate pool (top 12) than the 5-item UI page
                // so lower-ranked but contextually right phrases can be rescued.
                let pool = if page == 0 {
                    eng.query_fast(&pinyin, 0, page_size.max(12))
                        .candidates
                        .into_iter()
                        .map(|c| c.text)
                        .collect()
                } else {
                    Vec::new()
                };
                (q, pool, eng.context().to_string())
            };

            let cands: Vec<IpcCandidate> = fast
                .candidates
                .iter()
                .map(|c| IpcCandidate {
                    text: c.text.clone(),
                    comment: c.comment.clone(),
                    is_ai: c.is_ai,
                })
                .collect();

            let generation = latest_input.fetch_add(1, Ordering::Relaxed) + 1;
            let has_context = !ctx_snapshot.trim().is_empty();
            let should_ai = page == 0
                && (fast.syllables.len() >= 3 || (fast.syllables.len() >= 2 && has_context))
                && ai_pool.len() >= 2
                && state.ai_enabled.load(Ordering::Relaxed);

            if should_ai {
                let st = state.clone();
                let latest_input = latest_input.clone();
                let syls = fast.syllables;
                let fast_texts = ai_pool;
                st.start_async(seq);
                std::thread::spawn(move || {
                    // Coalesce rapid keystrokes, including those during model startup.
                    std::thread::sleep(Duration::from_millis(120));
                    let current = || latest_input.load(Ordering::Relaxed) == generation;
                    let mut slot = AsyncSlot {
                        ready: true,
                        ..Default::default()
                    };
                    if current() {
                        if let Some(client) = st.ready_llm(current).filter(|_| current()) {
                            if let Some(rr) =
                                client.rerank_pinyin(&ctx_snapshot, &syls, &fast_texts)
                            {
                                st.last_latency_ms.store(rr.latency_ms, Ordering::Relaxed);
                                slot.latency_ms = rr.latency_ms;
                                slot.ai_candidate = Some(IpcCandidate {
                                    text: rr.text,
                                    comment: "AI".to_string(),
                                    is_ai: true,
                                });
                            }
                        }
                    }
                    st.finish_async(seq, slot);
                });
            }

            DaemonResponse::QueryResult {
                seq,
                preedit: fast.preedit,
                candidates: cands,
                total: fast.total,
                ghost_text: String::new(),
                ai_pending: should_ai,
            }
        }
        DaemonRequest::PollAsync { seq } => {
            let slots = state.async_slots.lock().unwrap();
            if let Some(slot) = slots.get(&seq) {
                DaemonResponse::AsyncUpdate {
                    seq,
                    ai_candidate: slot.ai_candidate.clone(),
                    ghost_text: slot.ghost_text.clone(),
                    ready: slot.ready,
                    latency_ms: slot.latency_ms,
                }
            } else {
                DaemonResponse::AsyncUpdate {
                    seq,
                    ai_candidate: None,
                    ghost_text: String::new(),
                    ready: true,
                    latency_ms: 0,
                }
            }
        }
        DaemonRequest::Commit {
            pinyin,
            text,
            context,
        } => {
            let ctx_snapshot = {
                let mut eng = state.engine.lock().unwrap();
                if !context.is_empty() {
                    eng.set_context(&context);
                }
                eng.commit(&pinyin, &text);
                eng.context().to_string()
            };

            latest_input.fetch_add(1, Ordering::Relaxed);
            let commit_seq = state.next_commit_seq.fetch_add(1, Ordering::Relaxed);
            let should_ghost =
                ctx_snapshot.chars().count() >= 2 && state.ai_enabled.load(Ordering::Relaxed);

            if should_ghost {
                let st = state.clone();
                st.start_async(commit_seq);
                std::thread::spawn(move || {
                    let mut slot = AsyncSlot {
                        ready: true,
                        ..Default::default()
                    };
                    if let Some(client) = st.ready_llm(|| true) {
                        if let Some(g) = client.predict_ghost(&ctx_snapshot) {
                            st.last_latency_ms.store(g.latency_ms, Ordering::Relaxed);
                            slot.ghost_text = g.text;
                            slot.latency_ms = g.latency_ms;
                        }
                    }
                    st.finish_async(commit_seq, slot);
                });
            }

            DaemonResponse::CommitAck {
                ghost_text: String::new(),
                ai_pending: should_ghost,
                seq: commit_seq,
            }
        }
        DaemonRequest::FocusState {
            focused,
            caret_left,
            caret_top,
            caret_right,
            caret_bottom,
        } => {
            crate::tray::notify_focus_state(
                focused,
                (caret_left, caret_top, caret_right, caret_bottom),
            );
            DaemonResponse::Ok
        }
        DaemonRequest::ClearContext => {
            latest_input.fetch_add(1, Ordering::Relaxed);
            state.engine.lock().unwrap().clear_context();
            DaemonResponse::Ok
        }
        DaemonRequest::Status => {
            let mut g = state.llm.lock().unwrap();
            DaemonResponse::Status {
                model_tier: g.tier().as_str().to_string(),
                model_name: g.tier().display_name().to_string(),
                device_mode: g.device().as_str().to_string(),
                llm_running: g.is_running(),
                last_latency_ms: state.last_latency_ms.load(Ordering::Relaxed),
            }
        }
        DaemonRequest::SwitchModel { tier } => match ModelTier::from_str(&tier) {
            Some(t) => {
                state.llm.lock().unwrap().set_tier(t);
                DaemonResponse::Ok
            }
            None => DaemonResponse::Error {
                message: format!("unknown model tier: {}", tier),
            },
        },
        DaemonRequest::SwitchDevice { device } => match DeviceMode::from_str(&device) {
            Some(d) => {
                state.llm.lock().unwrap().set_device(d);
                DaemonResponse::Ok
            }
            None => DaemonResponse::Error {
                message: format!("unknown device mode: {}", device),
            },
        },
    }
}

#[cfg(windows)]
fn run_named_pipe_server(state: Arc<SharedState>, running: Arc<AtomicBool>) {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr::null_mut;
    use windows_sys::Win32::Foundation::{
        CloseHandle, GetLastError, LocalFree, ERROR_PIPE_CONNECTED, INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
    };
    use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
    use windows_sys::Win32::Storage::FileSystem::{
        ReadFile, WriteFile, FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX,
    };
    use windows_sys::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE,
        PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
    };

    let pipe_name: Vec<u16> = OsStr::new(r"\\.\pipe\QingyuIME")
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    // Allow interactive desktop clients to read/write even when the daemon is elevated.
    let sddl: Vec<u16> = "D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;OW)(A;;GRGW;;;IU)S:(ML;;NW;;;ME)"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut descriptor = null_mut();
    if unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            null_mut(),
        )
    } == 0
    {
        eprintln!(
            "[pipe] security descriptor: {}",
            std::io::Error::last_os_error()
        );
        return;
    }
    let attrs = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor,
        bInheritHandle: 0,
    };
    let mut open_mode = PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE;

    while running.load(Ordering::SeqCst) {
        unsafe {
            let handle = CreateNamedPipeW(
                pipe_name.as_ptr(),
                open_mode,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                PIPE_UNLIMITED_INSTANCES,
                16384,
                16384,
                0,
                &attrs,
            );
            if handle == INVALID_HANDLE_VALUE {
                eprintln!(
                    "[pipe] CreateNamedPipeW: {}",
                    std::io::Error::last_os_error()
                );
                break;
            }
            open_mode = PIPE_ACCESS_DUPLEX;

            if ConnectNamedPipe(handle, null_mut()) == 0 && GetLastError() != ERROR_PIPE_CONNECTED {
                CloseHandle(handle);
                continue;
            }

            let st = state.clone();
            let raw_handle = handle as usize;
            std::thread::spawn(move || {
                let handle = raw_handle as windows_sys::Win32::Foundation::HANDLE;
                let mut buf = [0u8; 8192];
                let latest_input = Arc::new(AtomicU64::new(0));
                let mut acc = Vec::new();
                loop {
                    let mut read_bytes: u32 = 0;
                    let ok = ReadFile(
                        handle,
                        buf.as_mut_ptr(),
                        buf.len() as u32,
                        &mut read_bytes,
                        null_mut(),
                    );
                    if ok == 0 || read_bytes == 0 {
                        break;
                    }
                    acc.extend_from_slice(&buf[..read_bytes as usize]);
                    while let Some(pos) = acc.iter().position(|&b| b == b'\n') {
                        let resp = match serde_json::from_slice::<DaemonRequest>(&acc[..pos]) {
                            Ok(req) => handle_request(&st, &latest_input, req),
                            Err(e) => DaemonResponse::Error {
                                message: format!("bad json: {}", e),
                            },
                        };
                        acc.drain(..=pos);
                        let mut out = serde_json::to_string(&resp).unwrap_or_default();
                        out.push('\n');
                        let mut written: u32 = 0;
                        let _ = WriteFile(
                            handle,
                            out.as_ptr(),
                            out.len() as u32,
                            &mut written,
                            null_mut(),
                        );
                    }
                }
                DisconnectNamedPipe(handle);
                CloseHandle(handle);
            });
        }
    }
    unsafe { LocalFree(descriptor) };
}

#[cfg(not(windows))]
fn run_named_pipe_server(_state: Arc<SharedState>, running: Arc<AtomicBool>) {
    eprintln!("[daemon] Named Pipe server is Windows-only; use --playground on macOS/Linux.");
    while running.load(Ordering::SeqCst) {
        std::thread::sleep(Duration::from_millis(500));
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let show_osk = args.iter().any(|a| a == "--osk");
    if show_osk && tray::notify_existing_show_osk() {
        return;
    }

    let base_dir = resolve_base_dir();
    let dict = load_dictionary(&base_dir);
    let manager = LlmManager::new(base_dir.clone(), DEFAULT_LLM_PORT);
    let ai_enabled = manager.enabled_flag();
    let llm: SharedLlm = Arc::new(Mutex::new(manager));

    if args.iter().any(|a| a == "--playground") {
        let mut engine = ImeEngine::new(dict, EngineConfig::default());
        playground::run_playground(&mut engine, llm);
        return;
    }

    let state = Arc::new(SharedState {
        engine: Mutex::new(ImeEngine::new(dict, EngineConfig::default())),
        llm: llm.clone(),
        ai_enabled,
        async_slots: Mutex::new(HashMap::new()),
        last_latency_ms: AtomicU64::new(0),
        next_commit_seq: AtomicU64::new(1 << 32),
    });

    let running = Arc::new(AtomicBool::new(true));

    // Background idle-unload watcher
    {
        let llm_watch = llm.clone();
        let run_watch = running.clone();
        std::thread::spawn(move || {
            while run_watch.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_secs(15));
                llm_watch.lock().unwrap().check_idle_unload();
            }
        });
    }

    // Named Pipe IPC server thread
    {
        let st_pipe = state.clone();
        let run_pipe = running.clone();
        std::thread::spawn(move || {
            run_named_pipe_server(st_pipe, run_pipe);
        });
    }

    // Voice input: recognize speech and feed it back into the IME context.
    {
        let engine_state = state.clone();
        voice::init(
            base_dir,
            std::sync::Arc::new(move |text: String| {
                if let Ok(mut engine) = engine_state.engine.lock() {
                    engine.append_context(&text);
                }
            }),
        );
    }

    // Run Win32 System Tray loop on main thread
    tray::run_tray_loop(llm, running, show_osk);
}
