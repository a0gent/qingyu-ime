#include "EditSession.h"
#include "TextService.h"

EditSessionBase::EditSessionBase(QingyuTextService* service, ITfContext* context)
    : m_service(service), m_context(context) {
    if (m_service) m_service->AddRef();
    if (m_context) m_context->AddRef();
}

EditSessionBase::~EditSessionBase() {
    if (m_context) m_context->Release();
    if (m_service) m_service->Release();
}

STDMETHODIMP EditSessionBase::QueryInterface(REFIID riid, void** ppvObj) {
    if (!ppvObj) return E_INVALIDARG;
    *ppvObj = nullptr;
    if (IsEqualIID(riid, IID_IUnknown) || IsEqualIID(riid, IID_ITfEditSession)) {
        *ppvObj = static_cast<ITfEditSession*>(this);
        AddRef();
        return S_OK;
    }
    return E_NOINTERFACE;
}

STDMETHODIMP_(ULONG) EditSessionBase::AddRef() {
    return (ULONG)m_refCount.fetch_add(1, std::memory_order_relaxed) + 1;
}

STDMETHODIMP_(ULONG) EditSessionBase::Release() {
    long c = m_refCount.fetch_sub(1, std::memory_order_acq_rel) - 1;
    if (c == 0) delete this;
    return (ULONG)c;
}

static void QueryCaretScreenRect(ITfContext* context, TfEditCookie ec, ITfRange* range, QingyuTextService* svc) {
    if (!context || !range || !svc) return;
    ITfContextView* view = nullptr;
    if (SUCCEEDED(context->GetActiveView(&view)) && view) {
        RECT rc = {};
        BOOL clipped = FALSE;
        if (SUCCEEDED(view->GetTextExt(ec, range, &rc, &clipped))) {
            if (rc.right > 0 || rc.bottom > 0) {
                svc->UpdateCaretRect(rc);
            }
        }
        view->Release();
    }
}

static std::wstring TakeLastWideChars(const std::wstring& s, size_t maxChars) {
    if (s.size() <= maxChars) return s;
    return s.substr(s.size() - maxChars);
}

// Reads up to ~80 characters immediately preceding the composition start (or the
// current selection when not composing) and caches them as UTF-8 surrounding
// context. Safely tolerates apps where ShiftStart/GetText fail or return nothing.
static std::string ReadSurroundingContext(ITfContext* context, TfEditCookie ec, ITfComposition* comp) {
    if (!context) return {};
    ITfRange* anchor = nullptr;

    if (comp) {
        if (SUCCEEDED(comp->GetRange(&anchor)) && anchor) {
            // anchor is the composition range; we want text before its start.
        } else {
            return {};
        }
    } else {
        TF_SELECTION sel = {};
        ULONG fetched = 0;
        if (SUCCEEDED(context->GetSelection(ec, TF_DEFAULT_SELECTION, 1, &sel, &fetched)) &&
            fetched > 0 && sel.range) {
            anchor = sel.range;
            anchor->AddRef();
        } else {
            return {};
        }
    }

    std::string result;
    ITfRange* range = nullptr;
    if (SUCCEEDED(anchor->Clone(&range)) && range) {
        range->Collapse(ec, TF_ANCHOR_START);
        LONG shifted = 0;
        range->ShiftStart(ec, -80, &shifted, nullptr);  // best effort; ignore failure

        WCHAR buf[160] = {};
        ULONG fetched = 0;
        if (SUCCEEDED(range->GetText(ec, 0, buf, 159, &fetched)) && fetched > 0) {
            std::wstring wide(buf, fetched);
            result = WideToUtf8(TakeLastWideChars(wide, 80));
        }
        range->Release();
    }
    anchor->Release();
    return result;
}

UpdateCompositionEditSession::UpdateCompositionEditSession(
    QingyuTextService* service, ITfContext* context,
    std::wstring preedit, bool commit, std::wstring commitText)
    : EditSessionBase(service, context)
    , m_focusGeneration(service->FocusGeneration())
    , m_preedit(std::move(preedit))
    , m_commit(commit)
    , m_commitText(std::move(commitText)) {}

STDMETHODIMP UpdateCompositionEditSession::DoEditSession(TfEditCookie ec) {
    if (m_focusGeneration != m_service->FocusGeneration()) return S_OK;
    ITfComposition* comp = m_service->GetComposition();

    if (!comp) {
        if (m_commit && m_commitText.empty()) return S_OK;
        ITfInsertAtSelection* insertAtSel = nullptr;
        ITfContextComposition* ctxComp = nullptr;
        if (SUCCEEDED(m_context->QueryInterface(IID_ITfInsertAtSelection, (void**)&insertAtSel)) &&
            SUCCEEDED(m_context->QueryInterface(IID_ITfContextComposition, (void**)&ctxComp))) {
            ITfRange* range = nullptr;
            if (SUCCEEDED(insertAtSel->InsertTextAtSelection(ec, TF_IAS_QUERYONLY, nullptr, 0, &range)) && range) {
                if (SUCCEEDED(ctxComp->StartComposition(ec, range, m_service, &comp)) && comp) {
                    m_service->SetComposition(comp);
                    comp->Release();
                }
                range->Release();
            }
        }
        if (insertAtSel) insertAtSel->Release();
        if (ctxComp) ctxComp->Release();
        comp = m_service->GetComposition();
    }

    if (!comp) return S_OK;

    // Refresh surrounding context from the text before the composition start.
    m_service->SetSurroundingContext(ReadSurroundingContext(m_context, ec, comp));

    ITfRange* range = nullptr;
    if (SUCCEEDED(comp->GetRange(&range)) && range) {
        const std::wstring& text = m_commit ? m_commitText : m_preedit;
        range->SetText(ec, 0, text.c_str(), (LONG)text.size());

        // Move caret to end of inserted text
        ITfRange* endRange = nullptr;
        if (SUCCEEDED(range->Clone(&endRange)) && endRange) {
            endRange->Collapse(ec, TF_ANCHOR_END);
            TF_SELECTION sel = {};
            sel.range = endRange;
            sel.style.ase = TF_AE_NONE;
            sel.style.fInterimChar = FALSE;
            m_context->SetSelection(ec, 1, &sel);
            QueryCaretScreenRect(m_context, ec, endRange, m_service);
            endRange->Release();
        }
        range->Release();
    }

    if (m_commit) {
        comp->AddRef();
        m_service->SetComposition(nullptr);
        comp->EndComposition(ec);
        comp->Release();
    }
    return S_OK;
}

CancelCompositionEditSession::CancelCompositionEditSession(
    QingyuTextService* service, ITfContext* context, ITfComposition* composition)
    : EditSessionBase(service, context), m_composition(composition) {
    m_composition->AddRef();
}

CancelCompositionEditSession::~CancelCompositionEditSession() {
    m_composition->Release();
}

STDMETHODIMP CancelCompositionEditSession::DoEditSession(TfEditCookie ec) {
    ITfRange* range = nullptr;
    if (SUCCEEDED(m_composition->GetRange(&range)) && range) {
        range->SetText(ec, 0, L"", 0);
        range->Release();
    }
    return m_composition->EndComposition(ec);
}

InsertTextEditSession::InsertTextEditSession(QingyuTextService* service, ITfContext* context, std::wstring text)
    : EditSessionBase(service, context), m_text(std::move(text)) {}

STDMETHODIMP InsertTextEditSession::DoEditSession(TfEditCookie ec) {
    // Refresh surrounding context from the text before the current selection.
    m_service->SetSurroundingContext(ReadSurroundingContext(m_context, ec, nullptr));

    ITfInsertAtSelection* insertAtSel = nullptr;
    if (SUCCEEDED(m_context->QueryInterface(IID_ITfInsertAtSelection, (void**)&insertAtSel)) && insertAtSel) {
        ITfRange* range = nullptr;
        if (SUCCEEDED(insertAtSel->InsertTextAtSelection(ec, 0, m_text.c_str(), (LONG)m_text.size(), &range)) && range) {
            range->Collapse(ec, TF_ANCHOR_END);
            TF_SELECTION sel = {};
            sel.range = range;
            sel.style.ase = TF_AE_NONE;
            sel.style.fInterimChar = FALSE;
            m_context->SetSelection(ec, 1, &sel);
            QueryCaretScreenRect(m_context, ec, range, m_service);
            range->Release();
        }
        insertAtSel->Release();
    }
    return S_OK;
}

FocusUpdateEditSession::FocusUpdateEditSession(QingyuTextService* service, ITfContext* context, bool focused)
    : EditSessionBase(service, context), m_focused(focused) {}

STDMETHODIMP FocusUpdateEditSession::DoEditSession(TfEditCookie ec) {
    // Refresh caret rect and surrounding context, then notify the daemon.
    TF_SELECTION sel = {};
    ULONG fetched = 0;
    if (SUCCEEDED(m_context->GetSelection(ec, TF_DEFAULT_SELECTION, 1, &sel, &fetched)) &&
        fetched > 0 && sel.range) {
        QueryCaretScreenRect(m_context, ec, sel.range, m_service);
        sel.range->Release();
    }

    m_service->SetSurroundingContext(ReadSurroundingContext(m_context, ec, nullptr));
    m_service->NotifyFocusState(m_focused, m_service->CaretRect());
    return S_OK;
}
