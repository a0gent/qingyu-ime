mod llm_manager;
mod playground;
mod tray;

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

fn handle_request(state: &Arc<SharedState>, req: DaemonRequest) -> DaemonResponse {
    match req {
        DaemonRequest::Query {
            seq,
            pinyin,
            context,
            page,
            page_size,
        } => {
            let (fast, ctx_snapshot) = {
                let mut eng = state.engine.lock().unwrap();
                if !context.is_empty() {
                    eng.set_context(&context);
                }
                let q = eng.query_fast(&pinyin, page, page_size);
                (q, eng.context().to_string())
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

            // Kick off async AI rerank in background when >= 3 syllables and AI is enabled
            let should_ai = fast.syllables.len() >= 3
                && state.llm.lock().unwrap().tier() != ModelTier::Off;

            if should_ai {
                let st = state.clone();
                let syls = fast.syllables.clone();
                let fast_texts: Vec<String> = cands.iter().map(|c| c.text.clone()).collect();
                {
                    let mut slots = state.async_slots.lock().unwrap();
                    if slots.len() > 64 {
                        slots.clear();
                    }
                    slots.insert(seq, AsyncSlot::default());
                }
                std::thread::spawn(move || {
                    // Brief debounce so rapid keystrokes don't thrash the LLM
                    std::thread::sleep(Duration::from_millis(120));
                    let (ok, endpoint) = {
                        let mut g = st.llm.lock().unwrap();
                        (g.ensure_started(), g.endpoint())
                    };
                    let mut slot = AsyncSlot {
                        ready: true,
                        ..Default::default()
                    };
                    if ok {
                        let client = LlmClient::new(AiConfig {
                            endpoint,
                            ..Default::default()
                        });
                        if let Some(rr) = client.rerank_pinyin(&ctx_snapshot, &syls, &fast_texts) {
                            st.last_latency_ms.store(rr.latency_ms, Ordering::Relaxed);
                            slot.latency_ms = rr.latency_ms;
                            if fast_texts.first().map(|s| s.as_str()) != Some(rr.text.as_str()) {
                                slot.ai_candidate = Some(IpcCandidate {
                                    text: rr.text,
                                    comment: "AI".to_string(),
                                    is_ai: true,
                                });
                            }
                        }
                    }
                    st.async_slots.lock().unwrap().insert(seq, slot);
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

            let commit_seq = state.next_commit_seq.fetch_add(1, Ordering::Relaxed);
            let should_ghost = ctx_snapshot.chars().count() >= 2
                && state.llm.lock().unwrap().tier() != ModelTier::Off;

            if should_ghost {
                let st = state.clone();
                state
                    .async_slots
                    .lock()
                    .unwrap()
                    .insert(commit_seq, AsyncSlot::default());
                std::thread::spawn(move || {
                    let (ok, endpoint) = {
                        let mut g = st.llm.lock().unwrap();
                        (g.ensure_started(), g.endpoint())
                    };
                    let mut slot = AsyncSlot {
                        ready: true,
                        ..Default::default()
                    };
                    if ok {
                        let client = LlmClient::new(AiConfig {
                            endpoint,
                            ..Default::default()
                        });
                        if let Some(g) = client.predict_ghost(&ctx_snapshot) {
                            st.last_latency_ms.store(g.latency_ms, Ordering::Relaxed);
                            slot.ghost_text = g.text;
                            slot.latency_ms = g.latency_ms;
                        }
                    }
                    st.async_slots.lock().unwrap().insert(commit_seq, slot);
                });
            }

            DaemonResponse::CommitAck {
                ghost_text: String::new(),
                ai_pending: should_ghost,
                seq: commit_seq,
            }
        }
        DaemonRequest::ClearContext => {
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
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{ReadFile, WriteFile, PIPE_ACCESS_DUPLEX};
    use windows_sys::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE,
        PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
    };

    let pipe_name: Vec<u16> = OsStr::new(r"\\.\pipe\QingyuIME")
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    while running.load(Ordering::SeqCst) {
        unsafe {
            let handle = CreateNamedPipeW(
                pipe_name.as_ptr(),
                PIPE_ACCESS_DUPLEX,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                PIPE_UNLIMITED_INSTANCES,
                16384,
                16384,
                0,
                null_mut(),
            );
            if handle == INVALID_HANDLE_VALUE {
                std::thread::sleep(Duration::from_millis(200));
                continue;
            }

            let connected = ConnectNamedPipe(handle, null_mut());
            if connected == 0 {
                // ERROR_PIPE_CONNECTED (535) is also valid
                let err = windows_sys::Win32::Foundation::GetLastError();
                if err != 535 {
                    CloseHandle(handle);
                    continue;
                }
            }

            let st = state.clone();
            let raw_handle = handle as usize;
            std::thread::spawn(move || {
                let handle = raw_handle as windows_sys::Win32::Foundation::HANDLE;
                let mut buf = [0u8; 8192];
                let mut acc = String::new();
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
                    acc.push_str(&String::from_utf8_lossy(&buf[..read_bytes as usize]));
                    while let Some(pos) = acc.find('\n') {
                        let line = acc[..pos].trim().to_string();
                        acc = acc[pos + 1..].to_string();
                        if line.is_empty() {
                            continue;
                        }
                        let resp = match serde_json::from_str::<DaemonRequest>(&line) {
                            Ok(req) => handle_request(&st, req),
                            Err(e) => DaemonResponse::Error {
                                message: format!("bad json: {}", e),
                            },
                        };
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
    let base_dir = resolve_base_dir();
    let dict = load_dictionary(&base_dir);
    let llm: SharedLlm = Arc::new(Mutex::new(LlmManager::new(base_dir.clone(), DEFAULT_LLM_PORT)));

    if args.iter().any(|a| a == "--playground") {
        let mut engine = ImeEngine::new(dict, EngineConfig::default());
        playground::run_playground(&mut engine, llm);
        return;
    }

    let state = Arc::new(SharedState {
        engine: Mutex::new(ImeEngine::new(dict, EngineConfig::default())),
        llm: llm.clone(),
        async_slots: Mutex::new(HashMap::new()),
        last_latency_ms: AtomicU64::new(0),
        next_commit_seq: AtomicU64::new(100_000),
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

    // Run Win32 System Tray loop on main thread
    tray::run_tray_loop(llm, running);
}
