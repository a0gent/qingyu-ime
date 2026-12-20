#pragma once

#include "Globals.h"
#include <functional>

class QingyuTextService;

class EditSessionBase : public ITfEditSession {
public:
    EditSessionBase(QingyuTextService* service, ITfContext* context);
    virtual ~EditSessionBase();

    // IUnknown
    STDMETHODIMP QueryInterface(REFIID riid, void** ppvObj) override;
    STDMETHODIMP_(ULONG) AddRef() override;
    STDMETHODIMP_(ULONG) Release() override;

protected:
    QingyuTextService* m_service;
    ITfContext* m_context;
    std::atomic<long> m_refCount{1};
};

class UpdateCompositionEditSession : public EditSessionBase {
public:
    UpdateCompositionEditSession(QingyuTextService* service, ITfContext* context,
                                 std::wstring preedit, bool commit, std::wstring commitText);
    STDMETHODIMP DoEditSession(TfEditCookie ec) override;

private:
    uint64_t m_focusGeneration;
    std::wstring m_preedit;
    bool m_commit;
    std::wstring m_commitText;
};

class CancelCompositionEditSession : public EditSessionBase {
public:
    CancelCompositionEditSession(QingyuTextService* service, ITfContext* context,
                                 ITfComposition* composition);
    ~CancelCompositionEditSession() override;
    STDMETHODIMP DoEditSession(TfEditCookie ec) override;

private:
    ITfComposition* m_composition;
};

class InsertTextEditSession : public EditSessionBase {
public:
    InsertTextEditSession(QingyuTextService* service, ITfContext* context, std::wstring text);
    STDMETHODIMP DoEditSession(TfEditCookie ec) override;

private:
    std::wstring m_text;
};

class FocusUpdateEditSession : public EditSessionBase {
public:
    FocusUpdateEditSession(QingyuTextService* service, ITfContext* context, bool focused);
    STDMETHODIMP DoEditSession(TfEditCookie ec) override;

private:
    bool m_focused;
};
