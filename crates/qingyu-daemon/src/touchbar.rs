//! Focus-aware floating touch action bar (键盘 / 语音) for QingyuIME.
//!
//! A compact `WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_TOOLWINDOW` pill that
//! only appears while an input field has focus. Tapping it never steals focus.

pub const TOUCHBAR_WIDTH: i32 = 232;
pub const TOUCHBAR_HEIGHT: i32 = 48;

#[cfg(windows)]
mod win {
    use super::*;
    use std::cell::RefCell;
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::{
        BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW, CreatePen,
        CreateSolidBrush, DeleteDC, DeleteObject, DrawTextW, EndPaint, FillRect, GetMonitorInfoW,
        HDC, InvalidateRect, MonitorFromPoint, RoundRect, SelectObject, SetBkMode, SetTextColor,
        CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH, DT_CENTER,
        DT_SINGLELINE, DT_VCENTER, FF_SWISS, FW_SEMIBOLD, MONITORINFO, MONITOR_DEFAULTTONEAREST,
        OUT_DEFAULT_PRECIS, PAINTSTRUCT, PS_SOLID, SRCCOPY, TRANSPARENT,
    };
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, GetCursorPos,
        GetWindowRect, LoadCursorW, RegisterClassW, SetWindowPos, ShowWindow, HWND_TOPMOST,
        IDC_ARROW, MA_NOACTIVATE, SWP_NOACTIVATE, SWP_NOSIZE, SW_HIDE, SW_SHOWNOACTIVATE,
        WM_CAPTURECHANGED, WM_DESTROY, WM_ERASEBKGND, WM_LBUTTONDOWN, WM_LBUTTONUP,
        WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_PAINT, WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
        WS_EX_TOPMOST, WS_POPUP,
    };

    const TOUCHBAR_CLASS: &str = "QingyuIMETouchBarClass";

    const BTN_KEYBOARD: i32 = 0;
    const BTN_VOICE: i32 = 1;

    struct TouchBarState {
        hwnd: HWND,
        enabled: bool,
        caret: (i32, i32, i32, i32),
        dragging: bool,
        drag_offset_x: i32,
        drag_offset_y: i32,
        pressed: Option<i32>,
    }

    impl TouchBarState {
        fn new() -> Self {
            Self {
                hwnd: null_mut(),
                enabled: true,
                caret: (0, 0, 0, 0),
                dragging: false,
                drag_offset_x: 0,
                drag_offset_y: 0,
                pressed: None,
            }
        }
    }

    thread_local! {
        static TB_STATE: RefCell<TouchBarState> = RefCell::new(TouchBarState::new());
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn rgb(r: u8, g: u8, b: u8) -> u32 {
        (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
    }

    fn button_rect(index: i32) -> RECT {
        match index {
            BTN_KEYBOARD => RECT {
                left: 36,
                top: 4,
                right: 124,
                bottom: TOUCHBAR_HEIGHT - 4,
            },
            _ => RECT {
                left: 128,
                top: 4,
                right: TOUCHBAR_WIDTH - 4,
                bottom: TOUCHBAR_HEIGHT - 4,
            },
        }
    }

    fn hit_button(px: i32, py: i32) -> Option<i32> {
        for idx in [BTN_KEYBOARD, BTN_VOICE] {
            let r = button_rect(idx);
            if px >= r.left && px < r.right && py >= r.top && py < r.bottom {
                return Some(idx);
            }
        }
        None
    }

    unsafe fn paint(hwnd: HWND) {
        let mut ps: PAINTSTRUCT = std::mem::zeroed();
        let hdc = BeginPaint(hwnd, &mut ps);
        let mut rc: RECT = std::mem::zeroed();
        GetClientRect(hwnd, &mut rc);
        let w = rc.right - rc.left;
        let h = rc.bottom - rc.top;

        let mem_dc = CreateCompatibleDC(hdc);
        let bmp = CreateCompatibleBitmap(hdc, w, h);
        let old_bmp = SelectObject(mem_dc, bmp);

        let bg = CreateSolidBrush(rgb(28, 31, 39));
        FillRect(mem_dc, &rc, bg);
        DeleteObject(bg);

        let font = CreateFontW(
            -16,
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
            wide("Microsoft YaHei UI").as_ptr(),
        );
        SetBkMode(mem_dc, TRANSPARENT as i32);
        let old_font = SelectObject(mem_dc, font);
        let pen = CreatePen(PS_SOLID, 1, rgb(62, 70, 86));
        let old_pen = SelectObject(mem_dc, pen);

        // Drag handle (dots).
        let dot_brush = CreateSolidBrush(rgb(130, 140, 158));
        for row in 0..3 {
            for col in 0..2 {
                let x = 8 + col * 8;
                let y = 14 + row * 10;
                let dot = CreateSolidBrush(rgb(130, 140, 158));
                let old_b = SelectObject(mem_dc, dot);
                RoundRect(mem_dc, x, y, x + 5, y + 5, 3, 3);
                SelectObject(mem_dc, old_b);
                DeleteObject(dot);
            }
        }
        DeleteObject(dot_brush);

        let keyboard = button_rect(BTN_KEYBOARD);
        let voice = button_rect(BTN_VOICE);

        let (recording, recognizing) =
            (crate::voice::is_recording(), crate::voice::is_recognizing());

        // Keyboard button.
        let kb_color = if TB_STATE.with(|c| c.borrow().pressed == Some(BTN_KEYBOARD)) {
            rgb(76, 130, 235)
        } else {
            rgb(54, 108, 206)
        };
        draw_button(mem_dc, &keyboard, kb_color, "⌨ 键盘");

        // Voice button with live recording/recognizing state.
        let voice_color = if TB_STATE.with(|c| c.borrow().pressed == Some(BTN_VOICE)) {
            rgb(235, 94, 76)
        } else if recording {
            rgb(200, 54, 54)
        } else if recognizing {
            rgb(214, 148, 54)
        } else {
            rgb(54, 108, 206)
        };
        let voice_label = if recording {
            "● 录音中…"
        } else if recognizing {
            "… 识别中"
        } else {
            "🎤 语音"
        };
        draw_button(mem_dc, &voice, voice_color, voice_label);

        SelectObject(mem_dc, old_pen);
        SelectObject(mem_dc, old_font);
        DeleteObject(pen);
        DeleteObject(font);

        BitBlt(hdc, 0, 0, w, h, mem_dc, 0, 0, SRCCOPY);
        SelectObject(mem_dc, old_bmp);
        DeleteObject(bmp);
        DeleteDC(mem_dc);
        EndPaint(hwnd, &ps);
    }

    unsafe fn draw_button(hdc: HDC, rect: &RECT, color: u32, label: &str) {
        let brush = CreateSolidBrush(color);
        let old_b = SelectObject(hdc, brush);
        RoundRect(hdc, rect.left, rect.top, rect.right, rect.bottom, 10, 10);
        SelectObject(hdc, old_b);
        DeleteObject(brush);

        SetTextColor(hdc, rgb(255, 255, 255));
        let mut tr = *rect;
        let lbl = wide(label);
        DrawTextW(
            hdc,
            lbl.as_ptr(),
            -1,
            &mut tr,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        );
    }

    unsafe extern "system" fn wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
            WM_ERASEBKGND => 1,
            WM_PAINT => {
                paint(hwnd);
                0
            }
            WM_LBUTTONDOWN => {
                let px = (lparam as u32 & 0xFFFF) as i16 as i32;
                let py = ((lparam as u32 >> 16) & 0xFFFF) as i16 as i32;
                let mut need_repaint = false;
                TB_STATE.with(|cell| {
                    let mut st = cell.borrow_mut();
                    if let Some(idx) = hit_button(px, py) {
                        st.pressed = Some(idx);
                        st.dragging = false;
                        need_repaint = true;
                        SetCapture(hwnd);
                    } else {
                        let mut pt = POINT { x: 0, y: 0 };
                        let mut wrc: RECT = std::mem::zeroed();
                        GetCursorPos(&mut pt);
                        GetWindowRect(hwnd, &mut wrc);
                        st.dragging = true;
                        st.drag_offset_x = pt.x - wrc.left;
                        st.drag_offset_y = pt.y - wrc.top;
                        st.pressed = None;
                        SetCapture(hwnd);
                    }
                });
                if need_repaint {
                    InvalidateRect(hwnd, null(), 0);
                }
                0
            }
            WM_MOUSEMOVE => {
                TB_STATE.with(|cell| {
                    let st = cell.borrow();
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
                            SWP_NOSIZE | SWP_NOACTIVATE,
                        );
                    }
                });
                0
            }
            WM_LBUTTONUP => {
                let mut action: Option<i32> = None;
                let mut need_repaint = false;
                TB_STATE.with(|cell| {
                    let mut st = cell.borrow_mut();
                    if st.dragging {
                        st.dragging = false;
                    }
                    if let Some(idx) = st.pressed.take() {
                        action = Some(idx);
                        need_repaint = true;
                    }
                });
                ReleaseCapture();
                if need_repaint {
                    InvalidateRect(hwnd, null(), 0);
                }
                if let Some(idx) = action {
                    match idx {
                        BTN_KEYBOARD => crate::osk::toggle(),
                        BTN_VOICE => crate::voice::toggle(),
                        _ => {}
                    }
                }
                0
            }
            WM_CAPTURECHANGED => {
                let mut need_repaint = false;
                TB_STATE.with(|cell| {
                    let mut st = cell.borrow_mut();
                    st.dragging = false;
                    if st.pressed.take().is_some() {
                        need_repaint = true;
                    }
                });
                if need_repaint {
                    InvalidateRect(hwnd, null(), 0);
                }
                0
            }
            WM_DESTROY => {
                TB_STATE.with(|cell| {
                    cell.borrow_mut().hwnd = null_mut();
                });
                0
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    fn ensure_created() {
        TB_STATE.with(|cell| {
            let mut st = cell.borrow_mut();
            if !st.hwnd.is_null() {
                return;
            }
            unsafe {
                let hinst = GetModuleHandleW(null());
                let cls = wide(TOUCHBAR_CLASS);
                let wc = WNDCLASSW {
                    style: 0,
                    lpfnWndProc: Some(wnd_proc),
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
                let hwnd = CreateWindowExW(
                    WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                    cls.as_ptr(),
                    wide("轻语悬浮触控").as_ptr(),
                    WS_POPUP,
                    0,
                    0,
                    TOUCHBAR_WIDTH,
                    TOUCHBAR_HEIGHT,
                    null_mut(),
                    null_mut(),
                    hinst,
                    null(),
                );
                st.hwnd = hwnd;
            }
        });
    }

    fn work_area_near(x: i32, y: i32) -> RECT {
        let mut mi: MONITORINFO = unsafe { std::mem::zeroed() };
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        let pt = POINT { x, y };
        unsafe {
            let hmon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
            if GetMonitorInfoW(hmon, &mut mi) == 0 {
                return RECT {
                    left: 0,
                    top: 0,
                    right: 1920,
                    bottom: 1040,
                };
            }
        }
        mi.rcWork
    }

    pub fn on_focus(focused: bool, caret: (i32, i32, i32, i32)) {
        TB_STATE.with(|cell| {
            let mut st = cell.borrow_mut();
            if !st.enabled {
                if !st.hwnd.is_null() {
                    unsafe { ShowWindow(st.hwnd, SW_HIDE) };
                }
                return;
            }
            if !focused {
                if !st.hwnd.is_null() {
                    unsafe { ShowWindow(st.hwnd, SW_HIDE) };
                }
                return;
            }

            ensure_created();
            st.caret = caret;
            let hwnd = st.hwnd;
            if hwnd.is_null() {
                return;
            }

            let (caret_left, caret_top, caret_bottom) = (caret.0, caret.1, caret.3);
            let mut x = caret_left;
            let mut y = caret_top - TOUCHBAR_HEIGHT - 8;
            let work = work_area_near(x, y);
            if y < work.top {
                y = caret_bottom + 8;
            }
            if x < work.left {
                x = work.left + 4;
            }
            if x + TOUCHBAR_WIDTH > work.right {
                x = work.right - TOUCHBAR_WIDTH - 4;
            }
            if y < work.top {
                y = work.top + 4;
            }
            if y + TOUCHBAR_HEIGHT > work.bottom {
                y = work.bottom - TOUCHBAR_HEIGHT - 4;
            }

            unsafe {
                SetWindowPos(
                    hwnd,
                    HWND_TOPMOST,
                    x,
                    y,
                    TOUCHBAR_WIDTH,
                    TOUCHBAR_HEIGHT,
                    SWP_NOACTIVATE,
                );
                ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                InvalidateRect(hwnd, null(), 0);
            }
        });
    }

    pub fn set_enabled(enabled: bool) {
        TB_STATE.with(|cell| {
            let mut st = cell.borrow_mut();
            st.enabled = enabled;
            if !enabled && !st.hwnd.is_null() {
                unsafe { ShowWindow(st.hwnd, SW_HIDE) };
            }
        });
    }

    pub fn is_enabled() -> bool {
        TB_STATE.with(|cell| cell.borrow().enabled)
    }

    pub fn toggle_enabled() {
        let enabled = is_enabled();
        set_enabled(!enabled);
    }

    pub fn destroy() {
        TB_STATE.with(|cell| {
            let hwnd = cell.borrow().hwnd;
            if !hwnd.is_null() {
                unsafe { DestroyWindow(hwnd) };
            }
        });
    }
}

#[cfg(windows)]
pub use win::{destroy, is_enabled, on_focus, toggle_enabled};

#[cfg(not(windows))]
pub fn destroy() {}

#[cfg(not(windows))]
pub fn is_enabled() -> bool {
    false
}

#[cfg(not(windows))]
pub fn set_enabled(_enabled: bool) {}

#[cfg(not(windows))]
pub fn toggle_enabled() {}

#[cfg(not(windows))]
pub fn on_focus(_focused: bool, _caret: (i32, i32, i32, i32)) {}
