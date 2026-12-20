use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IpcCandidate {
    pub text: String,
    #[serde(default)]
    pub comment: String,
    #[serde(default)]
    pub is_ai: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum DaemonRequest {
    Query {
        seq: u64,
        pinyin: String,
        #[serde(default)]
        context: String,
        #[serde(default)]
        page: usize,
        #[serde(default = "default_page_size")]
        page_size: usize,
    },
    PollAsync {
        seq: u64,
    },
    Commit {
        pinyin: String,
        text: String,
        #[serde(default)]
        context: String,
    },
    ClearContext,
    FocusState {
        focused: bool,
        caret_left: i32,
        caret_top: i32,
        caret_right: i32,
        caret_bottom: i32,
    },
    Status,
    SwitchModel {
        tier: String,
    },
    SwitchDevice {
        device: String,
    },
}

fn default_page_size() -> usize {
    5
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DaemonResponse {
    QueryResult {
        seq: u64,
        preedit: String,
        candidates: Vec<IpcCandidate>,
        total: usize,
        #[serde(default)]
        ghost_text: String,
        #[serde(default)]
        ai_pending: bool,
    },
    AsyncUpdate {
        seq: u64,
        #[serde(default)]
        ai_candidate: Option<IpcCandidate>,
        #[serde(default)]
        ghost_text: String,
        #[serde(default)]
        ready: bool,
        #[serde(default)]
        latency_ms: u64,
    },
    CommitAck {
        #[serde(default)]
        ghost_text: String,
        #[serde(default)]
        ai_pending: bool,
        seq: u64,
    },
    Status {
        model_tier: String,
        model_name: String,
        device_mode: String,
        llm_running: bool,
        last_latency_ms: u64,
    },
    Ok,
    Error {
        message: String,
    },
}
