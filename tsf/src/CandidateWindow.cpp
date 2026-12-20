#include "CandidateWindow.h"
#include <algorithm>

static const wchar_t* kCandWndClass = L"QingyuIMECandidateWnd";
static constexpr UINT_PTR kAsyncPollTimerId = 101;
static bool g_classRegistered = false;

CandidateWindow::CandidateWindow() = default;

CandidateWindow::~CandidateWindow() {
    Destroy();
}

bool CandidateWindow::Create() {
    if (m_hwnd) return true;

    if (!g_classRegistered) {
        WNDCLASSEXW wc = {};
        wc.cbSize = sizeof(wc);
        wc.style = CS_HREDRAW | CS_VREDRAW | CS_DROPSHADOW;
        wc.lpfnWndProc = WndProc;
        wc.hInstance = g_hInst;
        wc.hCursor = LoadCursorW(nullptr, IDC_ARROW);
        wc.hbrBackground = nullptr;
        wc.lpszClassName = kCandWndClass;
        if (RegisterClassExW(&wc) || GetLastError() == ERROR_CLASS_ALREADY_EXISTS) {
            g_classRegistered = true;
        }
    }

    m_hwnd = CreateWindowExW(
        WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
        kCandWndClass,
        L"",
        WS_POPUP,
        0, 0, 260, 64,
        nullptr, nullptr, g_hInst, this);

    if (!m_hwnd) return false;

    m_font = CreateFontW(-16, 0, 0, 0, FW_NORMAL, FALSE, FALSE, FALSE,
                         DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS,
                         CLEARTYPE_QUALITY, DEFAULT_PITCH | FF_SWISS, L"Microsoft YaHei UI");
    m_smallFont = CreateFontW(-13, 0, 0, 0, FW_NORMAL, FALSE, FALSE, FALSE,
                              DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS,
                              CLEARTYPE_QUALITY, DEFAULT_PITCH | FF_SWISS, L"Microsoft YaHei UI");
    return true;
}

void CandidateWindow::Destroy() {
    StopAsyncPollTimer();
    if (m_hwnd) {
        DestroyWindow(m_hwnd);
        m_hwnd = nullptr;
    }
    if (m_font) { DeleteObject(m_font); m_font = nullptr; }
    if (m_smallFont) { DeleteObject(m_smallFont); m_smallFont = nullptr; }
}

void CandidateWindow::SetPollCallback(std::function<void()> cb) {
    m_pollCallback = std::move(cb);
}

void CandidateWindow::StartAsyncPollTimer() {
    if (m_hwnd) {
        SetTimer(m_hwnd, kAsyncPollTimerId, 110, nullptr);
    }
}

void CandidateWindow::StopAsyncPollTimer() {
    if (m_hwnd) {
        KillTimer(m_hwnd, kAsyncPollTimerId);
    }
}

bool CandidateWindow::IsVisible() const {
    return m_hwnd && IsWindowVisible(m_hwnd);
}

void CandidateWindow::Update(const std::wstring& preedit,
                             const std::vector<CandidateItem>& candidates,
                             const std::wstring& ghostText,
                             bool aiPending,
                             const RECT& caretRect) {
    if (!m_hwnd && !Create()) return;
    m_preedit = preedit;
    m_candidates = candidates;
    m_ghostText = ghostText;
    m_aiPending = aiPending;
    m_ghostOnly = false;
    m_lastCaret = caretRect;

    ResizeAndPosition(caretRect);
    ShowWindow(m_hwnd, SW_SHOWNOACTIVATE);
    InvalidateRect(m_hwnd, nullptr, TRUE);
}

void CandidateWindow::ShowGhostOnly(const std::wstring& ghostText, const RECT& caretRect) {
    if (ghostText.empty()) {
        Hide();
        return;
    }
    if (!m_hwnd && !Create()) return;
    m_preedit.clear();
    m_candidates.clear();
    m_ghostText = ghostText;
    m_aiPending = false;
    m_ghostOnly = true;
    m_lastCaret = caretRect;

    ResizeAndPosition(caretRect);
    ShowWindow(m_hwnd, SW_SHOWNOACTIVATE);
    InvalidateRect(m_hwnd, nullptr, TRUE);
}

void CandidateWindow::Reposition(const RECT& caretRect) {
    if (!m_hwnd || !IsWindowVisible(m_hwnd)) return;
    m_lastCaret = caretRect;
    ResizeAndPosition(caretRect);
}

void CandidateWindow::Hide() {
    StopAsyncPollTimer();
    if (m_hwnd) {
        ShowWindow(m_hwnd, SW_HIDE);
    }
}

RECT CandidateWindow::NormalizeCaretRect(const RECT& caretRect) {
    RECT rc = caretRect;

    // Some apps (Electron/Chromium/QQ) return zero-height or degenerate carets.
    if (rc.bottom <= rc.top) {
        rc.bottom = rc.top + 24;
    }
    if (rc.right <= rc.left) {
        rc.right = rc.left + 2;
    }

    // A completely zero rect would make the popup jump to (0,0). Fall back to
    // the GUI thread's caret rect or, failing that, the mouse cursor.
    if (rc.left == 0 && rc.top == 0 && rc.right == 0 && rc.bottom == 0) {
        GUITHREADINFO gti = {};
        gti.cbSize = sizeof(gti);
        if (GetGUIThreadInfo(0, &gti) && (gti.rcCaret.right > 0 || gti.rcCaret.bottom > 0)) {
            rc = gti.rcCaret;
            if (rc.bottom <= rc.top) rc.bottom = rc.top + 24;
            if (rc.right <= rc.left) rc.right = rc.left + 2;
        } else {
            POINT pt = {};
            if (GetCursorPos(&pt)) {
                rc.left = pt.x;
                rc.top = pt.y;
                rc.right = pt.x + 2;
                rc.bottom = pt.y + 24;
            } else {
                rc = {100, 100, 102, 124};
            }
        }
    }
    return rc;
}

void CandidateWindow::ResizeAndPosition(const RECT& caretRectIn) {
    RECT caret = NormalizeCaretRect(caretRectIn);

    HDC hdc = GetDC(m_hwnd);
    HFONT oldFont = (HFONT)SelectObject(hdc, m_font);

    int width = 180;
    int height = 36;

    if (m_ghostOnly) {
        std::wstring line = L"Tab ⇢ " + m_ghostText;
        SIZE sz = {};
        GetTextExtentPoint32W(hdc, line.c_str(), (int)line.size(), &sz);
        width = std::clamp((int)sz.cx + 24, 120, 480);
        height = 34;
    } else {
        std::wstring candLine;
        for (size_t i = 0; i < m_candidates.size(); ++i) {
            if (i > 0) candLine += L"   ";
            candLine += std::to_wstring(i + 1) + L".";
            if (m_candidates[i].is_ai) candLine += L"✦";
            candLine += m_candidates[i].text;
        }
        SIZE szPre = {}, szCand = {};
        GetTextExtentPoint32W(hdc, m_preedit.c_str(), (int)m_preedit.size(), &szPre);
        GetTextExtentPoint32W(hdc, candLine.c_str(), (int)candLine.size(), &szCand);
        width = std::clamp((int)std::max(szPre.cx + 80, szCand.cx + 28), 200, 620);
        height = 66;
    }

    SelectObject(hdc, oldFont);
    ReleaseDC(m_hwnd, hdc);

    // Strict line-avoidance placement for BOTH the candidate box and the
    // Tab ghost popup: default strictly below the caret line, flip strictly
    // above when there is no room below. This never covers the typed text.
    int x = caret.left;
    int y = caret.bottom + 8;

    POINT pt = {x, y};
    HMONITOR hMon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
    MONITORINFO mi = {sizeof(mi)};
    if (GetMonitorInfoW(hMon, &mi)) {
        if (y + height > mi.rcWork.bottom) {
            y = caret.top - height - 8;
        }
        if (y < mi.rcWork.top) {
            y = mi.rcWork.bottom - height - 8;
        }
        if (x + width > mi.rcWork.right) x = mi.rcWork.right - width - 8;
        if (x < mi.rcWork.left) x = mi.rcWork.left + 8;
    }

    SetWindowPos(m_hwnd, HWND_TOPMOST, x, y, width, height, SWP_NOACTIVATE);
}

void CandidateWindow::OnPaint(HDC hdc) {
    RECT rc = {};
    GetClientRect(m_hwnd, &rc);

    // Clean modern light-card palette
    HBRUSH bgBrush = CreateSolidBrush(m_ghostOnly ? RGB(246, 248, 252) : RGB(255, 255, 255));
    HPEN borderPen = CreatePen(PS_SOLID, 1, m_ghostOnly ? RGB(205, 214, 228) : RGB(218, 222, 230));
    HGDIOBJ oldBrush = SelectObject(hdc, bgBrush);
    HGDIOBJ oldPen = SelectObject(hdc, borderPen);
    Rectangle(hdc, rc.left, rc.top, rc.right, rc.bottom);
    SelectObject(hdc, oldBrush);
    SelectObject(hdc, oldPen);
    DeleteObject(bgBrush);
    DeleteObject(borderPen);

    SetBkMode(hdc, TRANSPARENT);

    if (m_ghostOnly) {
        HFONT oldFont = (HFONT)SelectObject(hdc, m_font);
        SetTextColor(hdc, RGB(115, 128, 148));
        std::wstring line = L"Tab ⇢ " + m_ghostText;
        RECT tr = {10, 6, rc.right - 10, rc.bottom - 4};
        DrawTextW(hdc, line.c_str(), (int)line.size(), &tr, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
        SelectObject(hdc, oldFont);
        return;
    }

    // Top row: preedit + AI indicator
    HFONT oldFont = (HFONT)SelectObject(hdc, m_smallFont);
    SetTextColor(hdc, RGB(45, 108, 223));
    RECT preRc = {12, 6, rc.right - 12, 28};
    std::wstring header = m_preedit;
    if (m_aiPending) header += L"  ···";
    DrawTextW(hdc, header.c_str(), (int)header.size(), &preRc, DT_LEFT | DT_VCENTER | DT_SINGLELINE);

    // Bottom row: candidates
    SelectObject(hdc, m_font);
    int curX = 12;
    int topY = 32;
    for (size_t i = 0; i < m_candidates.size(); ++i) {
        const auto& c = m_candidates[i];
        std::wstring item = std::to_wstring(i + 1) + L".";
        if (c.is_ai) item += L"✦";
        item += c.text;

        if (i == 0) {
            SetTextColor(hdc, c.is_ai ? RGB(130, 60, 210) : RGB(20, 24, 31));
        } else {
            SetTextColor(hdc, RGB(70, 78, 92));
        }

        SIZE sz = {};
        GetTextExtentPoint32W(hdc, item.c_str(), (int)item.size(), &sz);
        RECT itemRc = {curX, topY, curX + sz.cx + 4, rc.bottom - 6};
        DrawTextW(hdc, item.c_str(), (int)item.size(), &itemRc, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
        curX += sz.cx + 16;
    }
    SelectObject(hdc, oldFont);
}

LRESULT CALLBACK CandidateWindow::WndProc(HWND hwnd, UINT msg, WPARAM wParam, LPARAM lParam) {
    CandidateWindow* self = nullptr;
    if (msg == WM_NCCREATE) {
        auto* cs = reinterpret_cast<CREATESTRUCTW*>(lParam);
        self = reinterpret_cast<CandidateWindow*>(cs->lpCreateParams);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, reinterpret_cast<LONG_PTR>(self));
    } else {
        self = reinterpret_cast<CandidateWindow*>(GetWindowLongPtrW(hwnd, GWLP_USERDATA));
    }

    switch (msg) {
        case WM_PAINT: {
            PAINTSTRUCT ps;
            HDC hdc = BeginPaint(hwnd, &ps);
            if (self) self->OnPaint(hdc);
            EndPaint(hwnd, &ps);
            return 0;
        }
        case WM_TIMER:
            if (wParam == kAsyncPollTimerId && self && self->m_pollCallback) {
                self->m_pollCallback();
            }
            return 0;
        case WM_MOUSEACTIVATE:
            return MA_NOACTIVATE;
        default:
            return DefWindowProcW(hwnd, msg, wParam, lParam);
    }
}
