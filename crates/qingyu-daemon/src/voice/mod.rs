//! 离线语音输入：录音 → `sherpa-onnx-offline` 识别 → 送进当前输入框。
//! 平台差异只有「录音」和「上屏」两件事，分别在 windows.rs / macos.rs。

#[cfg(target_os = "macos")]
#[path = "macos.rs"]
mod imp;
#[cfg(windows)]
#[path = "windows.rs"]
mod imp;
#[cfg(not(any(windows, target_os = "macos")))]
mod imp {
    pub fn record(_: &std::sync::atomic::AtomicBool, _: &mut super::Endpointer) -> Result<Vec<i16>, String> {
        Err("此平台不支持录音".into())
    }
    pub fn inject(_: &str) -> Result<(), String> {
        Err("此平台不支持上屏".into())
    }
    pub fn cue(_: super::Cue) {}
}

use crate::paths::exe_name;
use crate::process::run_with_timeout;
use qingyu_core::asr::parse_transcript;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::Arc;
use std::time::Duration;

pub const SAMPLE_RATE: u32 = 16_000;
const TRANSCRIBE_TIMEOUT: Duration = Duration::from_secs(30);

const IDLE: u8 = 0;
const RECORDING: u8 = 1;
const RECOGNIZING: u8 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cue {
    Start,
    Done,
    Failed,
}

/// 判断什么时候该停止录音。
pub struct Endpointer {
    heard: bool,
    silence: usize,
    total: usize,
}

impl Endpointer {
    const SPEECH_RMS: f64 = 300.0;
    const TRAILING_SILENCE: usize = SAMPLE_RATE as usize * 3 / 2; // 说完停顿 1.5 秒
    const GIVE_UP: usize = SAMPLE_RATE as usize * 8; // 8 秒没人说话
    const MAX: usize = SAMPLE_RATE as usize * 60;

    pub fn new() -> Self {
        Self { heard: false, silence: 0, total: 0 }
    }

    /// 喂入一段采样，返回 true 表示该停了。
    pub fn push(&mut self, samples: &[i16]) -> bool {
        if samples.is_empty() {
            return self.finished();
        }
        let sum: f64 = samples.iter().map(|&s| f64::from(s).powi(2)).sum();
        self.total += samples.len();
        if (sum / samples.len() as f64).sqrt() >= Self::SPEECH_RMS {
            self.heard = true;
            self.silence = 0;
        } else {
            self.silence += samples.len();
        }
        self.finished()
    }

    fn finished(&self) -> bool {
        self.total >= Self::MAX || self.silence >= if self.heard { Self::TRAILING_SILENCE } else { Self::GIVE_UP }
    }

    pub fn heard_speech(&self) -> bool {
        self.heard
    }
}

struct Shared {
    asr_dir: PathBuf,
    run_dir: PathBuf,
    state: AtomicU8,
    stop: AtomicBool,
    on_text: Box<dyn Fn(&str) + Send + Sync>,
}

pub struct Voice(Arc<Shared>);

impl Voice {
    pub fn new(home: PathBuf, on_text: impl Fn(&str) + Send + Sync + 'static) -> Self {
        Self(Arc::new(Shared {
            asr_dir: home.join("asr"),
            run_dir: home.join("run"),
            state: AtomicU8::new(IDLE),
            stop: AtomicBool::new(false),
            on_text: Box::new(on_text),
        }))
    }

    pub fn available(&self) -> bool {
        asr_files(&self.0.asr_dir).is_some()
    }

    pub fn state(&self) -> &'static str {
        match self.0.state.load(Ordering::SeqCst) {
            RECORDING => "recording",
            RECOGNIZING => "recognizing",
            _ => "idle",
        }
    }

    /// 空闲时开始录音；录音中则结束并识别；识别中忽略。
    pub fn toggle(&self) -> Result<&'static str, &'static str> {
        let me = &self.0;
        if !self.available() {
            return Err("未安装离线语音组件");
        }
        match me.state.compare_exchange(IDLE, RECORDING, Ordering::SeqCst, Ordering::SeqCst) {
            Ok(_) => {
                me.stop.store(false, Ordering::SeqCst);
                let me = me.clone();
                std::thread::spawn(move || {
                    let result = me.session();
                    if let Err(e) = &result {
                        crate::log!("[voice] {e}");
                    }
                    imp::cue(if result.is_ok() { Cue::Done } else { Cue::Failed });
                    me.state.store(IDLE, Ordering::SeqCst);
                });
            }
            Err(RECORDING) => me.stop.store(true, Ordering::SeqCst),
            Err(_) => {}
        }
        Ok(self.state())
    }
}

impl Shared {
    fn session(&self) -> Result<(), String> {
        imp::cue(Cue::Start);
        let mut end = Endpointer::new();
        let samples = imp::record(&self.stop, &mut end)?;
        if !end.heard_speech() || samples.len() < SAMPLE_RATE as usize / 4 {
            return Err("没有听到说话（若一直如此，请检查麦克风权限）".into());
        }
        self.state.store(RECOGNIZING, Ordering::SeqCst);
        let _ = std::fs::create_dir_all(&self.run_dir);
        let wav = self.run_dir.join("voice.wav");
        std::fs::write(&wav, wav_bytes(&samples)).map_err(|e| format!("写录音失败: {e}"))?;
        let text = transcribe(&self.asr_dir, &wav);
        let _ = std::fs::remove_file(&wav);
        let text = text?;
        imp::inject(&text)?;
        (self.on_text)(&text);
        Ok(())
    }
}

fn asr_files(dir: &Path) -> Option<[PathBuf; 3]> {
    let files = [exe_name("sherpa-onnx-offline"), "model.int8.onnx".into(), "tokens.txt".into()].map(|n| dir.join(n));
    files.iter().all(|p| p.is_file()).then_some(files)
}

pub fn transcribe(asr_dir: &Path, wav: &Path) -> Result<String, String> {
    let [exe, model, tokens] = asr_files(asr_dir).ok_or("未安装离线语音组件")?;
    let mut cmd = Command::new(exe);
    cmd.arg(format!("--sense-voice-model={}", model.display()))
        .arg(format!("--tokens={}", tokens.display()))
        .args(["--sense-voice-use-itn=1", "--num-threads=2"])
        .arg(wav);
    let out = run_with_timeout(&mut cmd, TRANSCRIBE_TIMEOUT).map_err(|e| format!("识别程序运行失败: {e}"))?;
    if !out.status.success() {
        return Err(format!("识别程序异常退出: {}", out.status));
    }
    parse_transcript(&String::from_utf8_lossy(&out.stdout), &String::from_utf8_lossy(&out.stderr))
        .ok_or_else(|| "没有识别出文字".into())
}

fn wav_bytes(samples: &[i16]) -> Vec<u8> {
    let data_len = samples.len() as u32 * 2;
    let mut v = Vec::with_capacity(44 + data_len as usize);
    v.extend_from_slice(b"RIFF");
    v.extend_from_slice(&(36 + data_len).to_le_bytes());
    v.extend_from_slice(b"WAVEfmt ");
    v.extend_from_slice(&16u32.to_le_bytes());
    v.extend_from_slice(&1u16.to_le_bytes()); // PCM
    v.extend_from_slice(&1u16.to_le_bytes()); // 单声道
    v.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    v.extend_from_slice(&(SAMPLE_RATE * 2).to_le_bytes());
    v.extend_from_slice(&2u16.to_le_bytes());
    v.extend_from_slice(&16u16.to_le_bytes());
    v.extend_from_slice(b"data");
    v.extend_from_slice(&data_len.to_le_bytes());
    v.extend(samples.iter().flat_map(|s| s.to_le_bytes()));
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpointer_stops_after_trailing_silence_only_once_speech_was_heard() {
        let (loud, quiet) = (vec![3000i16; 1600], vec![5i16; 1600]); // 各 0.1 秒
        let mut e = Endpointer::new();
        for _ in 0..70 {
            assert!(!e.push(&quiet), "开口前的安静不应提前结束");
        }
        assert!(!e.push(&loud));
        for _ in 0..14 {
            assert!(!e.push(&quiet));
        }
        assert!(e.push(&quiet));
        assert!(e.heard_speech());
    }

    #[test]
    fn endpointer_gives_up_and_caps_length() {
        let mut e = Endpointer::new();
        assert_eq!((1..).find(|_| e.push(&[0; 1600])), Some(80));
        assert!(!e.heard_speech());
        let mut e = Endpointer::new();
        assert_eq!((1..).find(|_| e.push(&[9000; 1600])), Some(600));
    }

    #[test]
    fn wav_header_is_valid() {
        let v = wav_bytes(&[1, -1]);
        assert_eq!(v.len(), 48);
        assert_eq!((&v[..4], &v[8..16], &v[36..40]), (&b"RIFF"[..], &b"WAVEfmt "[..], &b"data"[..]));
        assert_eq!(u32::from_le_bytes(v[24..28].try_into().unwrap()), 16_000);
        assert_eq!(&v[44..], &[1, 0, 255, 255]);
    }

    #[test]
    fn toggle_without_components_is_an_error() {
        let v = Voice::new(crate::paths::test_dir("voice"), |_| {});
        assert!(!v.available());
        assert!(v.toggle().is_err());
        assert_eq!(v.state(), "idle");
    }

    #[cfg(unix)]
    #[test]
    fn transcribes_through_a_process_that_only_writes_stderr() {
        use std::os::unix::fs::PermissionsExt;
        let dir = crate::paths::test_dir("asr");
        for f in ["model.int8.onnx", "tokens.txt", "a.wav"] {
            std::fs::write(dir.join(f), "x").unwrap();
        }
        let exe = dir.join("sherpa-onnx-offline");
        let install = |script: &str| {
            std::fs::write(&exe, script).unwrap();
            std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        install("#!/bin/sh\necho 'Started' >&2\necho '{\"text\": \"<|zh|>今天天气真好\"}' >&2\necho '----' >&2\n");
        assert_eq!(transcribe(&dir, &dir.join("a.wav")).as_deref(), Ok("今天天气真好"));
        install("#!/bin/sh\necho 'Errors in config!' >&2\nexit 255\n");
        assert!(transcribe(&dir, &dir.join("a.wav")).is_err());
    }

    /// 用真实的 sherpa-onnx + SenseVoice 跑一遍：
    /// `QINGYU_ASR_DIR=<含程序和模型的目录> QINGYU_ASR_WAV=zh.wav cargo test -- --ignored real_sherpa`
    #[test]
    #[ignore = "需要本机已下载语音模型"]
    fn real_sherpa_binary() {
        let env = |k: &str| PathBuf::from(std::env::var_os(k).unwrap());
        let text = transcribe(&env("QINGYU_ASR_DIR"), &env("QINGYU_ASR_WAV")).unwrap();
        println!("识别结果: {text}");
        assert!(text.contains("开放时间"));
    }
}
