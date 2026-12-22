use super::osk;
use crate::service::Service;
use crate::settings::{DeviceMode, ModelTier, Settings};
use std::path::Path;
use std::process::Command;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::{Arc, OnceLock};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    CreateBitmap, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT,
};
use windows_sys::Win32::UI::Shell::{
    ShellExecuteW, Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE,
    NOTIFYICONDATAW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const CLASS: &str = "QingyuIMETrayClass";
const WM_TRAYICON: u32 = WM_APP + 1;
const WM_SHOW_OSK: u32 = WM_APP + 2;
const WM_OPEN_SETTINGS: u32 = WM_APP + 3;
const HOTKEY_VOICE: i32 = 702;
const HOTKEY_OSK: i32 = 703;

const CMD_SETTINGS: usize = 400;
const CMD_OSK: usize = 500;
const CMD_VOICE: usize = 501;
const CMD_REDEPLOY: usize = 600;
const CMD_OPEN_LOGS: usize = 601;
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
static HTTP_PORT: AtomicU16 = AtomicU16::new(crate::http::DEFAULT_PORT);

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

pub fn ask_running_instance_to_show_osk() {
    if !post_to_running_instance(WM_SHOW_OSK) {
        eprintln!("无法通知轻语后台打开屏幕键盘");
    }
}

pub fn ask_running_instance_to_open_settings(port: u16) {
    if !post_to_running_instance(WM_OPEN_SETTINGS) {
        // 以管理员身份安装后，普通开始菜单快捷方式无法向提权后台发消息。
        open_settings_on_port(port, "");
    }
}

fn post_to_running_instance(message: u32) -> bool {
    unsafe {
        let hwnd = FindWindowW(wide(CLASS).as_ptr(), null());
        !hwnd.is_null() && PostMessageW(hwnd, message, 0, 0) != 0
    }
}

/// 用 GDI 生成 32x32 轻语专属青绿色圆角图标（带白色 Q 字形），避免系统默认白方块。
unsafe fn create_brand_icon() -> HICON {
    const SIZE: i32 = 32;
    let mut bmi: BITMAPINFO = std::mem::zeroed();
    bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
    bmi.bmiHeader.biWidth = SIZE;
    bmi.bmiHeader.biHeight = -SIZE; // top-down
    bmi.bmiHeader.biPlanes = 1;
    bmi.bmiHeader.biBitCount = 32;
    bmi.bmiHeader.biCompression = BI_RGB;

    let mut bits: *mut std::ffi::c_void = null_mut();
    let hdc = CreateCompatibleDC(null_mut());
    let hbmp = CreateDIBSection(hdc, &bmi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
    DeleteDC(hdc);
    if hbmp.is_null() || bits.is_null() {
        return LoadIconW(null_mut(), IDI_APPLICATION);
    }

    let pixels = std::slice::from_raw_parts_mut(bits as *mut u32, (SIZE * SIZE) as usize);
    for y in 0..SIZE {
        for x in 0..SIZE {
            // 圆角矩形遮罩 (r = 7)
            let dx = if x < 7 { 7 - x } else if x >= SIZE - 7 { x - (SIZE - 8) } else { 0 };
            let dy = if y < 7 { 7 - y } else if y >= SIZE - 7 { y - (SIZE - 8) } else { 0 };
            let inside = dx * dx + dy * dy <= 49;
            if !inside {
                pixels[(y * SIZE + x) as usize] = 0x0000_0000;
                continue;
            }
            // 白色 "Q" 环形 + 右下角斜尾
            let fx = x as f32 - 15.5;
            let fy = y as f32 - 15.0;
            let dist = (fx * fx + fy * fy).sqrt();
            let ring = (5.4..=9.2).contains(&dist);
            let tail = x >= 16 && y >= 16 && (x - y).abs() <= 2 && x + y >= 34 && x + y <= 46;
            pixels[(y * SIZE + x) as usize] = if ring || tail {
                0xFFFF_FFFF // 纯白
            } else {
                0xFF0F_766E // 轻语主题青绿色 (#0F766E)
            };
        }
    }

    let hmask = CreateBitmap(SIZE, SIZE, 1, 1, null());
    let mut ii: ICONINFO = std::mem::zeroed();
    ii.fIcon = 1;
    ii.hbmMask = hmask;
    ii.hbmColor = hbmp;
    let icon = CreateIconIndirect(&ii);
    DeleteObject(hmask);
    DeleteObject(hbmp);
    if icon.is_null() {
        LoadIconW(null_mut(), IDI_APPLICATION)
    } else {
        icon
    }
}

fn find_browser() -> Option<&'static str> {
    let candidates = [
        r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
        r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
        r"C:\Program Files\Google\Chrome\Application\chrome.exe",
        r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe",
    ];
    candidates.into_iter().find(|p| Path::new(p).is_file())
}

pub fn open_settings(fragment: &str) {
    open_settings_on_port(HTTP_PORT.load(Ordering::Relaxed), fragment);
}

fn open_settings_on_port(port: u16, fragment: &str) {
    let url = if fragment.is_empty() {
        format!("http://127.0.0.1:{port}/settings")
    } else {
        format!("http://127.0.0.1:{port}/settings#{fragment}")
    };
    if let Some(browser) = find_browser() {
        let app_arg = format!("--app={url}");
        if Command::new(browser).arg(&app_arg).spawn().is_ok() {
            return;
        }
    }
    unsafe {
        ShellExecuteW(null_mut(), wide("open").as_ptr(), wide(&url).as_ptr(), null(), null(), SW_SHOWNORMAL);
    }
}

pub fn open_dir(dir: &Path) {
    let _ = Command::new("explorer.exe").arg(dir).spawn();
}

pub fn redeploy_weasel() -> Result<(), String> {
    let roots = [
        r"C:\Program Files\Rime\weasel-0.18.0",
        r"C:\Program Files (x86)\Rime\weasel-0.18.0",
    ];
    let deployer = roots
        .into_iter()
        .map(|r| Path::new(r).join("WeaselDeployer.exe"))
        .find(|p| p.is_file())
        .or_else(|| {
            // 回退到 PATH 或常见目录扫描
            let base = Path::new(r"C:\Program Files (x86)\Rime");
            std::fs::read_dir(base).ok().and_then(|rd| {
                rd.flatten()
                    .map(|e| e.path().join("WeaselDeployer.exe"))
                    .find(|p| p.is_file())
            })
        })
        .ok_or_else(|| "未找到 WeaselDeployer.exe，请确认已安装小狼毫".to_string())?;
    Command::new(deployer)
        .arg("/deploy")
        .spawn()
        .map_err(|e| format!("启动失败：{e}"))?;
    Ok(())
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

    item(CMD_SETTINGS, "打开轻语设置...", false);
    SetMenuDefaultItem(menu, CMD_SETTINGS as u32, 0);
    separator();

    item(CMD_OSK, "屏幕键盘\tCtrl+Alt+K", osk::is_visible());
    if service.voice.available() {
        item(CMD_VOICE, "语音输入\tCtrl+Alt+V", service.voice.state() != "idle");
    } else {
        item(CMD_VOICE, "离线语音输入（未下载模型 - 去设置下载）", false);
    }
    separator();
    TIERS.iter().for_each(|(id, t, s)| item(*id, s, *t == tier));
    separator();
    DEVICES.iter().for_each(|(id, d, s)| item(*id, s, *d == device));
    separator();
    IDLES.iter().for_each(|(id, n, s)| item(*id, s, *n == idle_unload_secs));
    separator();
    item(CMD_REDEPLOY, "重新部署小狼毫（Weasel）", false);
    item(CMD_OPEN_LOGS, "打开日志目录", false);
    item(CMD_EXIT, "退出轻语后台", false);

    let mut pt = POINT { x: 0, y: 0 };
    GetCursorPos(&mut pt);
    SetForegroundWindow(hwnd);
    TrackPopupMenu(menu, TPM_LEFTALIGN | TPM_BOTTOMALIGN, pt.x, pt.y, 0, hwnd, null());
    DestroyMenu(menu);
}

fn on_command(hwnd: HWND, cmd: usize, service: &Service) {
    match cmd {
        CMD_SETTINGS => open_settings(""),
        CMD_OSK => osk::toggle(),
        CMD_VOICE => {
            if service.voice.available() {
                let _ = service.voice.toggle();
            } else {
                open_settings("voice-section");
            }
        }
        CMD_REDEPLOY => {
            if let Err(e) = redeploy_weasel() {
                crate::log!("[tray] 重新部署小狼毫失败: {e}");
            }
        }
        CMD_OPEN_LOGS => open_dir(&service.home().join("logs")),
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
        WM_OPEN_SETTINGS => open_settings(""),
        WM_HOTKEY if wparam == HOTKEY_VOICE as usize => {
            let _ = service.voice.toggle();
        }
        WM_HOTKEY if wparam == HOTKEY_OSK as usize => osk::toggle(),
        WM_TRAYICON if matches!(lparam as u32, WM_LBUTTONUP | WM_LBUTTONDBLCLK) => open_settings(""),
        WM_TRAYICON if lparam as u32 == WM_RBUTTONUP => show_menu(hwnd, service),
        WM_COMMAND => on_command(hwnd, wparam & 0xFFFF, service),
        WM_DESTROY => PostQuitMessage(0),
        _ => return DefWindowProcW(hwnd, msg, wparam, lparam),
    }
    0
}

/// 在主线程跑消息循环，直到用户从托盘退出或系统注销。
pub fn run(service: Arc<Service>, show_osk: bool, launch_settings: bool, port: u16) {
    HTTP_PORT.store(port, Ordering::Relaxed);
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
        let icon = create_brand_icon();
        let class = wide(CLASS);
        let mut wc: WNDCLASSW = std::mem::zeroed();
        wc.lpfnWndProc = Some(wnd_proc);
        wc.hInstance = hinst;
        wc.hIcon = icon;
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
            DestroyIcon(icon);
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
        nid.hIcon = icon;
        let tip = wide("轻语输入法（点击打开设置）");
        let n = tip.len().min(nid.szTip.len() - 1);
        nid.szTip[..n].copy_from_slice(&tip[..n]);
        Shell_NotifyIconW(NIM_ADD, &nid);

        if show_osk {
            osk::show();
        }
        if launch_settings {
            open_settings("");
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
        DestroyIcon(icon);
    }
}
