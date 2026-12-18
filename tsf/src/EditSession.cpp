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
