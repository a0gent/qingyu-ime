#pragma once

#include "Globals.h"
#include <functional>

class CandidateWindow {
public:
    CandidateWindow();
    ~CandidateWindow();

    bool Create();
    void Destroy();

    void Update(const std::wstring& preedit,
                const std::vector<CandidateItem>& candidates,
                const std::wstring& ghostText,
                bool aiPending,
                const RECT& caretRect);
    void ShowGhostOnly(const std::wstring& ghostText, const RECT& caretRect);
    void Reposition(const RECT& caretRect);
    void Hide();

    void SetPollCallback(std::function<void()> cb);
    void StartAsyncPollTimer();
    void StopAsyncPollTimer();

    bool IsVisible() const;

private:
    static LRESULT CALLBACK WndProc(HWND hwnd, UINT msg, WPARAM wParam, LPARAM lParam);
    void OnPaint(HDC hdc);
    void ResizeAndPosition(const RECT& caretRect);
    static RECT NormalizeCaretRect(const RECT& caretRect);

    HWND m_hwnd = nullptr;
    HFONT m_font = nullptr;
    HFONT m_smallFont = nullptr;

    std::wstring m_preedit;
    std::vector<CandidateItem> m_candidates;
    std::wstring m_ghostText;
    bool m_aiPending = false;
    bool m_ghostOnly = false;
    RECT m_lastCaret = {200, 200, 202, 220};

    std::function<void()> m_pollCallback;
};
