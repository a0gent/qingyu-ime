use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{Arc, Mutex};

use crate::llm_manager::{DeviceMode, ModelTier, SharedLlm};

#[cfg(windows)]
const TRAY_CLASS_NAME: &str = "QingyuIMETrayClass";

#[cfg(windows)]
const WM_SHOW_OSK: u32 = windows_sys::Win32::UI::WindowsAndMessaging::WM_APP + 2;
#[cfg(windows)]
const WM_FOCUS_STATE: u32 = windows_sys::Win32::UI::WindowsAndMessaging::WM_APP + 3;

#[cfg(windows)]
const FOCUS_LOSS_TIMER: usize = 701;
#[cfg(windows)]
const HOTKEY_VOICE: usize = 702;
#[cfg(windows)]
const HOTKEY_OSK: usize = 703;

#[cfg(windows)]
static GLOBAL_HWND: AtomicIsize = AtomicIsize::new(0);
#[cfg(windows)]
static FOCUS_STATE: Mutex<(bool, [i32; 4])> = Mutex::new((false, [0; 4]));

#[cfg(windows)]
pub fn notify_existing_show_osk() -> bool {
    use std::ptr::null;
    use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowW, PostMessageW};

    let cls: Vec<u16> = TRAY_CLASS_NAME
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        let hwnd = FindWindowW(cls.as_ptr(), null());
        if !hwnd.is_null() {
            PostMessageW(hwnd, WM_SHOW_OSK, 0, 0);
            return true;
        }
    }
    false
}

#[cfg(not(windows))]
pub fn notify_existing_show_osk() -> bool {
    false
}

#[cfg(windows)]
pub fn notify_focus_state(focused: bool, caret: (i32, i32, i32, i32)) {
    use std::ptr::null_mut;
    use windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW;

    *FOCUS_STATE.lock().unwrap() = (focused, [caret.0, caret.1, caret.2, caret.3]);
    let hwnd = GLOBAL_HWND.load(Ordering::SeqCst);
    if hwnd != 0 {
        unsafe {
            PostMessageW(hwnd as *mut core::ffi::c_void, WM_FOCUS_STATE, focused as usize, 0);
        }
    }
}

#[cfg(not(windows))]
pub fn notify_focus_state(_focused: bool, _caret: (i32, i32, i32, i32)) {}

#[cfg(windows)]
pub fn run_tray_loop(llm: SharedLlm, running: Arc<AtomicBool>, show_osk_on_start: bool) {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        RegisterHotKey, UnregisterHotKey, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT,
    };
    use windows_sys::Win32::UI::Shell::{
        Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
        DispatchMessageW, GetCursorPos, GetMessageW, KillTimer, LoadIconW, PostQuitMessage,
        RegisterClassW, SetForegroundWindow, SetTimer, TrackPopupMenu, TranslateMessage,
        IDI_APPLICATION, MF_CHECKED, MF_SEPARATOR, MF_STRING, MSG, TPM_BOTTOMALIGN, TPM_LEFTALIGN,
        WM_APP, WM_COMMAND, WM_DESTROY, WM_HOTKEY, WM_LBUTTONUP, WM_RBUTTONUP, WM_TIMER,
        WNDCLASSW,
    };

    const WM_TRAYICON: u32 = WM_APP + 1;
    const CMD_TOGGLE_OSK: usize = 500;
    const CMD_TOUCHBAR: usize = 501;
    const CMD_OSK_FOLLOW: usize = 502;
    const CMD_MODEL_LIGHT: usize = 1001;
    const CMD_MODEL_SMART: usize = 1002;
    const CMD_MODEL_OFF: usize = 1003;
    const CMD_DEV_VULKAN: usize = 2001;
    const CMD_DEV_CPU: usize = 2002;
    const CMD_IDLE_3M: usize = 3001;
    const CMD_IDLE_5M: usize = 3002;
    const CMD_IDLE_NEVER: usize = 3003;
    const CMD_EXIT: usize = 9001;

    static mut GLOBAL_LLM: Option<SharedLlm> = None;
    static mut GLOBAL_RUNNING: Option<Arc<AtomicBool>> = None;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    unsafe extern "system" fn wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_SHOW_OSK => {
                crate::osk::show();
                0
            }
            WM_FOCUS_STATE => {
                let (focused, caret) = *FOCUS_STATE.lock().unwrap();
                let caret = (caret[0], caret[1], caret[2], caret[3]);
                if focused {
                    KillTimer(hwnd, FOCUS_LOSS_TIMER);
                    crate::touchbar::on_focus(true, caret);
                    crate::osk::on_focus(true);
                } else {
                    SetTimer(hwnd, FOCUS_LOSS_TIMER, 250, None);
                }
                0
            }
            WM_TIMER => {
                if wparam == FOCUS_LOSS_TIMER {
                    KillTimer(hwnd, FOCUS_LOSS_TIMER);
                    let (_, caret) = *FOCUS_STATE.lock().unwrap();
                    let caret = (caret[0], caret[1], caret[2], caret[3]);
                    crate::touchbar::on_focus(false, caret);
                    crate::osk::on_focus(false);
                }
                0
            }
            WM_HOTKEY => match wparam {
                HOTKEY_VOICE => {
                    crate::voice::toggle();
                    0
                }
                HOTKEY_OSK => {
                    crate::osk::toggle();
                    0
                }
                _ => 0,
            },
            WM_TRAYICON => {
                let ev = lparam as u32;
                if ev == WM_LBUTTONUP {
                    crate::osk::toggle();
                } else if ev == WM_RBUTTONUP {
                    let hmenu = CreatePopupMenu();
                    let (tier, dev, idle) = if let Some(ref llm_arc) = GLOBAL_LLM {
                        let g = llm_arc.lock().unwrap();
                        (g.tier(), g.device(), g.idle_unload_secs())
                    } else {
                        (ModelTier::Smart, DeviceMode::AutoVulkan, 300)
                    };

                    let f_osk = MF_STRING
                        | if crate::osk::is_visible() {
                            MF_CHECKED
                        } else {
                            0
                        };
                    let f_tb = MF_STRING
                        | if crate::touchbar::is_enabled() {
                            MF_CHECKED
                        } else {
                            0
                        };
                    let f_follow = MF_STRING
                        | if crate::osk::is_focus_follow() {
                            MF_CHECKED
                        } else {
                            0
                        };

                    let f_light = MF_STRING | if tier == ModelTier::Light { MF_CHECKED } else { 0 };
                    let f_smart = MF_STRING | if tier == ModelTier::Smart { MF_CHECKED } else { 0 };
                    let f_off = MF_STRING | if tier == ModelTier::Off { MF_CHECKED } else { 0 };

                    let f_vk = MF_STRING | if dev == DeviceMode::AutoVulkan { MF_CHECKED } else { 0 };
                    let f_cpu = MF_STRING | if dev == DeviceMode::CpuOnly { MF_CHECKED } else { 0 };

                    let f_i3 = MF_STRING | if idle == 180 { MF_CHECKED } else { 0 };
                    let f_i5 = MF_STRING | if idle == 300 { MF_CHECKED } else { 0 };
                    let f_in = MF_STRING | if idle == 0 { MF_CHECKED } else { 0 };

                    AppendMenuW(hmenu, f_osk, CMD_TOGGLE_OSK, wide("屏幕键盘（触屏 / 鼠标）").as_ptr());
                    AppendMenuW(hmenu, f_follow, CMD_OSK_FOLLOW, wide("屏幕键盘仅在输入框显示（跟随焦点）").as_ptr());
                    AppendMenuW(hmenu, f_tb, CMD_TOUCHBAR, wide("悬浮触控按钮（进输入框显示）").as_ptr());
                    AppendMenuW(hmenu, MF_SEPARATOR, 0, null());
                    AppendMenuW(hmenu, MF_STRING, 0, wide("快捷键：Ctrl+Alt+V 语音 / Ctrl+Alt+K 键盘").as_ptr());
                    AppendMenuW(hmenu, MF_SEPARATOR, 0, null());
                    AppendMenuW(hmenu, f_light, CMD_MODEL_LIGHT, wide("模型：轻量极速 (LFM2-350M)").as_ptr());
                    AppendMenuW(hmenu, f_smart, CMD_MODEL_SMART, wide("模型：主力聪明 (Qwen3-0.6B)").as_ptr());
                    AppendMenuW(hmenu, f_off, CMD_MODEL_OFF, wide("模型：关闭 AI (纯快轨)").as_ptr());
                    AppendMenuW(hmenu, MF_SEPARATOR, 0, null());
                    AppendMenuW(hmenu, f_vk, CMD_DEV_VULKAN, wide("算力：自动 Vulkan 显卡优先").as_ptr());
                    AppendMenuW(hmenu, f_cpu, CMD_DEV_CPU, wide("算力：纯 CPU 模式").as_ptr());
                    AppendMenuW(hmenu, MF_SEPARATOR, 0, null());
                    AppendMenuW(hmenu, f_i3, CMD_IDLE_3M, wide("闲置卸载：3 分钟").as_ptr());
                    AppendMenuW(hmenu, f_i5, CMD_IDLE_5M, wide("闲置卸载：5 分钟").as_ptr());
                    AppendMenuW(hmenu, f_in, CMD_IDLE_NEVER, wide("闲置卸载：常驻不卸载").as_ptr());
                    AppendMenuW(hmenu, MF_SEPARATOR, 0, null());
                    AppendMenuW(hmenu, MF_STRING, CMD_EXIT, wide("退出轻语输入法后台").as_ptr());

                    let mut pt = POINT { x: 0, y: 0 };
                    GetCursorPos(&mut pt);
                    SetForegroundWindow(hwnd);
                    TrackPopupMenu(hmenu, TPM_LEFTALIGN | TPM_BOTTOMALIGN, pt.x, pt.y, 0, hwnd, null());
                    DestroyMenu(hmenu);
                }
                0
            }
            WM_COMMAND => {
                let cmd = wparam & 0xFFFF;
                if cmd == CMD_TOGGLE_OSK {
                    crate::osk::toggle();
                    return 0;
                }
                if cmd == CMD_TOUCHBAR {
                    crate::touchbar::toggle_enabled();
                    return 0;
                }
                if cmd == CMD_OSK_FOLLOW {
                    crate::osk::toggle_focus_follow();
                    return 0;
                }
                if let Some(ref llm_arc) = GLOBAL_LLM {
                    let mut g = llm_arc.lock().unwrap();
                    match cmd {
                        CMD_MODEL_LIGHT => g.set_tier(ModelTier::Light),
                        CMD_MODEL_SMART => g.set_tier(ModelTier::Smart),
                        CMD_MODEL_OFF => g.set_tier(ModelTier::Off),
                        CMD_DEV_VULKAN => g.set_device(DeviceMode::AutoVulkan),
                        CMD_DEV_CPU => g.set_device(DeviceMode::CpuOnly),
                        CMD_IDLE_3M => g.set_idle_unload_secs(180),
                        CMD_IDLE_5M => g.set_idle_unload_secs(300),
                        CMD_IDLE_NEVER => g.set_idle_unload_secs(0),
                        CMD_EXIT => {
                            crate::touchbar::destroy();
                            crate::osk::destroy();
                            g.stop();
                            if let Some(ref r) = GLOBAL_RUNNING {
                                r.store(false, Ordering::SeqCst);
                            }
                            DestroyWindow(hwnd);
                        }
                        _ => {}
                    }
                }
                0
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    unsafe {
        GLOBAL_LLM = Some(llm);
        GLOBAL_RUNNING = Some(running.clone());

        let hinst = GetModuleHandleW(null());
        let cls = wide(TRAY_CLASS_NAME);
        let wc = WNDCLASSW {
            style: 0,
            lpfnWndProc: Some(wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinst,
            hIcon: LoadIconW(null_mut(), IDI_APPLICATION),
            hCursor: null_mut(),
            hbrBackground: null_mut(),
            lpszMenuName: null(),
            lpszClassName: cls.as_ptr(),
        };
        RegisterClassW(&wc);

        let hwnd = CreateWindowExW(
            0,
            cls.as_ptr(),
            wide("QingyuIME").as_ptr(),
            0,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            hinst,
            null(),
        );
        GLOBAL_HWND.store(hwnd as isize, Ordering::SeqCst);

        RegisterHotKey(hwnd, HOTKEY_VOICE as i32, MOD_CONTROL | MOD_ALT | MOD_NOREPEAT, 0x56);
        RegisterHotKey(hwnd, HOTKEY_OSK as i32, MOD_CONTROL | MOD_ALT | MOD_NOREPEAT, 0x4B);

        let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
        nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = hwnd;
        nid.uID = 1;
        nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        nid.uCallbackMessage = WM_TRAYICON;
        nid.hIcon = LoadIconW(null_mut(), IDI_APPLICATION);
        let tip = wide("轻语输入法 QingyuIME (左键屏幕键盘 / 右键设置)");
        let copy_len = tip.len().min(nid.szTip.len() - 1);
        nid.szTip[..copy_len].copy_from_slice(&tip[..copy_len]);
        Shell_NotifyIconW(NIM_ADD, &nid);

        if show_osk_on_start {
            crate::osk::show();
        }

        let mut msg: MSG = std::mem::zeroed();
        while running.load(Ordering::SeqCst) && GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        UnregisterHotKey(hwnd, HOTKEY_VOICE as i32);
        UnregisterHotKey(hwnd, HOTKEY_OSK as i32);
        crate::touchbar::destroy();
        crate::osk::destroy();
        Shell_NotifyIconW(NIM_DELETE, &nid);
        GLOBAL_HWND.store(0, Ordering::SeqCst);
    }
}

#[cfg(not(windows))]
pub fn run_tray_loop(_llm: SharedLlm, running: Arc<AtomicBool>, _show_osk_on_start: bool) {
    while running.load(Ordering::SeqCst) {
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
}
