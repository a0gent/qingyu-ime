//! Windows：waveIn 录音，SendInput 上屏。

use super::{Cue, Endpointer, SAMPLE_RATE};
use std::mem::{size_of, zeroed};
use std::ptr::{addr_of, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use windows_sys::Win32::Media::Audio::{
    waveInAddBuffer, waveInClose, waveInOpen, waveInPrepareHeader, waveInReset, waveInStart, waveInUnprepareHeader,
    PlaySoundW, CALLBACK_NULL, HWAVEIN, SND_ALIAS, SND_ASYNC, SND_NODEFAULT, WAVEFORMATEX, WAVEHDR, WAVE_FORMAT_PCM,
    WAVE_MAPPER, WHDR_DONE,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE,
};

const CHUNK: usize = SAMPLE_RATE as usize / 10; // 100 ms
const HDR: u32 = size_of::<WAVEHDR>() as u32;

/// 用轮询 WHDR_DONE 代替回调：在 waveIn 回调里再调 waveIn 函数是文档明确禁止的，可能死锁。
pub fn record(stop: &AtomicBool, end: &mut Endpointer) -> Result<Vec<i16>, String> {
    let format = WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_PCM as u16,
        nChannels: 1,
        nSamplesPerSec: SAMPLE_RATE,
        nAvgBytesPerSec: SAMPLE_RATE * 2,
        nBlockAlign: 2,
        wBitsPerSample: 16,
        cbSize: 0,
    };
    let mut dev: HWAVEIN = null_mut();
    let rc = unsafe { waveInOpen(&mut dev, WAVE_MAPPER, &format, 0, 0, CALLBACK_NULL) };
    if rc != 0 {
        return Err(format!("打开麦克风失败 ({rc})"));
    }
    let mut data = vec![[0i16; CHUNK]; 6];
    let mut headers: Vec<WAVEHDR> = data
        .iter_mut()
        .map(|buf| {
            let mut h: WAVEHDR = unsafe { zeroed() };
            h.lpData = buf.as_mut_ptr() as *mut u8;
            h.dwBufferLength = (CHUNK * 2) as u32;
            h
        })
        .collect();

    let mut all: Vec<i16> = Vec::new();
    let mut result = Ok(());
    unsafe {
        for h in headers.iter_mut() {
            if waveInPrepareHeader(dev, h, HDR) != 0 || waveInAddBuffer(dev, h, HDR) != 0 {
                result = Err("准备录音缓冲失败".to_string());
            }
        }
        if result.is_ok() && waveInStart(dev) != 0 {
            result = Err("开始录音失败".to_string());
        }
        let mut next = 0;
        let mut ticks = 0;
        while result.is_ok() {
            std::thread::sleep(Duration::from_millis(20));
            ticks += 1;
            let mut done = false;
            // 缓冲按提交顺序完成，依次取走即可保证声音不乱序。
            // WAVEHDR 是 1 字节对齐的 packed 结构，不能直接取字段引用。
            while addr_of!(headers[next].dwFlags).read_unaligned() & WHDR_DONE != 0 {
                let n = headers[next].dwBytesRecorded as usize / 2;
                let chunk = std::slice::from_raw_parts(headers[next].lpData as *const i16, n);
                all.extend_from_slice(chunk);
                done |= end.push(chunk);
                if waveInAddBuffer(dev, &mut headers[next], HDR) != 0 {
                    done = true;
                    break;
                }
                next = (next + 1) % headers.len();
            }
            if done || ticks > 65_000 / 20 || stop.load(Ordering::SeqCst) || crate::process::quitting() {
                break;
            }
        }
        waveInReset(dev); // 归还全部缓冲，之后才能安全释放
        for h in headers.iter_mut() {
            waveInUnprepareHeader(dev, h, HDR);
        }
        waveInClose(dev);
    }
    result.map(|()| all)
}

pub fn inject(text: &str) -> Result<(), String> {
    let key = |unit: u16, flags: u32| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT { wVk: 0, wScan: unit, dwFlags: KEYEVENTF_UNICODE | flags, time: 0, dwExtraInfo: 0 },
        },
    };
    let inputs: Vec<INPUT> = text.encode_utf16().flat_map(|u| [key(u, 0), key(u, KEYEVENTF_KEYUP)]).collect();
    let sent = unsafe { SendInput(inputs.len() as u32, inputs.as_ptr(), size_of::<INPUT>() as i32) };
    if sent as usize == inputs.len() {
        Ok(())
    } else {
        Err("上屏被系统拦截（目标窗口可能以管理员身份运行）".into())
    }
}

pub fn cue(cue: Cue) {
    let alias = match cue {
        Cue::Start | Cue::Done => "SystemAsterisk",
        Cue::Failed => "SystemHand",
    };
    let name: Vec<u16> = alias.encode_utf16().chain([0]).collect();
    unsafe { PlaySoundW(name.as_ptr(), null_mut(), SND_ALIAS | SND_ASYNC | SND_NODEFAULT) };
}
