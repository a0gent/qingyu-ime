#include "TextService.h"
#include "EditSession.h"
#include <algorithm>

static std::atomic<uint32_t> g_querySeq{0};

QingyuTextService::QingyuTextService() {
    DllAddRef();
}

QingyuTextService::~QingyuTextService() {
    SetComposition(nullptr);
    m_candWnd.Destroy();
    DllRelease();
}

STDMETHODIMP QingyuTextService::QueryInterface(REFIID riid, void** ppvObj) {
    if (!ppvObj) return E_INVALIDARG;
    *ppvObj = nullptr;
    if (IsEqualIID(riid, IID_IUnknown) || IsEqualIID(riid, IID_ITfTextInputProcessor)) {
        *ppvObj = static_cast<ITfTextInputProcessor*>(this);
    } else if (IsEqualIID(riid, IID_ITfTextInputProcessorEx)) {
        *ppvObj = static_cast<ITfTextInputProcessorEx*>(this);
    } else if (IsEqualIID(riid, IID_ITfThreadMgrEventSink)) {
        *ppvObj = static_cast<ITfThreadMgrEventSink*>(this);
    } else if (IsEqualIID(riid, IID_ITfKeyEventSink)) {
        *ppvObj = static_cast<ITfKeyEventSink*>(this);
    } else if (IsEqualIID(riid, IID_ITfCompositionSink)) {
        *ppvObj = static_cast<ITfCompositionSink*>(this);
    } else {
        return E_NOINTERFACE;
    }
    AddRef();
    return S_OK;
}

STDMETHODIMP_(ULONG) QingyuTextService::AddRef() {
    return (ULONG)m_refCount.fetch_add(1, std::memory_order_relaxed) + 1;
}

STDMETHODIMP_(ULONG) QingyuTextService::Release() {
    long c = m_refCount.fetch_sub(1, std::memory_order_acq_rel) - 1;
    if (c == 0) delete this;
    return (ULONG)c;
}

STDMETHODIMP QingyuTextService::Activate(ITfThreadMgr* ptim, TfClientId tid) {
    return ActivateEx(ptim, tid, 0);
}

STDMETHODIMP QingyuTextService::ActivateEx(ITfThreadMgr* ptim, TfClientId tid, DWORD) {
    m_threadMgr = ptim;
    if (m_threadMgr) m_threadMgr->AddRef();
    m_clientId = tid;

    ITfSource* source = nullptr;
    if (m_threadMgr && SUCCEEDED(m_threadMgr->QueryInterface(IID_ITfSource, (void**)&source)) && source) {
        source->AdviseSink(IID_ITfThreadMgrEventSink, static_cast<ITfThreadMgrEventSink*>(this), &m_threadMgrSinkCookie);
        source->Release();
    }

    ITfKeystrokeMgr* keyMgr = nullptr;
    if (m_threadMgr && SUCCEEDED(m_threadMgr->QueryInterface(IID_ITfKeystrokeMgr, (void**)&keyMgr)) && keyMgr) {
        keyMgr->AdviseKeyEventSink(m_clientId, static_cast<ITfKeyEventSink*>(this), TRUE);
        keyMgr->Release();
    }

    m_candWnd.Create();
    m_candWnd.SetPollCallback([this]() { PollAsyncFromDaemon(); });
    return S_OK;
}

STDMETHODIMP QingyuTextService::Deactivate() {
    NotifyFocusState(false, m_caretRect);
    CancelOnFocusLoss();
    m_candWnd.Destroy();

    if (m_threadMgr) {
        ITfKeystrokeMgr* keyMgr = nullptr;
        if (SUCCEEDED(m_threadMgr->QueryInterface(IID_ITfKeystrokeMgr, (void**)&keyMgr)) && keyMgr) {
            keyMgr->UnadviseKeyEventSink(m_clientId);
            keyMgr->Release();
        }
        if (m_threadMgrSinkCookie != TF_INVALID_COOKIE) {
            ITfSource* source = nullptr;
            if (SUCCEEDED(m_threadMgr->QueryInterface(IID_ITfSource, (void**)&source)) && source) {
                source->UnadviseSink(m_threadMgrSinkCookie);
                source->Release();
            }
            m_threadMgrSinkCookie = TF_INVALID_COOKIE;
        }
        m_threadMgr->Release();
        m_threadMgr = nullptr;
    }
    m_clientId = TF_CLIENTID_NULL;
    return S_OK;
}

STDMETHODIMP QingyuTextService::OnSetFocus(ITfDocumentMgr* pdimFocus, ITfDocumentMgr*) {
    if (pdimFocus) {
        // Editable TSF document gained focus: refresh caret/context and notify daemon.
        ITfContext* pic = nullptr;
        if (SUCCEEDED(pdimFocus->GetTop(&pic)) && pic) {
            RequestFocusState(true, pic);
            pic->Release();
        } else {
            NotifyFocusState(true, m_caretRect);
        }
    } else {
        NotifyFocusState(false, m_caretRect);
        CancelOnFocusLoss();
    }
    return S_OK;
}

STDMETHODIMP QingyuTextService::OnSetFocus(BOOL fForeground) {
    if (fForeground) {
        ITfDocumentMgr* pdim = nullptr;
        if (m_threadMgr && SUCCEEDED(m_threadMgr->GetFocus(&pdim)) && pdim) {
            ITfContext* pic = nullptr;
            if (SUCCEEDED(pdim->GetTop(&pic)) && pic) {
                RequestFocusState(true, pic);
                pic->Release();
            }
            pdim->Release();
        }
    } else {
        NotifyFocusState(false, m_caretRect);
        CancelOnFocusLoss();
    }
    return S_OK;
}

STDMETHODIMP QingyuTextService::OnCompositionTerminated(TfEditCookie ecWrite, ITfComposition* composition) {
    if (composition != m_composition) return S_OK;
    ITfRange* range = nullptr;
    if (SUCCEEDED(composition->GetRange(&range)) && range) {
        range->SetText(ecWrite, 0, L"", 0);
        range->Release();
    }
    SetComposition(nullptr);
    ++m_focusGeneration;
    ResetInput();
    return S_OK;
}

void QingyuTextService::SetComposition(ITfComposition* comp) {
    if (comp) comp->AddRef();
    if (m_composition) m_composition->Release();
    m_composition = comp;
}

void QingyuTextService::ResetInput() {
    m_pinyin.clear();
    m_preedit.clear();
    m_candidates.clear();
    m_ghostText.clear();
    m_page = 0;
    m_pendingAsyncSeq = 0;
    m_pendingIsGhost = false;
    m_candWnd.Hide();
}

void QingyuTextService::CancelOnFocusLoss() {
    ++m_focusGeneration;
    ResetInput();

    if (!m_composition) return;
    ITfRange* range = nullptr;
    ITfContext* context = nullptr;
    if (SUCCEEDED(m_composition->GetRange(&range)) && range) {
        range->GetContext(&context);
        range->Release();
    }
    if (context) {
        auto* session = new CancelCompositionEditSession(this, context, m_composition);
        SetComposition(nullptr);
        HRESULT hrSession = S_OK;
        context->RequestEditSession(m_clientId, session, TF_ES_ASYNCDONTCARE | TF_ES_READWRITE, &hrSession);
        session->Release();
        context->Release();
    }
}

void QingyuTextService::UpdateCaretRect(const RECT& rc) {
    m_caretRect = rc;
    if (m_candWnd.IsVisible()) {
        m_candWnd.Reposition(rc);
    }
}

void QingyuTextService::SetSurroundingContext(const std::string& utf8) {
    m_surrounding = utf8;
}

void QingyuTextService::NotifyFocusState(bool focused, const RECT& caret) {
    m_pipe.SendFocusState(focused, caret);
}

void QingyuTextService::RequestFocusState(bool focused, ITfContext* context) {
    auto* session = new FocusUpdateEditSession(this, context, focused);
    HRESULT hrSession = S_OK;
    context->RequestEditSession(m_clientId, session, TF_ES_ASYNCDONTCARE | TF_ES_READWRITE, &hrSession);
    session->Release();
}

static bool IsModifierPressed() {
    return (GetKeyState(VK_CONTROL) & 0x8000) != 0 || (GetKeyState(VK_MENU) & 0x8000) != 0;
}

static bool IsShiftPressed() {
    return (GetKeyState(VK_SHIFT) & 0x8000) != 0;
}

static bool IsCtrlPunctToggle(WPARAM wParam) {
    bool ctrl = (GetKeyState(VK_CONTROL) & 0x8000) != 0;
    bool alt = (GetKeyState(VK_MENU) & 0x8000) != 0;
    bool shift = IsShiftPressed();
    return ctrl && !alt && !shift && wParam == VK_OEM_PERIOD;
}

bool QingyuTextService::TryMapChinesePunctuation(WPARAM wParam, bool shift, bool toggleQuotes, std::wstring& out) {
    if (!m_chineseMode || !m_chinesePunct) return false;
    switch (wParam) {
    case VK_OEM_COMMA:
        out = shift ? L"\u300A" : L"\uFF0C"; // 《 or ，
        return true;
    case VK_OEM_PERIOD:
        out = shift ? L"\u300B" : L"\u3002"; // 》 or 。
        return true;
    case VK_OEM_2: // / or ?
        if (!shift) return false;            // keep '/' for paths/URLs
        out = L"\uFF1F";                     // ？
        return true;
    case VK_OEM_1: // ; or :
        out = shift ? L"\uFF1A" : L"\uFF1B"; // ： or ；
        return true;
    case VK_OEM_7: // ' or "
        if (shift) {
            out = m_openDoubleQuote ? L"\u201C" : L"\u201D"; // “ or ”
            if (toggleQuotes) m_openDoubleQuote = !m_openDoubleQuote;
        } else {
            out = m_openSingleQuote ? L"\u2018" : L"\u2019"; // ‘ or ’
            if (toggleQuotes) m_openSingleQuote = !m_openSingleQuote;
        }
        return true;
    case VK_OEM_4: // [ or {
        out = shift ? L"\uFF5B" : L"\u3010"; // ｛ or 【
        return true;
    case VK_OEM_6: // ] or }
        out = shift ? L"\uFF5D" : L"\u3011"; // ｝ or 】
        return true;
    case VK_OEM_5: // \ or |
        if (shift) return false;
        out = L"\u3001";                     // 、
        return true;
    case VK_OEM_3: // ` or ~
        out = shift ? L"\uFF5E" : L"\u00B7"; // ～ or ·
        return true;
    case VK_OEM_MINUS: // - or _
        if (!shift) return false;
        out = L"\u2014\u2014";               // ——
        return true;
    case '1':
        if (!shift) return false;
        out = L"\uFF01";                     // ！
        return true;
    case '4':
        if (!shift) return false;
        out = L"\uFFE5";                     // ￥
        return true;
    case '6':
        if (!shift) return false;
        out = L"\u2026\u2026";               // ……
        return true;
    case '9':
        if (!shift) return false;
        out = L"\uFF08";                     // （
        return true;
    case '0':
        if (!shift) return false;
        out = L"\uFF09";                     // ）
        return true;
    default:
        return false;
    }
}

STDMETHODIMP QingyuTextService::OnTestKeyDown(ITfContext*, WPARAM wParam, LPARAM, BOOL* pfEaten) {
    *pfEaten = FALSE;

    // Ctrl + . toggles Chinese/English punctuation while in Chinese mode
    if (m_chineseMode && IsCtrlPunctToggle(wParam)) {
        m_shiftDownAlone = false;
        *pfEaten = TRUE;
        return S_OK;
    }

    if (IsModifierPressed()) return S_OK;

    if (wParam == VK_SHIFT) {
        m_shiftDownAlone = true;
        return S_OK;
    }
    m_shiftDownAlone = false;

    if (!m_chineseMode) return S_OK;

    const bool shift = IsShiftPressed();

    // Tab accepts active ghost text when not composing
    if (!IsComposing() && !m_ghostText.empty() && wParam == VK_TAB) {
        *pfEaten = TRUE;
        return S_OK;
    }

    // Letters A-Z start or continue composition (only without Shift, or with Shift when composing)
    if (wParam >= 'A' && wParam <= 'Z' && (!shift || IsComposing())) {
        *pfEaten = TRUE;
        return S_OK;
    }

    if (IsComposing()) {
        if (wParam == VK_BACK || wParam == VK_SPACE || wParam == VK_RETURN || wParam == VK_ESCAPE ||
            (!shift && (wParam == VK_OEM_7 || wParam == VK_OEM_MINUS || wParam == VK_OEM_PLUS ||
                        wParam == VK_OEM_COMMA || wParam == VK_OEM_PERIOD ||
                        (wParam >= '1' && wParam <= '5')))) {
            *pfEaten = TRUE;
            return S_OK;
        }
    }

    std::wstring punct;
    if (TryMapChinesePunctuation(wParam, shift, false, punct)) {
        *pfEaten = TRUE;
    }
    return S_OK;
}

STDMETHODIMP QingyuTextService::OnKeyDown(ITfContext* pic, WPARAM wParam, LPARAM, BOOL* pfEaten) {
    *pfEaten = FALSE;

    if (m_chineseMode && IsCtrlPunctToggle(wParam)) {
        m_chinesePunct = !m_chinesePunct;
        *pfEaten = TRUE;
        return S_OK;
    }

    if (IsModifierPressed() || !m_chineseMode) return S_OK;

    const bool shift = IsShiftPressed();

    // Accept ghost text on Tab
    if (!IsComposing() && !m_ghostText.empty() && wParam == VK_TAB) {
        *pfEaten = TRUE;
        AcceptGhostText(pic);
        return S_OK;
    }

    // Any other non-composing key dismisses ghost text
    if (!IsComposing() && !m_ghostText.empty()) {
        m_ghostText.clear();
        m_candWnd.Hide();
    }

    if (wParam >= 'A' && wParam <= 'Z' && (!shift || IsComposing())) {
        *pfEaten = TRUE;
        char ch = (char)('a' + (wParam - 'A'));
        m_pinyin.push_back(ch);
        m_page = 0;
        QueryAndRefresh(pic);
        return S_OK;
    }

    if (!IsComposing()) {
        std::wstring punct;
        if (TryMapChinesePunctuation(wParam, shift, true, punct)) {
            *pfEaten = TRUE;
            InsertDirectText(pic, punct);
        }
        return S_OK;
    }

    *pfEaten = TRUE;
    if (!shift && wParam == VK_OEM_7) {
        m_pinyin.push_back('\'');
        m_page = 0;
        QueryAndRefresh(pic);
    } else if (wParam == VK_BACK) {
        if (!m_pinyin.empty()) m_pinyin.pop_back();
        m_page = 0;
        if (m_pinyin.empty()) {
            CancelComposition(pic);
        } else {
            QueryAndRefresh(pic);
        }
    } else if (wParam == VK_ESCAPE) {
        CancelComposition(pic);
    } else if (wParam == VK_SPACE) {
        CommitCandidate(pic, 0);
    } else if (!shift && wParam >= '1' && wParam <= '5') {
        CommitCandidate(pic, (size_t)(wParam - '1'));
    } else if (wParam == VK_RETURN) {
        CommitRaw(pic);
    } else if (!shift && (wParam == VK_OEM_MINUS || wParam == VK_OEM_COMMA)) {
        if (m_page > 0) {
            m_page--;
            QueryAndRefresh(pic);
        }
    } else if (!shift && (wParam == VK_OEM_PLUS || wParam == VK_OEM_PERIOD)) {
        m_page++;
        QueryAndRefresh(pic);
    } else {
        std::wstring punct;
        if (TryMapChinesePunctuation(wParam, shift, true, punct)) {
            CommitCandidateWithSuffix(pic, 0, punct);
        } else {
            *pfEaten = FALSE;
        }
    }
    return S_OK;
}

STDMETHODIMP QingyuTextService::OnTestKeyUp(ITfContext*, WPARAM wParam, LPARAM, BOOL* pfEaten) {
    *pfEaten = FALSE;
    if (wParam == VK_SHIFT && m_shiftDownAlone && !IsComposing()) {
        *pfEaten = TRUE;
    }
    return S_OK;
}

STDMETHODIMP QingyuTextService::OnKeyUp(ITfContext*, WPARAM wParam, LPARAM, BOOL* pfEaten) {
    *pfEaten = FALSE;
    if (wParam == VK_SHIFT && m_shiftDownAlone && !IsComposing()) {
        m_shiftDownAlone = false;
        m_chineseMode = !m_chineseMode;
        m_ghostText.clear();
        m_candWnd.Hide();
        *pfEaten = TRUE;
    }
    return S_OK;
}

void QingyuTextService::QueryAndRefresh(ITfContext* pic) {
    uint64_t seq = (uint64_t{GetCurrentProcessId()} << 32) | ++g_querySeq;
    QueryReply reply;
    if (m_pipe.Query(seq, m_pinyin, m_surrounding, m_page, 5, reply)) {
        m_preedit = reply.preedit.empty() ? Utf8ToWide(m_pinyin) : reply.preedit;
        m_candidates = std::move(reply.candidates);
        m_pendingAsyncSeq = reply.ai_pending ? seq : 0;
        m_pendingIsGhost = false;
    } else {
        m_preedit = Utf8ToWide(m_pinyin);
        m_candidates.clear();
        m_candidates.push_back({m_preedit, L"offline", false});
        m_pendingAsyncSeq = 0;
    }

    auto* es = new UpdateCompositionEditSession(this, pic, m_preedit, false, L"");
    HRESULT hrSession = S_OK;
    pic->RequestEditSession(m_clientId, es, TF_ES_ASYNCDONTCARE | TF_ES_READWRITE, &hrSession);
    es->Release();

    m_candWnd.Update(m_preedit, m_candidates, L"", m_pendingAsyncSeq != 0, m_caretRect);
    if (m_pendingAsyncSeq != 0) {
        m_candWnd.StartAsyncPollTimer();
    } else {
        m_candWnd.StopAsyncPollTimer();
    }
}

void QingyuTextService::CommitCandidate(ITfContext* pic, size_t index) {
    CommitCandidateWithSuffix(pic, index, L"");
}

void QingyuTextService::CommitCandidateWithSuffix(ITfContext* pic, size_t index, const std::wstring& suffix) {
    std::wstring text;
    if (index < m_candidates.size()) {
        text = m_candidates[index].text;
    } else if (!m_candidates.empty()) {
        text = m_candidates[0].text;
    } else {
        text = Utf8ToWide(m_pinyin);
    }

    std::string rawPy = m_pinyin;
    std::wstring fullCommit = text + suffix;
    ResetInput();

    auto* es = new UpdateCompositionEditSession(this, pic, L"", true, fullCommit);
    HRESULT hrSession = S_OK;
    pic->RequestEditSession(m_clientId, es, TF_ES_ASYNCDONTCARE | TF_ES_READWRITE, &hrSession);
    es->Release();

    uint64_t commitSeq = 0;
    bool aiPending = false;
    // Record user dict with the pure candidate text (without trailing punctuation),
    // and only request ghost text when not ending with punctuation or still pass full text.
    if (m_pipe.Commit(rawPy, text, m_surrounding, commitSeq, aiPending) && aiPending && suffix.empty()) {
        m_pendingAsyncSeq = commitSeq;
        m_pendingIsGhost = true;
        m_candWnd.StartAsyncPollTimer();
    }
}

void QingyuTextService::InsertDirectText(ITfContext* pic, const std::wstring& text) {
    if (text.empty()) return;
    auto* es = new InsertTextEditSession(this, pic, text);
    HRESULT hrSession = S_OK;
    pic->RequestEditSession(m_clientId, es, TF_ES_ASYNCDONTCARE | TF_ES_READWRITE, &hrSession);
    es->Release();
}

void QingyuTextService::CommitRaw(ITfContext* pic) {
    std::wstring text = Utf8ToWide(m_pinyin);
    ResetInput();

    auto* es = new UpdateCompositionEditSession(this, pic, L"", true, text);
    HRESULT hrSession = S_OK;
    pic->RequestEditSession(m_clientId, es, TF_ES_ASYNCDONTCARE | TF_ES_READWRITE, &hrSession);
    es->Release();
}

void QingyuTextService::CancelComposition(ITfContext* pic) {
    ResetInput();

    auto* es = new UpdateCompositionEditSession(this, pic, L"", true, L"");
    HRESULT hrSession = S_OK;
    pic->RequestEditSession(m_clientId, es, TF_ES_ASYNCDONTCARE | TF_ES_READWRITE, &hrSession);
    es->Release();
}

void QingyuTextService::AcceptGhostText(ITfContext* pic) {
    std::wstring ghost = m_ghostText;
    m_ghostText.clear();
    m_candWnd.Hide();
    if (ghost.empty()) return;

    auto* es = new InsertTextEditSession(this, pic, ghost);
    HRESULT hrSession = S_OK;
    pic->RequestEditSession(m_clientId, es, TF_ES_ASYNCDONTCARE | TF_ES_READWRITE, &hrSession);
    es->Release();

    uint64_t commitSeq = 0;
    bool aiPending = false;
    if (m_pipe.Commit("", ghost, m_surrounding, commitSeq, aiPending) && aiPending) {
        m_pendingAsyncSeq = commitSeq;
        m_pendingIsGhost = true;
        m_candWnd.StartAsyncPollTimer();
    }
}

void QingyuTextService::PollAsyncFromDaemon() {
    if (m_pendingAsyncSeq == 0) {
        m_candWnd.StopAsyncPollTimer();
        return;
    }

    AsyncReply reply;
    if (!m_pipe.PollAsync(m_pendingAsyncSeq, reply)) {
        m_candWnd.StopAsyncPollTimer();
        m_pendingAsyncSeq = 0;
        return;
    }
    if (!reply.ready) return;

    m_candWnd.StopAsyncPollTimer();
    m_pendingAsyncSeq = 0;

    if (m_pendingIsGhost) {
        if (!IsComposing() && !reply.ghost_text.empty()) {
            m_ghostText = reply.ghost_text;
            m_candWnd.ShowGhostOnly(m_ghostText, m_caretRect);
        }
    } else if (IsComposing()) {
        if (reply.has_ai_candidate && !reply.ai_candidate.text.empty()) {
            m_candidates.erase(std::remove_if(m_candidates.begin(), m_candidates.end(),
                [&](const CandidateItem& item) { return item.text == reply.ai_candidate.text; }),
                m_candidates.end());
            m_candidates.insert(m_candidates.begin(), reply.ai_candidate);
            if (m_candidates.size() > 5) m_candidates.resize(5);
        }
        m_candWnd.Update(m_preedit, m_candidates, L"", false, m_caretRect);
    }
}
