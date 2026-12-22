use super::osk;
use crate::service::Service;
use crate::settings::{DeviceMode, ModelTier, Settings};
use std::ptr::{null, null_mut};
use std::sync::{Arc, OnceLock};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT,
};
use windows_sys::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const CLASS: &str = "QingyuIMETrayClass";
const WM_SHOW_OSK: u32 = WM_APP + 2;
const WM_TRAYICON: u32 = WM_APP + 1;
const HOTKEY_VOICE: i32 = 702;
const HOTKEY_OSK: i32 = 703;

const CMD_OSK: usize = 500;
const CMD_VOICE: usize = 501;
const CMD_EXIT: usize = 9001;
const TIERS: [(usize, ModelTier, &str); 3] = [
    (1001, ModelTier::Light, "模型：轻量极速 (LFM2-350M)"),
    (1002, ModelTier::Smart, "模型：主力聪明 (Qwen3-0.6B)"),
    (1003, ModelTier::Off, "模型：关闭 AI（纯雾凇拼音）"),
];
const DEVICES: [(usize, DeviceMode, &str); 2] = [
    (2001, DeviceMode::Auto, "算力：显卡优先，失败自动用 CPU"),
    (2002, DeviceMode::Cpu, "算力：仅 CPU"),
];
const IDLES: [(usize, u64, &str); 3] = [
    (3001, 180, "闲置卸载：3 分钟"),
    (3002, 300, "闲置卸载：5 分钟"),
    (3003, 0, "闲置卸载：常驻不卸载"),
];

static SERVICE: OnceLock<Arc<Service>> = OnceLock::new();

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

pub fn ask_running_instance_to_show_osk() {
    unsafe {
        let hwnd = FindWindowW(wide(CLASS).as_ptr(), null());
        if !hwnd.is_null() {
            PostMessageW(hwnd, WM_SHOW_OSK, 0, 0);
        }
    }
}

unsafe fn show_menu(hwnd: HWND, service: &Service) {
    let Settings { tier, device, idle_unload_secs } = service.llm.settings();
    let menu = CreatePopupMenu();
    let item = |id: usize, text: &str, checked: bool| {
        AppendMenuW(menu, MF_STRING | if checked { MF_CHECKED } else { 0 }, id, wide(text).as_ptr());
    };
    let separator = || {
        AppendMenuW(menu, MF_SEPARATOR, 0, null());
    };
    item(CMD_OSK, "屏幕键盘\tCtrl+Alt+K", osk::is_visible());
    if service.voice.available() {
        item(CMD_VOICE, "语音输入\tCtrl+Alt+V", service.voice.state() != "idle");
    }
    separator();
    TIERS.iter().for_each(|(id, t, s)| item(*id, s, *t == tier));
    separator();
    DEVICES.iter().for_each(|(id, d, s)| item(*id, s, *d == device));
    separator();
    IDLES.iter().for_each(|(id, n, s)| item(*id, s, *n == idle_unload_secs));
    separator();
    item(CMD_EXIT, "退出轻语后台", false);

    let mut pt = POINT { x: 0, y: 0 };
    GetCursorPos(&mut pt);
    SetForegroundWindow(hwnd);
    TrackPopupMenu(menu, TPM_LEFTALIGN | TPM_BOTTOMALIGN, pt.x, pt.y, 0, hwnd, null());
    DestroyMenu(menu);
}

fn on_command(hwnd: HWND, cmd: usize, service: &Service) {
    match cmd {
        CMD_OSK => osk::toggle(),
        CMD_VOICE => {
            let _ = service.voice.toggle();
        }
        CMD_EXIT => unsafe {
            DestroyWindow(hwnd);
        },
        _ => {
            service.llm.update_settings(|s| {
                if let Some((_, t, _)) = TIERS.iter().find(|x| x.0 == cmd) {
                    s.tier = *t;
                }
                if let Some((_, d, _)) = DEVICES.iter().find(|x| x.0 == cmd) {
                    s.device = *d;
                }
                if let Some((_, n, _)) = IDLES.iter().find(|x| x.0 == cmd) {
                    s.idle_unload_secs = *n;
                }
            });
            service.clear_cache();
        }
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let Some(service) = SERVICE.get() else {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    };
    match msg {
        WM_SHOW_OSK => osk::show(),
        WM_HOTKEY if wparam == HOTKEY_VOICE as usize => {
            let _ = service.voice.toggle();
        }
        WM_HOTKEY if wparam == HOTKEY_OSK as usize => osk::toggle(),
        WM_TRAYICON if lparam as u32 == WM_LBUTTONUP => osk::toggle(),
        WM_TRAYICON if lparam as u32 == WM_RBUTTONUP => show_menu(hwnd, service),
        WM_COMMAND => on_command(hwnd, wparam & 0xFFFF, service),
        WM_DESTROY => PostQuitMessage(0),
        _ => return DefWindowProcW(hwnd, msg, wparam, lparam),
    }
    0
}

/// 在主线程跑消息循环，直到用户从托盘退出或系统注销。
pub fn run(service: Arc<Service>, show_osk: bool) {
    let has_voice = service.voice.available();
    osk::set_voice_handler({
        let service = service.clone();
        move || {
            let _ = service.voice.toggle();
        }
    });
    let _ = SERVICE.set(service);
    unsafe {
        let hinst = GetModuleHandleW(null());
        let class = wide(CLASS);
        let mut wc: WNDCLASSW = std::mem::zeroed();
        wc.lpfnWndProc = Some(wnd_proc);
        wc.hInstance = hinst;
        wc.hIcon = LoadIconW(null_mut(), IDI_APPLICATION);
        wc.lpszClassName = class.as_ptr();
        RegisterClassW(&wc);
        let hwnd = CreateWindowExW(
            0,
            class.as_ptr(),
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
        if hwnd.is_null() {
            crate::log!("[tray] 创建窗口失败");
            return;
        }
        let mods = MOD_CONTROL | MOD_ALT | MOD_NOREPEAT;
        if has_voice {
            RegisterHotKey(hwnd, HOTKEY_VOICE, mods, u32::from(b'V'));
        }
        RegisterHotKey(hwnd, HOTKEY_OSK, mods, u32::from(b'K'));

        let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
        nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = hwnd;
        nid.uID = 1;
        nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        nid.uCallbackMessage = WM_TRAYICON;
        nid.hIcon = LoadIconW(null_mut(), IDI_APPLICATION);
        let tip = wide("轻语输入法（左键屏幕键盘 / 右键设置）");
        let n = tip.len().min(nid.szTip.len() - 1);
        nid.szTip[..n].copy_from_slice(&tip[..n]);
        Shell_NotifyIconW(NIM_ADD, &nid);

        if show_osk {
            osk::show();
        }
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        UnregisterHotKey(hwnd, HOTKEY_VOICE);
        UnregisterHotKey(hwnd, HOTKEY_OSK);
        osk::destroy();
        Shell_NotifyIconW(NIM_DELETE, &nid);
    }
}
