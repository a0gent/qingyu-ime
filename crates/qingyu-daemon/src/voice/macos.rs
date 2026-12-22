//! macOS：AudioQueue 录音，CGEvent 上屏。直接声明所需的几个系统 C 函数，不引入绑定库。

use super::{Cue, Endpointer, SAMPLE_RATE};
use std::ffi::c_void;
use std::process::{Command, Stdio};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Duration;

#[repr(C)]
struct StreamDescription {
    sample_rate: f64,
    format_id: u32,
    format_flags: u32,
    bytes_per_packet: u32,
    frames_per_packet: u32,
    bytes_per_frame: u32,
    channels_per_frame: u32,
    bits_per_channel: u32,
    reserved: u32,
}

#[repr(C)]
struct QueueBuffer {
    capacity: u32,
    data: *mut c_void,
    byte_size: u32,
    user_data: *mut c_void,
    packet_capacity: u32,
    packet_descriptions: *mut c_void,
    packet_count: u32,
}

type QueueRef = *mut c_void;
type InputCallback =
    extern "C" fn(*mut c_void, QueueRef, *mut QueueBuffer, *const c_void, u32, *const c_void);

#[link(name = "AudioToolbox", kind = "framework")]
extern "C" {
    fn AudioQueueNewInput(
        format: *const StreamDescription,
        callback: InputCallback,
        user_data: *mut c_void,
        run_loop: *mut c_void,
        run_loop_mode: *const c_void,
        flags: u32,
        queue: *mut QueueRef,
    ) -> i32;
    fn AudioQueueAllocateBuffer(queue: QueueRef, size: u32, buffer: *mut *mut QueueBuffer) -> i32;
    fn AudioQueueEnqueueBuffer(queue: QueueRef, buffer: *mut QueueBuffer, n: u32, descs: *const c_void) -> i32;
    fn AudioQueueStart(queue: QueueRef, at: *const c_void) -> i32;
    fn AudioQueueStop(queue: QueueRef, immediate: u8) -> i32;
    fn AudioQueueDispose(queue: QueueRef, immediate: u8) -> i32;
}

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn AXIsProcessTrusted() -> u8;
    fn CGEventCreateKeyboardEvent(source: *const c_void, keycode: u16, down: bool) -> *mut c_void;
    fn CGEventKeyboardSetUnicodeString(event: *mut c_void, len: usize, text: *const u16);
    fn CGEventSetFlags(event: *mut c_void, flags: u64);
    fn CGEventPost(tap: u32, event: *mut c_void);
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFRelease(obj: *const c_void);
}

const CHUNK_BYTES: u32 = SAMPLE_RATE / 10 * 2; // 100 ms

extern "C" fn on_audio(
    user: *mut c_void,
    queue: QueueRef,
    buffer: *mut QueueBuffer,
    _: *const c_void,
    _: u32,
    _: *const c_void,
) {
    // SAFETY: user 指向 record() 栈上的 Mutex，AudioQueueDispose(同步) 返回前它一直有效。
    unsafe {
        let pending = &*(user as *const Mutex<Vec<i16>>);
        let b = &*buffer;
        let samples = std::slice::from_raw_parts(b.data as *const i16, b.byte_size as usize / 2);
        if let Ok(mut v) = pending.lock() {
            v.extend_from_slice(samples);
        }
        AudioQueueEnqueueBuffer(queue, buffer, 0, null());
    }
}

pub fn record(stop: &AtomicBool, end: &mut Endpointer) -> Result<Vec<i16>, String> {
    let format = StreamDescription {
        sample_rate: f64::from(SAMPLE_RATE),
        format_id: u32::from_be_bytes(*b"lpcm"),
        format_flags: 0b1100, // 有符号整数 | 紧凑排列
        bytes_per_packet: 2,
        frames_per_packet: 1,
        bytes_per_frame: 2,
        channels_per_frame: 1,
        bits_per_channel: 16,
        reserved: 0,
    };
    let pending: Mutex<Vec<i16>> = Mutex::new(Vec::new());
    let mut queue: QueueRef = null_mut();
    let check = |code: i32, what: &str| match code {
        0 => Ok(()),
        e => Err(format!("{what} 失败 ({e})")),
    };
    let mut all = Vec::new();
    unsafe {
        let user = &pending as *const _ as *mut c_void;
        check(AudioQueueNewInput(&format, on_audio, user, null_mut(), null(), 0, &mut queue), "打开麦克风")?;
        let result = (|| {
            for _ in 0..4 {
                let mut buffer = null_mut();
                check(AudioQueueAllocateBuffer(queue, CHUNK_BYTES, &mut buffer), "分配录音缓冲")?;
                check(AudioQueueEnqueueBuffer(queue, buffer, 0, null()), "排入录音缓冲")?;
            }
            check(AudioQueueStart(queue, null()), "开始录音")?;
            // 没有数据回调时采样数不增长，另设一个墙钟上限防止永远录下去。
            for _ in 0..(65_000 / 20) {
                std::thread::sleep(Duration::from_millis(20));
                let chunk = std::mem::take(&mut *pending.lock().unwrap());
                all.extend_from_slice(&chunk);
                if end.push(&chunk) || stop.load(Ordering::SeqCst) || crate::process::quitting() {
                    break;
                }
            }
            Ok(())
        })();
        AudioQueueStop(queue, 1);
        AudioQueueDispose(queue, 1);
        result.map(|()| {
            all.append(&mut pending.lock().unwrap());
            all
        })
    }
}

/// 有「辅助功能」权限就直接打进输入框；没有则放进剪贴板并提示粘贴，不丢结果。
pub fn inject(text: &str) -> Result<(), String> {
    if unsafe { AXIsProcessTrusted() } == 0 {
        copy(text)?;
        notify("识别结果已复制，按 ⌘V 粘贴。在「隐私与安全性 → 辅助功能」允许 qingyu-daemon 后可直接上屏。");
        return Ok(());
    }
    match typing_chunks(text) {
        Some(chunks) => {
            for chunk in chunks {
                post_key(0, 0, &chunk);
                std::thread::sleep(Duration::from_millis(4));
            }
        }
        None => {
            copy(text)?;
            const KEY_V: u16 = 9;
            const COMMAND: u64 = 1 << 20;
            post_key(KEY_V, COMMAND, &[]);
        }
    }
    Ok(())
}

/// 每个键盘事件最多带 20 个 UTF-16 单元。鼠须管只看事件的第一个字符：
/// 若它是 ASCII 会被当成拼音吃掉，所以每段都必须以非 ASCII 开头；做不到就返回 None 改走粘贴。
fn typing_chunks(text: &str) -> Option<Vec<Vec<u16>>> {
    const MAX: usize = 20;
    let mut chunks: Vec<Vec<u16>> = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        if rest.starts_with(|c: char| c.is_ascii()) {
            return None;
        }
        let mut units = 0;
        let mut cut = rest.len();
        let mut last_safe = 0;
        for (i, c) in rest.char_indices() {
            if i > 0 && !c.is_ascii() {
                last_safe = i;
            }
            units += c.len_utf16();
            if units > MAX {
                cut = last_safe;
                break;
            }
        }
        if cut == 0 {
            return None;
        }
        chunks.push(rest[..cut].encode_utf16().collect());
        rest = &rest[cut..];
    }
    Some(chunks)
}

fn post_key(keycode: u16, flags: u64, text: &[u16]) {
    for down in [true, false] {
        unsafe {
            let event = CGEventCreateKeyboardEvent(null(), keycode, down);
            if event.is_null() {
                return;
            }
            CGEventSetFlags(event, flags);
            if !text.is_empty() {
                CGEventKeyboardSetUnicodeString(event, text.len(), text.as_ptr());
            }
            CGEventPost(0, event);
            CFRelease(event);
        }
    }
}

fn copy(text: &str) -> Result<(), String> {
    use std::io::Write;
    let run = || -> std::io::Result<()> {
        let mut child = Command::new("/usr/bin/pbcopy")
            .env("LC_CTYPE", "UTF-8") // launchd 环境没有 locale，不设会把中文复制成乱码
            .stdin(Stdio::piped())
            .spawn()?;
        child.stdin.take().unwrap().write_all(text.as_bytes())?;
        child.wait().map(|_| ())
    };
    run().map_err(|e| format!("写剪贴板失败: {e}"))
}

/// 只用于固定文案，不会把识别内容拼进脚本。
fn notify(message: &str) {
    detach(Command::new("/usr/bin/osascript").args([
        "-e",
        &format!("display notification \"{message}\" with title \"轻语输入法\""),
    ]));
}

pub fn cue(cue: Cue) {
    let sound = match cue {
        Cue::Start => "Tink",
        Cue::Done => "Pop",
        Cue::Failed => "Basso",
    };
    detach(Command::new("/usr/bin/afplay").arg(format!("/System/Library/Sounds/{sound}.aiff")));
}

fn detach(cmd: &mut Command) {
    if let Ok(mut child) = cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() {
        std::thread::spawn(move || child.wait());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn joined(text: &str) -> Option<Vec<String>> {
        typing_chunks(text).map(|v| v.iter().map(|c| String::from_utf16(c).unwrap()).collect())
    }

    #[test]
    fn chunks_never_start_with_ascii_and_lose_nothing() {
        for text in ["今天天气真好。", "我们用 Rust 重写了整个后台程序然后又测试了一遍 OK 没问题，明天发布吧", "你好😀世界"] {
            let chunks = joined(text).unwrap();
            assert_eq!(chunks.concat(), text);
            for c in &chunks {
                assert!(!c.starts_with(|c: char| c.is_ascii()));
                assert!(c.encode_utf16().count() <= 20);
            }
        }
    }

    #[test]
    fn ascii_led_text_falls_back_to_paste() {
        assert_eq!(joined("Rust 很好"), None);
        assert_eq!(joined("好 this is a very long english sentence"), None);
        assert_eq!(joined(""), Some(vec![]));
    }

    #[test]
    fn struct_layout_matches_system_headers() {
        assert_eq!(std::mem::size_of::<StreamDescription>(), 40);
        assert_eq!(std::mem::offset_of!(QueueBuffer, data), 8);
        assert_eq!(std::mem::offset_of!(QueueBuffer, byte_size), 16);
        assert_eq!(std::mem::size_of::<QueueBuffer>(), 56);
    }
}
