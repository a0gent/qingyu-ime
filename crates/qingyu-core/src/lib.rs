//! 轻语输入法的平台无关核心：LLM 客户端、Lua 邮箱协议、ASR 输出解析、结果缓存。

pub mod ai;
pub mod asr;
pub mod cache;
pub mod mailbox;

pub use ai::{AiConfig, LlmClient, Prediction, RerankResult};
pub use cache::LruCache;
