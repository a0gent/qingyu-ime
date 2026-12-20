//! Offline voice input (SenseVoiceSmall int8 via sherpa-onnx) for QingyuIME.
//!
//! On Windows this records 16 kHz / 16-bit / mono PCM straight into memory with
//! `waveIn*` (no external audio DLLs), writes a temporary WAV, transcribes it with
//! the statically-verified `sherpa-onnx-offline.exe` (zero C-API ABI risk), injects
//! the recognized UTF-16 text into the focused input box via `SendInput`, and
//! appends it to the daemon's IME context so later AI predictions see what was spoken.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

/// Removes SenseVoice-style control tags and collapses the recognized text.
/// The sherpa-onnx runtime normally strips these, but this guards against any
/// leaking through and normalizes whitespace between output lines.
pub fn sanitize_asr_output(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for line in raw.lines() {
        out.push_str(&strip_tags(line.trim()));
    }
    let joined: String = out
        .split_whitespace()
        .collect::<Vec<_>>()
        .join("");
    joined.trim().to_string()
}

fn strip_tags(s: &str) -> String {
    let mut result = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '<' {
            for n in chars.by_ref() {
                if n == '>' {
                    break;
                }
            }
        } else {
            result.push(c);
        }
    }
    result
}

static RECORDING: AtomicBool = AtomicBool::new(false);
static RECOGNIZING: AtomicBool = AtomicBool::new(false);
static LAST_TEXT: Mutex<String> = Mutex::new(String::new());

/// Callback invoked with the finalized recognized text so the daemon can append
/// it to the IME context used by later AI predictions.
pub type ContextSink = Arc<dyn Fn(String) + Send + Sync>;

static BASE_DIR: OnceLock<PathBuf> = OnceLock::new();
static CONTEXT_SINK: OnceLock<ContextSink> = OnceLock::new();

/// Configure the voice subsystem with the daemon base directory (where `asr/`
/// lives) and a sink for recognized text.
pub fn init(base_dir: PathBuf, context_sink: ContextSink) {
    let _ = BASE_DIR.set(base_dir);
    let _ = CONTEXT_SINK.set(context_sink);
}

pub fn is_recording() -> bool {
    RECORDING.load(Ordering::Relaxed)
}

pub fn is_recognizing() -> bool {
    RECOGNIZING.load(Ordering::Relaxed)
}

#[allow(dead_code)]
pub fn last_text() -> String {
    LAST_TEXT.lock().unwrap().clone()
}

#[cfg(not(windows))]
pub fn toggle() {}

#[cfg(windows)]
pub fn toggle() {
    win::toggle();
}

#[cfg(windows)]
mod win {
    use super::*;
    use std::fs::File;
    use std::io::Write;
    use std::mem::size_of;
    use std::os::windows::process::CommandExt;
    use std::path::Path;
    use std::process::Command;
    use std::ptr::null_mut;
    use std::time::Duration;
    use windows_sys::Win32::Media::Audio::{
        waveInAddBuffer, waveInClose, waveInOpen, waveInPrepareHeader, waveInReset, waveInStart,
        waveInStop, waveInUnprepareHeader, CALLBACK_FUNCTION, HWAVEIN, WAVEHDR, WAVEFORMATEX,
        WAVE_FORMAT_PCM, WAVE_MAPPER,
    };
    use windows_sys::Win32::Media::{MM_WIM_CLOSE, MM_WIM_DATA, MM_WIM_OPEN, MMSYSERR_NOERROR};
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE,
    };

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    const SAMPLE_RATE: u32 = 16_000;
    const CHANNELS: u16 = 1;
    const BITS_PER_SAMPLE: u16 = 16;
    const BUFFER_MS: usize = 200;
    const BUFFER_SAMPLES: usize = (SAMPLE_RATE as usize * BUFFER_MS) / 1000;
    const BUFFER_BYTES: usize = BUFFER_SAMPLES * 2;
    const NUM_BUFFERS: usize = 6;

    /// Trailing silence (in bytes) that triggers auto-stop once speech was seen:
    /// 1.5 s * 16000 Hz * 2 bytes/sample.
    const AUTO_STOP_SILENCE_BYTES: u32 = 1_500 * (SAMPLE_RATE as u32) * 2 / 1000;
    const SPEECH_RMS_THRESHOLD: f64 = 300.0;

    static WANTS_STOP: AtomicBool = AtomicBool::new(false);
    static AUTO_STOP: AtomicBool = AtomicBool::new(false);

    struct Capture {
        pcm: Mutex<Vec<u8>>,
        speech_seen: AtomicBool,
        trailing_silence_bytes: Mutex<u32>,
    }

    struct WaveBuffer {
        #[allow(dead_code)]
        data: Vec<u8>,
        header: WAVEHDR,
    }

    pub fn toggle() {
        if RECORDING.load(Ordering::SeqCst) {
            // Tap-to-stop: signal the recorder to finalize and transcribe.
            WANTS_STOP.store(true, Ordering::SeqCst);
        } else if !RECOGNIZING.load(Ordering::SeqCst) {
            std::thread::spawn(record_and_recognize);
        }
    }

    unsafe extern "system" fn wave_in_proc(
        hwi: HWAVEIN,
        msg: u32,
        instance: usize,
        param1: usize,
        _param2: usize,
    ) {
        if instance == 0 {
            return;
        }
        let cap = &*(instance as *const Capture);
        match msg {
            MM_WIM_DATA => {
                if param1 == 0 {
                    return;
                }
                let header = &mut *(param1 as *mut WAVEHDR);
                let recorded = header.dwBytesRecorded as usize;
                if recorded > 0 {
                    let samples = std::slice::from_raw_parts(header.lpData as *const u8, recorded);
                    let mut sum_sq: f64 = 0.0;
                    let mut n: usize = 0;
                    for chunk in samples.chunks_exact(2) {
                        let s = i16::from_le_bytes([chunk[0], chunk[1]]) as f64;
                        sum_sq += s * s;
                        n += 1;
                    }
                    let rms = if n > 0 { (sum_sq / n as f64).sqrt() } else { 0.0 };

                    {
                        let mut pcm = cap.pcm.lock().unwrap();
                        pcm.extend_from_slice(samples);
                    }
                    if rms >= SPEECH_RMS_THRESHOLD {
                        cap.speech_seen.store(true, Ordering::Relaxed);
                        *cap.trailing_silence_bytes.lock().unwrap() = 0;
                    } else if cap.speech_seen.load(Ordering::Relaxed) {
                        let mut sil = cap.trailing_silence_bytes.lock().unwrap();
                        *sil += recorded as u32;
                        if *sil >= AUTO_STOP_SILENCE_BYTES {
                            AUTO_STOP.store(true, Ordering::SeqCst);
                        }
                    }
                }
                if !(WANTS_STOP.load(Ordering::SeqCst) || AUTO_STOP.load(Ordering::SeqCst)) {
                    waveInAddBuffer(hwi, header, size_of::<WAVEHDR>() as u32);
                }
            }
            MM_WIM_OPEN | MM_WIM_CLOSE => {}
            _ => {}
        }
    }

    fn record_and_recognize() {
        if RECORDING.swap(true, Ordering::SeqCst) {
            return;
        }
        WANTS_STOP.store(false, Ordering::SeqCst);
        AUTO_STOP.store(false, Ordering::SeqCst);

        let pcm = capture_audio();

        RECORDING.store(false, Ordering::SeqCst);

        let Some(pcm) = pcm.filter(|p| p.len() >= SAMPLE_RATE as usize * 2 / 4) else {
            // Less than ~0.25s of audio: ignore accidental taps.
            return;
        };

        RECOGNIZING.store(true, Ordering::SeqCst);
        let recognized = transcribe(&pcm);
        RECOGNIZING.store(false, Ordering::SeqCst);

        if let Some(text) = recognized.filter(|t| !t.is_empty()) {
            inject_unicode(&text);
            *LAST_TEXT.lock().unwrap() = text.clone();
            if let Some(sink) = CONTEXT_SINK.get() {
                sink(text);
            }
        }
    }

    fn capture_audio() -> Option<Vec<u8>> {
        let cap = Box::new(Capture {
            pcm: Mutex::new(Vec::new()),
            speech_seen: AtomicBool::new(false),
            trailing_silence_bytes: Mutex::new(0),
        });
        let cap_ptr = &*cap as *const Capture as usize;

        let format = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_PCM as u16,
            nChannels: CHANNELS,
            nSamplesPerSec: SAMPLE_RATE,
            nAvgBytesPerSec: SAMPLE_RATE * CHANNELS as u32 * (BITS_PER_SAMPLE / 8) as u32,
            nBlockAlign: CHANNELS * (BITS_PER_SAMPLE / 8),
            wBitsPerSample: BITS_PER_SAMPLE,
            cbSize: 0,
        };

        let mut hwi: HWAVEIN = null_mut();
        let rc = unsafe {
            waveInOpen(
                &mut hwi,
                WAVE_MAPPER,
                &format,
                wave_in_proc as usize,
                cap_ptr,
                CALLBACK_FUNCTION,
            )
        };
        if rc != MMSYSERR_NOERROR {
            eprintln!("[voice] waveInOpen failed: {}", rc);
            return None;
        }

        let mut buffers: Vec<WaveBuffer> = (0..NUM_BUFFERS)
            .map(|_| {
                let data = vec![0u8; BUFFER_BYTES];
                let header = WAVEHDR {
                    lpData: data.as_ptr() as *mut u8,
                    dwBufferLength: BUFFER_BYTES as u32,
                    dwBytesRecorded: 0,
                    dwUser: 0,
                    dwFlags: 0,
                    dwLoops: 0,
                    lpNext: null_mut(),
                    reserved: 0,
                };
                WaveBuffer { data, header }
            })
            .collect();

        for buffer in buffers.iter_mut() {
            if unsafe {
                waveInPrepareHeader(hwi, &mut buffer.header, size_of::<WAVEHDR>() as u32)
            } != MMSYSERR_NOERROR
            {
                unsafe { waveInClose(hwi) };
                return None;
            }
            if unsafe { waveInAddBuffer(hwi, &mut buffer.header, size_of::<WAVEHDR>() as u32) }
                != MMSYSERR_NOERROR
            {
                unsafe { waveInClose(hwi) };
                return None;
            }
        }

        if unsafe { waveInStart(hwi) } != MMSYSERR_NOERROR {
            unsafe { waveInClose(hwi) };
            return None;
        }

        // Wait for tap-to-stop or trailing-silence auto-stop.
        while !(WANTS_STOP.load(Ordering::SeqCst) || AUTO_STOP.load(Ordering::SeqCst)) {
            std::thread::sleep(Duration::from_millis(30));
        }

        unsafe {
            waveInStop(hwi);
            waveInReset(hwi);
        }
        // Let any in-flight callbacks drain before unpreparing the buffers.
        std::thread::sleep(Duration::from_millis(80));

        for buffer in buffers.iter_mut() {
            unsafe {
                waveInUnprepareHeader(hwi, &mut buffer.header, size_of::<WAVEHDR>() as u32);
            }
        }
        unsafe { waveInClose(hwi) };

        // No callbacks can fire after waveInClose, so reading the accumulated
        // PCM from the capture box is safe.
        let pcm = cap.pcm.lock().unwrap().clone();
        drop(cap);
        Some(pcm)
    }

    fn transcribe(pcm: &[u8]) -> Option<String> {
        let base = BASE_DIR.get()?;
        let exe = base.join("asr").join("sherpa-onnx-offline.exe");
        let model = base.join("asr").join("model.int8.onnx");
        let tokens = base.join("asr").join("tokens.txt");
        if !exe.exists() || !model.exists() || !tokens.exists() {
            eprintln!("[voice] ASR files missing under {:?}", base.join("asr"));
            return None;
        }

        let wav_dir = std::env::temp_dir();
        let wav_path = wav_dir.join(format!(
            "qingyu_voice_{}.wav",
            std::process::id()
        ));
        write_wav(&wav_path, pcm).ok()?;

        let mut cmd = Command::new(&exe);
        cmd.arg(format!("--sense-voice-model={}", model.display()))
            .arg(format!("--tokens={}", tokens.display()))
            .arg("--sense-voice-use-itn=1")
            .arg("--num-threads=2")
            .arg(&wav_path)
            .creation_flags(CREATE_NO_WINDOW);

        let output = cmd.output().ok()?;
        let _ = std::fs::remove_file(&wav_path);
        if !output.status.success() {
            return None;
        }
        let text = String::from_utf8_lossy(&output.stdout).to_string();
        let cleaned = sanitize_asr_output(&text);
        if cleaned.is_empty() {
            None
        } else {
            Some(cleaned)
        }
    }

    fn write_wav(path: &Path, pcm: &[u8]) -> std::io::Result<()> {
        let byte_rate = SAMPLE_RATE * CHANNELS as u32 * (BITS_PER_SAMPLE / 8) as u32;
        let block_align = CHANNELS * (BITS_PER_SAMPLE / 8);
        let data_len = pcm.len() as u32;
        let mut f = File::create(path)?;
        f.write_all(b"RIFF")?;
        f.write_all(&(36 + data_len).to_le_bytes())?;
        f.write_all(b"WAVE")?;
        f.write_all(b"fmt ")?;
        f.write_all(&16u32.to_le_bytes())?;
        f.write_all(&1u16.to_le_bytes())?;
        f.write_all(&CHANNELS.to_le_bytes())?;
        f.write_all(&SAMPLE_RATE.to_le_bytes())?;
        f.write_all(&byte_rate.to_le_bytes())?;
        f.write_all(&block_align.to_le_bytes())?;
        f.write_all(&BITS_PER_SAMPLE.to_le_bytes())?;
        f.write_all(b"data")?;
        f.write_all(&data_len.to_le_bytes())?;
        f.write_all(pcm)?;
        Ok(())
    }

    fn inject_unicode(text: &str) {
        let mut inputs: Vec<INPUT> = Vec::with_capacity(text.encode_utf16().count() * 2);
        for unit in text.encode_utf16() {
            inputs.push(INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: 0,
                        wScan: unit,
                        dwFlags: KEYEVENTF_UNICODE,
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            });
            inputs.push(INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: 0,
                        wScan: unit,
                        dwFlags: KEYEVENTF_UNICODE | KEYEVENTF_KEYUP,
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            });
        }
        if !inputs.is_empty() {
            unsafe {
                SendInput(
                    inputs.len() as u32,
                    inputs.as_ptr(),
                    size_of::<INPUT>() as i32,
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_sanitize_asr_output_strips_tags() {
        assert_eq!(
            sanitize_asr_output("<|zh|><|NEUTRAL|><|Speech|><|withitn|>今天天气真好"),
            "今天天气真好"
        );
        assert_eq!(
            sanitize_asr_output("  <|zh|>你好，世界。 "),
            "你好，世界。"
        );
    }

    #[test]
    fn test_sanitize_asr_output_collapses_lines_and_space() {
        assert_eq!(
            sanitize_asr_output("第一行\n第二 行\n\n第三行"),
            "第一行第二行第三行"
        );
    }

    #[test]
    fn test_sanitize_asr_output_empty_and_plain() {
        assert_eq!(sanitize_asr_output(""), "");
        assert_eq!(sanitize_asr_output("普通文本123"), "普通文本123");
    }
}
