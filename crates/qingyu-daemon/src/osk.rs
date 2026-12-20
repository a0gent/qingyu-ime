//! Native Windows touch/mouse-friendly On-Screen Keyboard (OSK) for QingyuIME.
//!
//! Uses `WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_TOOLWINDOW` and `WM_MOUSEACTIVATE -> MA_NOACTIVATE`
//! so tapping keys never steals focus from the target application, and injects real keyboard events
//! via `SendInput` so keystrokes flow directly through `qingyu_tsf.dll` (pinyin, candidates, Tab ghost text).

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyboardLayer {
    Qwerty,
    Symbols,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyTone {
    Normal,
    Function,
    Accent,
    Danger,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyAction {
    /// Send a Win32 virtual key (A-Z, 0-9, VK_SPACE, VK_BACK, VK_TAB, etc.).
    /// If `respect_shift` is true and Shift is toggled on, wraps with VK_SHIFT.
    VirtualKey { vk: u16, respect_shift: bool },
    /// Send a Unicode character directly via KEYEVENTF_UNICODE (punctuation/symbols).
    Unicode(char),
    /// Toggle local Shift state (for uppercase English letters).
    ToggleShift,
    /// Toggle QWERTY <-> Symbols layer.
    ToggleSymbols,
    /// Send a standalone VK_SHIFT tap to toggle QingyuIME's Chinese/English mode.
    ToggleCnEn,
    /// Trigger offline voice input (SenseVoiceSmall).
    Voice,
    /// Hide the on-screen keyboard window.
    Close,
}

#[derive(Debug, Clone)]
pub struct KeySpec {
    pub label: String,
    pub weight: f32,
    pub tone: KeyTone,
    pub action: KeyAction,
}

#[derive(Debug, Clone)]
pub struct KeyRect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub spec: KeySpec,
}

impl KeyRect {
    pub fn contains(&self, px: i32, py: i32) -> bool {
        px >= self.x && px < self.x + self.w && py >= self.y && py < self.y + self.h
    }
}

pub const DEFAULT_OSK_WIDTH: i32 = 820;
pub const DEFAULT_OSK_HEIGHT: i32 = 340;
pub const MIN_OSK_WIDTH: i32 = 420;
pub const MIN_OSK_HEIGHT: i32 = 200;
pub const HEADER_HEIGHT: i32 = 36;
const RESIZE_MARGIN: i32 = 8;
const HEADER_BTN_W: i32 = 34;
const OUTER_PAD: i32 = 10;
const KEY_GAP: i32 = 6;

// Win32 Virtual-Key constants (platform-independent numeric values so tests run everywhere).
pub const VK_BACK_CODE: u16 = 0x08;
pub const VK_TAB_CODE: u16 = 0x09;
pub const VK_RETURN_CODE: u16 = 0x0D;
pub const VK_SHIFT_CODE: u16 = 0x10;
pub const VK_ESCAPE_CODE: u16 = 0x1B;
pub const VK_SPACE_CODE: u16 = 0x20;
pub const VK_LEFT_CODE: u16 = 0x25;
pub const VK_RIGHT_CODE: u16 = 0x27;
pub const VK_OEM_PLUS_CODE: u16 = 0xBB;
pub const VK_OEM_COMMA_CODE: u16 = 0xBC;
pub const VK_OEM_MINUS_CODE: u16 = 0xBD;
pub const VK_OEM_PERIOD_CODE: u16 = 0xBE;
pub const VK_OEM_7_CODE: u16 = 0xDE;

fn vk_key(label: &str, vk: u16, weight: f32, tone: KeyTone, respect_shift: bool) -> KeySpec {
    KeySpec {
        label: label.to_string(),
        weight,
        tone,
        action: KeyAction::VirtualKey { vk, respect_shift },
    }
}

fn letter_key(ch: char, shift: bool) -> KeySpec {
    let display = if shift {
        ch.to_ascii_uppercase()
    } else {
        ch.to_ascii_lowercase()
    };
    vk_key(
        &display.to_string(),
        ch.to_ascii_uppercase() as u16,
        1.0,
        KeyTone::Normal,
        true,
    )
}

fn uni_key(label: &str, ch: char, weight: f32, tone: KeyTone) -> KeySpec {
    KeySpec {
        label: label.to_string(),
        weight,
        tone,
        action: KeyAction::Unicode(ch),
    }
}

fn special_key(label: &str, weight: f32, tone: KeyTone, action: KeyAction) -> KeySpec {
    KeySpec {
        label: label.to_string(),
        weight,
        tone,
        action,
    }
}

pub fn build_rows(layer: KeyboardLayer, shift: bool) -> Vec<Vec<KeySpec>> {
    match layer {
        KeyboardLayer::Qwerty => vec![
            // Row 0: Candidate selection (1-5) + numbers (6-0) + candidate paging (-/+)
            vec![
                vk_key("1", b'1' as u16, 1.0, KeyTone::Function, false),
                vk_key("2", b'2' as u16, 1.0, KeyTone::Function, false),
                vk_key("3", b'3' as u16, 1.0, KeyTone::Function, false),
                vk_key("4", b'4' as u16, 1.0, KeyTone::Function, false),
                vk_key("5", b'5' as u16, 1.0, KeyTone::Function, false),
                vk_key("6", b'6' as u16, 1.0, KeyTone::Normal, false),
                vk_key("7", b'7' as u16, 1.0, KeyTone::Normal, false),
                vk_key("8", b'8' as u16, 1.0, KeyTone::Normal, false),
                vk_key("9", b'9' as u16, 1.0, KeyTone::Normal, false),
                vk_key("0", b'0' as u16, 1.0, KeyTone::Normal, false),
                vk_key("上页", VK_OEM_MINUS_CODE, 1.25, KeyTone::Function, false),
                vk_key("下页", VK_OEM_PLUS_CODE, 1.25, KeyTone::Function, false),
            ],
            // Row 1: Q-P + Backspace
            vec![
                letter_key('q', shift),
                letter_key('w', shift),
                letter_key('e', shift),
                letter_key('r', shift),
                letter_key('t', shift),
                letter_key('y', shift),
                letter_key('u', shift),
                letter_key('i', shift),
                letter_key('o', shift),
                letter_key('p', shift),
                vk_key("⌫ 退格", VK_BACK_CODE, 1.65, KeyTone::Function, false),
            ],
            // Row 2: A-L + syllable separator (') + Enter
            vec![
                letter_key('a', shift),
                letter_key('s', shift),
                letter_key('d', shift),
                letter_key('f', shift),
                letter_key('g', shift),
                letter_key('h', shift),
                letter_key('j', shift),
                letter_key('k', shift),
                letter_key('l', shift),
                vk_key("'", VK_OEM_7_CODE, 0.9, KeyTone::Normal, false),
                vk_key("↵ 回车", VK_RETURN_CODE, 1.75, KeyTone::Accent, false),
            ],
            // Row 3: Shift + Z-M + punctuation
            vec![
                special_key(
                    if shift { "⇧ 大写" } else { "⇧ Shift" },
                    1.55,
                    if shift { KeyTone::Accent } else { KeyTone::Function },
                    KeyAction::ToggleShift,
                ),
                letter_key('z', shift),
                letter_key('x', shift),
                letter_key('c', shift),
                letter_key('v', shift),
                letter_key('b', shift),
                letter_key('n', shift),
                letter_key('m', shift),
                vk_key(",", VK_OEM_COMMA_CODE, 1.0, KeyTone::Normal, false),
                vk_key(".", VK_OEM_PERIOD_CODE, 1.0, KeyTone::Normal, false),
                uni_key("？", '？', 1.1, KeyTone::Normal),
            ],
            // Row 4: Symbols + Esc + Arrows + Space + Tab Ghost Accept + CN/EN
            vec![
                special_key("符号", 1.35, KeyTone::Function, KeyAction::ToggleSymbols),
                vk_key("Esc", VK_ESCAPE_CODE, 1.0, KeyTone::Function, false),
                vk_key("←", VK_LEFT_CODE, 0.9, KeyTone::Function, false),
                vk_key("→", VK_RIGHT_CODE, 0.9, KeyTone::Function, false),
                vk_key("空格 / 确认候选", VK_SPACE_CODE, 3.8, KeyTone::Normal, false),
                vk_key("Tab 续写", VK_TAB_CODE, 1.55, KeyTone::Accent, false),
                special_key("中 / 英", 1.45, KeyTone::Function, KeyAction::ToggleCnEn),
            ],
        ],
        KeyboardLayer::Symbols => vec![
            vec![
                uni_key("1", '1', 1.0, KeyTone::Normal),
                uni_key("2", '2', 1.0, KeyTone::Normal),
                uni_key("3", '3', 1.0, KeyTone::Normal),
                uni_key("4", '4', 1.0, KeyTone::Normal),
                uni_key("5", '5', 1.0, KeyTone::Normal),
                uni_key("6", '6', 1.0, KeyTone::Normal),
                uni_key("7", '7', 1.0, KeyTone::Normal),
                uni_key("8", '8', 1.0, KeyTone::Normal),
                uni_key("9", '9', 1.0, KeyTone::Normal),
                uni_key("0", '0', 1.0, KeyTone::Normal),
                vk_key("⌫ 退格", VK_BACK_CODE, 1.65, KeyTone::Function, false),
            ],
            vec![
                uni_key("，", '，', 1.0, KeyTone::Normal),
                uni_key("。", '。', 1.0, KeyTone::Normal),
                uni_key("、", '、', 1.0, KeyTone::Normal),
                uni_key("？", '？', 1.0, KeyTone::Normal),
                uni_key("！", '！', 1.0, KeyTone::Normal),
                uni_key("：", '：', 1.0, KeyTone::Normal),
                uni_key("；", '；', 1.0, KeyTone::Normal),
                uni_key("“", '“', 1.0, KeyTone::Normal),
                uni_key("”", '”', 1.0, KeyTone::Normal),
                uni_key("（", '（', 1.0, KeyTone::Normal),
                uni_key("）", '）', 1.0, KeyTone::Normal),
            ],
            vec![
                uni_key("@", '@', 1.0, KeyTone::Normal),
                uni_key("#", '#', 1.0, KeyTone::Normal),
                uni_key("$", '$', 1.0, KeyTone::Normal),
                uni_key("%", '%', 1.0, KeyTone::Normal),
                uni_key("&", '&', 1.0, KeyTone::Normal),
                uni_key("*", '*', 1.0, KeyTone::Normal),
                uni_key("-", '-', 1.0, KeyTone::Normal),
                uni_key("+", '+', 1.0, KeyTone::Normal),
                uni_key("=", '=', 1.0, KeyTone::Normal),
                uni_key("/", '/', 1.0, KeyTone::Normal),
                vk_key("↵ 回车", VK_RETURN_CODE, 1.65, KeyTone::Accent, false),
            ],
            vec![
                uni_key("(", '(', 1.0, KeyTone::Normal),
                uni_key(")", ')', 1.0, KeyTone::Normal),
                uni_key("[", '[', 1.0, KeyTone::Normal),
                uni_key("]", ']', 1.0, KeyTone::Normal),
                uni_key("{", '{', 1.0, KeyTone::Normal),
                uni_key("}", '}', 1.0, KeyTone::Normal),
                uni_key("_", '_', 1.0, KeyTone::Normal),
                uni_key("\\", '\\', 1.0, KeyTone::Normal),
                uni_key("~", '~', 1.0, KeyTone::Normal),
                uni_key("<", '<', 1.0, KeyTone::Normal),
                uni_key(">", '>', 1.0, KeyTone::Normal),
            ],
            vec![
                special_key("ABC", 1.5, KeyTone::Accent, KeyAction::ToggleSymbols),
                vk_key("Esc", VK_ESCAPE_CODE, 1.0, KeyTone::Function, false),
                vk_key("←", VK_LEFT_CODE, 0.9, KeyTone::Function, false),
                vk_key("→", VK_RIGHT_CODE, 0.9, KeyTone::Function, false),
                vk_key("空格", VK_SPACE_CODE, 3.8, KeyTone::Normal, false),
                vk_key("Tab 续写", VK_TAB_CODE, 1.55, KeyTone::Accent, false),
                special_key("中 / 英", 1.45, KeyTone::Function, KeyAction::ToggleCnEn),
            ],
        ],
    }
}

pub fn compute_layout(width: i32, height: i32, layer: KeyboardLayer, shift: bool) -> Vec<KeyRect> {
    let mut keys = Vec::new();

    // Header buttons in top-right corner: voice (left) and close (right).
    let close_w = HEADER_BTN_W;
    let voice_w = HEADER_BTN_W;
    let close_h = HEADER_HEIGHT - 8;
    keys.push(KeyRect {
        x: width - OUTER_PAD - close_w,
        y: 4,
        w: close_w,
        h: close_h,
        spec: special_key("✕", 1.0, KeyTone::Danger, KeyAction::Close),
    });
    keys.push(KeyRect {
        x: width - OUTER_PAD - close_w - voice_w - KEY_GAP,
        y: 4,
        w: voice_w,
        h: close_h,
        spec: special_key("🎤", 1.0, KeyTone::Accent, KeyAction::Voice),
    });

    let rows = build_rows(layer, shift);
    let num_rows = rows.len() as i32;
    let body_top = HEADER_HEIGHT + 4;
    let body_h = (height - body_top - OUTER_PAD).max(100);
    let total_vgap = KEY_GAP * (num_rows - 1);
    let row_h = ((body_h - total_vgap) / num_rows).max(24);
    let body_w = (width - OUTER_PAD * 2).max(200);

    for (r_idx, row) in rows.into_iter().enumerate() {
        let count = row.len() as i32;
        let total_weight: f32 = row.iter().map(|k| k.weight).sum();
        let avail_w = (body_w - KEY_GAP * (count - 1)).max(count * 12) as f32;
        let y = body_top + (r_idx as i32) * (row_h + KEY_GAP);
        let mut cursor_x = OUTER_PAD as f32;

        for (c_idx, spec) in row.into_iter().enumerate() {
            let x = cursor_x.round() as i32;
            let w = if c_idx + 1 == count as usize {
                (width - OUTER_PAD - x).max(16)
            } else {
                ((avail_w * (spec.weight / total_weight)).round() as i32).max(16)
            };
            keys.push(KeyRect {
                x,
                y,
                w,
                h: row_h,
                spec,
            });
            cursor_x += w as f32 + KEY_GAP as f32;
        }
    }

    keys
}

pub fn hit_test(keys: &[KeyRect], px: i32, py: i32) -> Option<usize> {
    keys.iter().position(|k| k.contains(px, py))
}

#[cfg(windows)]
mod win {
    use super::*;
    use std::cell::RefCell;
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::{
        BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW, CreatePen,
        CreateSolidBrush, DeleteDC, DeleteObject, DrawTextW, EndPaint, FillRect, GetMonitorInfoW,
        InvalidateRect, MonitorFromPoint, RoundRect, SelectObject, SetBkMode, SetTextColor,
        CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH, DT_CENTER, DT_LEFT,
        DT_SINGLELINE, DT_VCENTER, FF_SWISS, FW_NORMAL, FW_SEMIBOLD, MONITORINFO,
        MONITOR_DEFAULTTONEAREST, OUT_DEFAULT_PRECIS, PAINTSTRUCT, PS_SOLID, SRCCOPY, TRANSPARENT,
    };
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        ReleaseCapture, SendInput, SetCapture, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT,
        KEYEVENTF_KEYUP, KEYEVENTF_UNICODE,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, GetCursorPos,
        GetWindowRect, IsWindowVisible, LoadCursorW, RegisterClassW, SetCursor, SetWindowPos,
        ShowWindow, SystemParametersInfoW, HWND_TOPMOST, HTBOTTOM, HTBOTTOMLEFT, HTBOTTOMRIGHT,
        HTCLIENT, HTLEFT, HTRIGHT, HTTOP, HTTOPLEFT, HTTOPRIGHT, IDC_ARROW, IDC_SIZENESW,
        IDC_SIZENS, IDC_SIZENWSE, IDC_SIZEWE, MA_NOACTIVATE, SPI_GETWORKAREA, SWP_NOACTIVATE,
        SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SW_HIDE, SW_SHOWNOACTIVATE, WM_CAPTURECHANGED,
        WM_DESTROY, WM_ERASEBKGND, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE,
        WM_NCHITTEST, WM_PAINT, WM_SETCURSOR, WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
        WS_EX_TOPMOST, WS_POPUP,
    };

    const OSK_CLASS: &str = "QingyuIMEOnScreenKeyboardClass";

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum ResizeDirection {
        Left,
        Right,
        Top,
        Bottom,
        TopLeft,
        TopRight,
        BottomLeft,
        BottomRight,
    }

    struct OskState {
        hwnd: HWND,
        layer: KeyboardLayer,
        shift: bool,
        pressed_idx: Option<usize>,
        dragging: bool,
        drag_offset_x: i32,
        drag_offset_y: i32,
        keys: Vec<KeyRect>,
        width: i32,
        height: i32,
        wants_osk: bool,
        focus_follow: bool,
        last_focus: bool,
        resizing: Option<ResizeDirection>,
        resize_start: (i32, i32),
        resize_start_rect: RECT,
    }

    impl OskState {
        fn new() -> Self {
            Self {
                hwnd: null_mut(),
                layer: KeyboardLayer::Qwerty,
                shift: false,
                pressed_idx: None,
                dragging: false,
                drag_offset_x: 0,
                drag_offset_y: 0,
                keys: compute_layout(
                    DEFAULT_OSK_WIDTH,
                    DEFAULT_OSK_HEIGHT,
                    KeyboardLayer::Qwerty,
                    false,
                ),
                width: DEFAULT_OSK_WIDTH,
                height: DEFAULT_OSK_HEIGHT,
                wants_osk: false,
                focus_follow: true,
                last_focus: false,
                resizing: None,
                resize_start: (0, 0),
                resize_start_rect: RECT {
                    left: 0,
                    top: 0,
                    right: 0,
                    bottom: 0,
                },
            }
        }

        fn rebuild_layout(&mut self, w: i32, h: i32) {
            self.keys = compute_layout(w, h, self.layer, self.shift);
        }
    }

    thread_local! {
        static OSK_STATE: RefCell<OskState> = RefCell::new(OskState::new());
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn rgb(r: u8, g: u8, b: u8) -> u32 {
        (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
    }

    fn send_vk(vk: u16, with_shift: bool) {
        let mut inputs: Vec<INPUT> = Vec::with_capacity(4);
        let mk_vk = |code: u16, flags: u32| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: code,
                    wScan: 0,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        };

        if with_shift {
            inputs.push(mk_vk(VK_SHIFT_CODE, 0));
        }
        inputs.push(mk_vk(vk, 0));
        inputs.push(mk_vk(vk, KEYEVENTF_KEYUP));
        if with_shift {
            inputs.push(mk_vk(VK_SHIFT_CODE, KEYEVENTF_KEYUP));
        }

        unsafe {
            SendInput(
                inputs.len() as u32,
                inputs.as_ptr(),
                std::mem::size_of::<INPUT>() as i32,
            );
        }
    }

    fn send_unicode(ch: char) {
        let mut buf = [0u16; 2];
        let encoded = ch.encode_utf16(&mut buf);
        let mut inputs: Vec<INPUT> = Vec::with_capacity(encoded.len() * 2);
        for &unit in encoded.iter() {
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
        unsafe {
            SendInput(
                inputs.len() as u32,
                inputs.as_ptr(),
                std::mem::size_of::<INPUT>() as i32,
            );
        }
    }

    fn resize_dir(hwnd: HWND, px: i32, py: i32) -> Option<ResizeDirection> {
        let mut rc = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        unsafe { GetClientRect(hwnd, &mut rc) };
        let w = rc.right - rc.left;
        let h = rc.bottom - rc.top;
        let left = px < RESIZE_MARGIN;
        let right = px >= w - RESIZE_MARGIN;
        let top = py < RESIZE_MARGIN;
        let bottom = py >= h - RESIZE_MARGIN;
        match (left, right, top, bottom) {
            (true, false, true, false) => Some(ResizeDirection::TopLeft),
            (false, true, true, false) => Some(ResizeDirection::TopRight),
            (true, false, false, true) => Some(ResizeDirection::BottomLeft),
            (false, true, false, true) => Some(ResizeDirection::BottomRight),
            (true, false, false, false) => Some(ResizeDirection::Left),
            (false, true, false, false) => Some(ResizeDirection::Right),
            (false, false, true, false) => Some(ResizeDirection::Top),
            (false, false, false, true) => Some(ResizeDirection::Bottom),
            _ => None,
        }
    }

    fn work_area(hwnd: HWND) -> RECT {
        let mut work = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        unsafe {
            if SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut work as *mut RECT as *mut _, 0) != 0 {
                return work;
            }
        }
        let mut mi: MONITORINFO = unsafe { std::mem::zeroed() };
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        let mut wrc = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        unsafe {
            GetWindowRect(hwnd, &mut wrc);
            let hmon = MonitorFromPoint(
                POINT {
                    x: wrc.left,
                    y: wrc.top,
                },
                MONITOR_DEFAULTTONEAREST,
            );
            if GetMonitorInfoW(hmon, &mut mi) != 0 {
                return mi.rcWork;
            }
        }
        RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        }
    }

    fn set_cursor_for(dir: Option<ResizeDirection>) {
        let cursor = match dir {
            Some(ResizeDirection::Left) | Some(ResizeDirection::Right) => IDC_SIZEWE,
            Some(ResizeDirection::Top) | Some(ResizeDirection::Bottom) => IDC_SIZENS,
            Some(ResizeDirection::TopLeft) | Some(ResizeDirection::BottomRight) => IDC_SIZENWSE,
            Some(ResizeDirection::TopRight) | Some(ResizeDirection::BottomLeft) => IDC_SIZENESW,
            None => IDC_ARROW,
        };
        unsafe {
            let h = LoadCursorW(null_mut(), cursor);
            if !h.is_null() {
                SetCursor(h);
            }
        }
    }

    fn apply_visibility() {
        OSK_STATE.with(|cell| {
            let mut st = cell.borrow_mut();
            let hwnd = st.hwnd;
            if hwnd.is_null() {
                return;
            }
            let should_show = st.wants_osk && (!st.focus_follow || st.last_focus);
            unsafe {
                if should_show {
                    ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                    SetWindowPos(
                        hwnd,
                        HWND_TOPMOST,
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                    );
                    InvalidateRect(hwnd, null(), 0);
                } else {
                    ShowWindow(hwnd, SW_HIDE);
                }
            }
        });
    }

    unsafe fn paint_osk(hwnd: HWND) {
        let mut ps: PAINTSTRUCT = std::mem::zeroed();
        let hdc = BeginPaint(hwnd, &mut ps);
        let mut rc: RECT = std::mem::zeroed();
        GetClientRect(hwnd, &mut rc);
        let w = (rc.right - rc.left).max(1);
        let h = (rc.bottom - rc.top).max(1);

        let mem_dc = CreateCompatibleDC(hdc);
        let bmp = CreateCompatibleBitmap(hdc, w, h);
        let old_bmp = SelectObject(mem_dc, bmp);

        // Background
        let bg_brush = CreateSolidBrush(rgb(24, 27, 34));
        FillRect(mem_dc, &rc, bg_brush);
        DeleteObject(bg_brush);

        // Outer border
        let border_pen = CreatePen(PS_SOLID, 1, rgb(62, 70, 86));
        let header_brush = CreateSolidBrush(rgb(32, 37, 47));
        let header_rc = RECT {
            left: 0,
            top: 0,
            right: w,
            bottom: HEADER_HEIGHT,
        };
        FillRect(mem_dc, &header_rc, header_brush);
        DeleteObject(header_brush);

        let font_name = wide("Microsoft YaHei UI");
        let scale = ((w as f32 / DEFAULT_OSK_WIDTH as f32) * 0.6
            + (h as f32 / DEFAULT_OSK_HEIGHT as f32) * 0.4)
            .clamp(0.7, 1.7);
        let title_font = CreateFontW(
            -(14.0 * scale) as i32,
            0,
            0,
            0,
            FW_SEMIBOLD as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            OUT_DEFAULT_PRECIS as u32,
            CLIP_DEFAULT_PRECIS as u32,
            CLEARTYPE_QUALITY as u32,
            (DEFAULT_PITCH as u32) | (FF_SWISS as u32),
            font_name.as_ptr(),
        );
        let key_font = CreateFontW(
            -(16.0 * scale) as i32,
            0,
            0,
            0,
            FW_NORMAL as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            OUT_DEFAULT_PRECIS as u32,
            CLIP_DEFAULT_PRECIS as u32,
            CLEARTYPE_QUALITY as u32,
            (DEFAULT_PITCH as u32) | (FF_SWISS as u32),
            font_name.as_ptr(),
        );

        SetBkMode(mem_dc, TRANSPARENT as i32);

        // Header title
        let old_font = SelectObject(mem_dc, title_font);
        SetTextColor(mem_dc, rgb(210, 218, 232));
        let mut title_rc = RECT {
            left: OUTER_PAD + 2,
            top: 0,
            right: w - (HEADER_BTN_W * 2 + KEY_GAP + OUTER_PAD + 12),
            bottom: HEADER_HEIGHT,
        };
        let title_w = wide("轻语屏幕键盘 · 拖动此处移动（不抢焦点）");
        DrawTextW(
            mem_dc,
            title_w.as_ptr(),
            -1,
            &mut title_rc,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE,
        );

        // Keys
        SelectObject(mem_dc, key_font);
        let old_pen = SelectObject(mem_dc, border_pen);

        OSK_STATE.with(|cell| {
            let st = cell.borrow();
            for (idx, k) in st.keys.iter().enumerate() {
                let pressed = st.pressed_idx == Some(idx);
                let fill_color = if pressed {
                    rgb(96, 150, 245)
                } else {
                    match k.spec.tone {
                        KeyTone::Normal => rgb(46, 52, 66),
                        KeyTone::Function => rgb(37, 42, 54),
                        KeyTone::Accent => rgb(54, 108, 206),
                        KeyTone::Danger => rgb(156, 54, 62),
                    }
                };
                let text_color = if pressed {
                    rgb(255, 255, 255)
                } else {
                    match k.spec.tone {
                        KeyTone::Normal => rgb(240, 244, 250),
                        KeyTone::Function => rgb(198, 208, 226),
                        KeyTone::Accent | KeyTone::Danger => rgb(255, 255, 255),
                    }
                };

                let brush = CreateSolidBrush(fill_color);
                let old_b = SelectObject(mem_dc, brush);
                RoundRect(mem_dc, k.x, k.y, k.x + k.w, k.y + k.h, 8, 8);
                SelectObject(mem_dc, old_b);
                DeleteObject(brush);

                SetTextColor(mem_dc, text_color);
                let mut krc = RECT {
                    left: k.x,
                    top: k.y,
                    right: k.x + k.w,
                    bottom: k.y + k.h,
                };
                let lbl = wide(&k.spec.label);
                DrawTextW(
                    mem_dc,
                    lbl.as_ptr(),
                    -1,
                    &mut krc,
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                );
            }
        });

        // Subtle resize grip in the bottom-right corner.
        let grip_brush = CreateSolidBrush(rgb(110, 120, 138));
        for i in 0..3 {
            let x = w - 20 + i * 6;
            let y = h - 6;
            let grip = RECT {
                left: x,
                top: y - i * 4,
                right: x + 4,
                bottom: y - i * 4 + 4,
            };
            FillRect(mem_dc, &grip, grip_brush);
        }
        DeleteObject(grip_brush);

        SelectObject(mem_dc, old_pen);
        SelectObject(mem_dc, old_font);
        DeleteObject(border_pen);
        DeleteObject(title_font);
        DeleteObject(key_font);

        BitBlt(hdc, 0, 0, w, h, mem_dc, 0, 0, SRCCOPY);
        SelectObject(mem_dc, old_bmp);
        DeleteObject(bmp);
        DeleteDC(mem_dc);
        EndPaint(hwnd, &ps);
    }

    unsafe extern "system" fn osk_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
            WM_NCHITTEST => {
                let sx = ((lparam as i32) & 0xFFFF) as i16 as i32;
                let sy = ((lparam as i32) >> 16) as i16 as i32;
                let mut wrc: RECT = std::mem::zeroed();
                GetWindowRect(hwnd, &mut wrc);
                let px = sx - wrc.left;
                let py = sy - wrc.top;
                match resize_dir(hwnd, px, py) {
                    Some(ResizeDirection::Left) => HTLEFT as LRESULT,
                    Some(ResizeDirection::Right) => HTRIGHT as LRESULT,
                    Some(ResizeDirection::Top) => HTTOP as LRESULT,
                    Some(ResizeDirection::Bottom) => HTBOTTOM as LRESULT,
                    Some(ResizeDirection::TopLeft) => HTTOPLEFT as LRESULT,
                    Some(ResizeDirection::TopRight) => HTTOPRIGHT as LRESULT,
                    Some(ResizeDirection::BottomLeft) => HTBOTTOMLEFT as LRESULT,
                    Some(ResizeDirection::BottomRight) => HTBOTTOMRIGHT as LRESULT,
                    None => HTCLIENT as LRESULT,
                }
            }
            WM_SETCURSOR => {
                let mut pt = POINT { x: 0, y: 0 };
                GetCursorPos(&mut pt);
                let mut wrc: RECT = std::mem::zeroed();
                GetWindowRect(hwnd, &mut wrc);
                let px = pt.x - wrc.left;
                let py = pt.y - wrc.top;
                let dir = OSK_STATE.with(|cell| {
                    let st = cell.borrow();
                    st.resizing.or_else(|| resize_dir(hwnd, px, py))
                });
                set_cursor_for(dir);
                1
            }
            WM_ERASEBKGND => 1,
            WM_PAINT => {
                paint_osk(hwnd);
                0
            }
            WM_LBUTTONDOWN => {
                let px = (lparam as u32 & 0xFFFF) as i16 as i32;
                let py = ((lparam as u32 >> 16) & 0xFFFF) as i16 as i32;
                let mut need_repaint = false;

                OSK_STATE.with(|cell| {
                    let mut st = cell.borrow_mut();
                    if let Some(dir) = resize_dir(hwnd, px, py) {
                        let mut pt = POINT { x: 0, y: 0 };
                        GetCursorPos(&mut pt);
                        let mut wrc: RECT = std::mem::zeroed();
                        GetWindowRect(hwnd, &mut wrc);
                        st.resizing = Some(dir);
                        st.resize_start = (pt.x, pt.y);
                        st.resize_start_rect = wrc;
                        st.pressed_idx = None;
                        st.dragging = false;
                        SetCapture(hwnd);
                    } else if let Some(idx) = hit_test(&st.keys, px, py) {
                        st.pressed_idx = Some(idx);
                        st.dragging = false;
                        need_repaint = true;
                        SetCapture(hwnd);
                    } else if py < HEADER_HEIGHT {
                        let mut pt = POINT { x: 0, y: 0 };
                        let mut wrc: RECT = std::mem::zeroed();
                        GetCursorPos(&mut pt);
                        GetWindowRect(hwnd, &mut wrc);
                        st.dragging = true;
                        st.drag_offset_x = pt.x - wrc.left;
                        st.drag_offset_y = pt.y - wrc.top;
                        st.pressed_idx = None;
                        SetCapture(hwnd);
                    }
                });

                if need_repaint {
                    InvalidateRect(hwnd, null(), 0);
                }
                0
            }
            WM_MOUSEMOVE => {
                OSK_STATE.with(|cell| {
                    let mut st = cell.borrow_mut();
                    if st.dragging {
                        let mut pt = POINT { x: 0, y: 0 };
                        GetCursorPos(&mut pt);
                        SetWindowPos(
                            hwnd,
                            HWND_TOPMOST,
                            pt.x - st.drag_offset_x,
                            pt.y - st.drag_offset_y,
                            0,
                            0,
                            SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER,
                        );
                    } else if let Some(dir) = st.resizing {
                        let mut pt = POINT { x: 0, y: 0 };
                        GetCursorPos(&mut pt);
                        let dx = pt.x - st.resize_start.0;
                        let dy = pt.y - st.resize_start.1;
                        let s = st.resize_start_rect;
                        let mut left = s.left;
                        let mut top = s.top;
                        let mut right = s.right;
                        let mut bottom = s.bottom;
                        match dir {
                            ResizeDirection::Left => left += dx,
                            ResizeDirection::Right => right += dx,
                            ResizeDirection::Top => top += dy,
                            ResizeDirection::Bottom => bottom += dy,
                            ResizeDirection::TopLeft => {
                                left += dx;
                                top += dy;
                            }
                            ResizeDirection::TopRight => {
                                right += dx;
                                top += dy;
                            }
                            ResizeDirection::BottomLeft => {
                                left += dx;
                                bottom += dy;
                            }
                            ResizeDirection::BottomRight => {
                                right += dx;
                                bottom += dy;
                            }
                        }
                        let work = work_area(hwnd);
                        let max_w = work.right - work.left;
                        let max_h = work.bottom - work.top;
                        let w = (right - left).clamp(MIN_OSK_WIDTH, max_w);
                        let h = (bottom - top).clamp(MIN_OSK_HEIGHT, max_h);
                        match dir {
                            ResizeDirection::Left
                            | ResizeDirection::TopLeft
                            | ResizeDirection::BottomLeft => left = right - w,
                            ResizeDirection::Right
                            | ResizeDirection::TopRight
                            | ResizeDirection::BottomRight => right = left + w,
                            _ => {}
                        }
                        match dir {
                            ResizeDirection::Top
                            | ResizeDirection::TopLeft
                            | ResizeDirection::TopRight => top = bottom - h,
                            ResizeDirection::Bottom
                            | ResizeDirection::BottomLeft
                            | ResizeDirection::BottomRight => bottom = top + h,
                            _ => {}
                        }
                        let w = right - left;
                        let h = bottom - top;
                        st.width = w;
                        st.height = h;
                        st.rebuild_layout(w, h);
                        SetWindowPos(
                            hwnd,
                            HWND_TOPMOST,
                            left,
                            top,
                            w,
                            h,
                            SWP_NOACTIVATE | SWP_NOZORDER,
                        );
                        InvalidateRect(hwnd, null(), 0);
                    }
                });
                0
            }
            WM_LBUTTONUP => {
                let mut action_to_run: Option<(KeyAction, bool)> = None;
                let mut need_repaint = false;
                let mut should_hide = false;

                OSK_STATE.with(|cell| {
                    let mut st = cell.borrow_mut();
                    if st.dragging {
                        st.dragging = false;
                    }
                    if st.resizing.take().is_some() {
                        // Resize finished: keep the user's new dimensions.
                    }
                    if let Some(idx) = st.pressed_idx.take() {
                        need_repaint = true;
                        if let Some(k) = st.keys.get(idx) {
                            let action = k.spec.action;
                            let shift_now = st.shift;
                            let (w, h) = (st.width, st.height);
                            match action {
                                KeyAction::ToggleShift => {
                                    st.shift = !st.shift;
                                    st.rebuild_layout(w, h);
                                }
                                KeyAction::ToggleSymbols => {
                                    st.layer = match st.layer {
                                        KeyboardLayer::Qwerty => KeyboardLayer::Symbols,
                                        KeyboardLayer::Symbols => KeyboardLayer::Qwerty,
                                    };
                                    st.shift = false;
                                    st.rebuild_layout(w, h);
                                }
                                KeyAction::Close => {
                                    st.wants_osk = false;
                                    should_hide = true;
                                }
                                KeyAction::VirtualKey { respect_shift, .. } => {
                                    action_to_run = Some((action, shift_now && respect_shift));
                                    if respect_shift && st.shift {
                                        st.shift = false;
                                        st.rebuild_layout(w, h);
                                    }
                                }
                                KeyAction::Unicode(_)
                                | KeyAction::ToggleCnEn
                                | KeyAction::Voice => {
                                    action_to_run = Some((action, false));
                                }
                            }
                        }
                    }
                });

                ReleaseCapture();
                if should_hide {
                    ShowWindow(hwnd, SW_HIDE);
                } else if need_repaint {
                    InvalidateRect(hwnd, null(), 0);
                }

                if let Some((action, with_shift)) = action_to_run {
                    match action {
                        KeyAction::VirtualKey { vk, .. } => send_vk(vk, with_shift),
                        KeyAction::Unicode(ch) => send_unicode(ch),
                        KeyAction::ToggleCnEn => send_vk(VK_SHIFT_CODE, false),
                        KeyAction::Voice => crate::voice::toggle(),
                        KeyAction::ToggleShift | KeyAction::ToggleSymbols | KeyAction::Close => {}
                    }
                }
                0
            }
            WM_CAPTURECHANGED => {
                let mut need_repaint = false;
                OSK_STATE.with(|cell| {
                    let mut st = cell.borrow_mut();
                    st.dragging = false;
                    st.resizing = None;
                    if st.pressed_idx.take().is_some() {
                        need_repaint = true;
                    }
                });
                if need_repaint {
                    InvalidateRect(hwnd, null(), 0);
                }
                0
            }
            WM_DESTROY => {
                OSK_STATE.with(|cell| {
                    cell.borrow_mut().hwnd = null_mut();
                });
                0
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    pub fn ensure_created() {
        OSK_STATE.with(|cell| {
            let mut st = cell.borrow_mut();
            if !st.hwnd.is_null() {
                return;
            }
            unsafe {
                let hinst = GetModuleHandleW(null());
                let cls = wide(OSK_CLASS);
                let wc = WNDCLASSW {
                    style: 0,
                    lpfnWndProc: Some(osk_wnd_proc),
                    cbClsExtra: 0,
                    cbWndExtra: 0,
                    hInstance: hinst,
                    hIcon: null_mut(),
                    hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                    hbrBackground: null_mut(),
                    lpszMenuName: null(),
                    lpszClassName: cls.as_ptr(),
                };
                RegisterClassW(&wc);

                let (w, h) = (st.width, st.height);
                let mut work: RECT = std::mem::zeroed();
                let (x, y) = if SystemParametersInfoW(
                    SPI_GETWORKAREA,
                    0,
                    &mut work as *mut RECT as *mut _,
                    0,
                ) != 0
                {
                    let work_w = work.right - work.left;
                    let x = work.left + ((work_w - w) / 2).max(0);
                    let y = (work.bottom - h - 16).max(work.top);
                    (x, y)
                } else {
                    (200, 400)
                };

                let hwnd = CreateWindowExW(
                    WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                    cls.as_ptr(),
                    wide("轻语屏幕键盘").as_ptr(),
                    WS_POPUP,
                    x,
                    y,
                    w,
                    h,
                    null_mut(),
                    null_mut(),
                    hinst,
                    null(),
                );
                st.hwnd = hwnd;
                st.rebuild_layout(w, h);
            }
        });
    }

    pub fn is_visible() -> bool {
        OSK_STATE.with(|cell| {
            let hwnd = cell.borrow().hwnd;
            if hwnd.is_null() {
                false
            } else {
                unsafe { IsWindowVisible(hwnd) != 0 }
            }
        })
    }

    pub fn show() {
        ensure_created();
        OSK_STATE.with(|cell| {
            cell.borrow_mut().wants_osk = true;
        });
        apply_visibility();
    }

    pub fn hide() {
        OSK_STATE.with(|cell| {
            cell.borrow_mut().wants_osk = false;
        });
        apply_visibility();
    }

    pub fn toggle() {
        if is_visible() {
            hide();
        } else {
            show();
        }
    }

    pub fn on_focus(focused: bool) {
        OSK_STATE.with(|cell| {
            cell.borrow_mut().last_focus = focused;
        });
        apply_visibility();
    }

    pub fn is_focus_follow() -> bool {
        OSK_STATE.with(|cell| cell.borrow().focus_follow)
    }

    pub fn set_focus_follow(enabled: bool) {
        OSK_STATE.with(|cell| {
            cell.borrow_mut().focus_follow = enabled;
        });
        apply_visibility();
    }

    pub fn toggle_focus_follow() {
        let enabled = is_focus_follow();
        set_focus_follow(!enabled);
    }

    pub fn destroy() {
        OSK_STATE.with(|cell| {
            let hwnd = cell.borrow().hwnd;
            if !hwnd.is_null() {
                unsafe {
                    DestroyWindow(hwnd);
                }
            }
        });
    }
}

#[cfg(windows)]
pub use win::{
    destroy, is_focus_follow, is_visible, on_focus, show, toggle, toggle_focus_follow,
};

#[cfg(not(windows))]
pub fn is_visible() -> bool {
    false
}

#[cfg(not(windows))]
pub fn show() {}

#[cfg(not(windows))]
pub fn hide() {}

#[cfg(not(windows))]
pub fn toggle() {}

#[cfg(not(windows))]
pub fn on_focus(_focused: bool) {}

#[cfg(not(windows))]
pub fn is_focus_follow() -> bool {
    false
}

#[cfg(not(windows))]
pub fn set_focus_follow(_enabled: bool) {}

#[cfg(not(windows))]
pub fn toggle_focus_follow() {}

#[cfg(not(windows))]
pub fn destroy() {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qwerty_layout_has_all_letters_and_controls() {
        let keys = compute_layout(
            DEFAULT_OSK_WIDTH,
            DEFAULT_OSK_HEIGHT,
            KeyboardLayer::Qwerty,
            false,
        );
        // Must have close button + 5 rows of keys
        assert!(keys.len() > 50);

        for ch in 'a'..='z' {
            let vk = ch.to_ascii_uppercase() as u16;
            assert!(
                keys.iter().any(|k| matches!(
                    k.spec.action,
                    KeyAction::VirtualKey { vk: kvk, respect_shift: true } if kvk == vk
                )),
                "missing letter key {}",
                ch
            );
        }

        // Check Tab ghost accept, Space, CN/EN toggle, Symbols toggle, Close
        assert!(keys
            .iter()
            .any(|k| matches!(k.spec.action, KeyAction::VirtualKey { vk: VK_TAB_CODE, .. })));
        assert!(keys
            .iter()
            .any(|k| matches!(k.spec.action, KeyAction::VirtualKey { vk: VK_SPACE_CODE, .. })));
        assert!(keys
            .iter()
            .any(|k| matches!(k.spec.action, KeyAction::ToggleCnEn)));
        assert!(keys
            .iter()
            .any(|k| matches!(k.spec.action, KeyAction::ToggleSymbols)));
        assert!(keys
            .iter()
            .any(|k| matches!(k.spec.action, KeyAction::Close)));
    }

    #[test]
    fn layout_keys_stay_within_window_bounds_and_do_not_overlap() {
        for layer in [KeyboardLayer::Qwerty, KeyboardLayer::Symbols] {
            let keys = compute_layout(DEFAULT_OSK_WIDTH, DEFAULT_OSK_HEIGHT, layer, false);
            for (i, a) in keys.iter().enumerate() {
                assert!(a.x >= 0 && a.y >= 0);
                assert!(a.w > 0 && a.h > 0);
                assert!(a.x + a.w <= DEFAULT_OSK_WIDTH);
                assert!(a.y + a.h <= DEFAULT_OSK_HEIGHT);

                // Hit-testing center of each key returns itself
                let cx = a.x + a.w / 2;
                let cy = a.y + a.h / 2;
                assert_eq!(hit_test(&keys, cx, cy), Some(i));

                for b in &keys[i + 1..] {
                    let overlap_x = a.x < b.x + b.w && b.x < a.x + a.w;
                    let overlap_y = a.y < b.y + b.h && b.y < a.y + a.h;
                    assert!(
                        !(overlap_x && overlap_y),
                        "keys {} and {} overlap",
                        a.spec.label,
                        b.spec.label
                    );
                }
            }
        }
    }

    #[test]
    fn shift_changes_letter_labels_to_uppercase() {
        let lower = build_rows(KeyboardLayer::Qwerty, false);
        let upper = build_rows(KeyboardLayer::Qwerty, true);
        assert_eq!(lower[1][0].label, "q");
        assert_eq!(upper[1][0].label, "Q");
    }
}
