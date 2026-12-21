#pragma once

#include "Globals.h"
#include "PipeClient.h"
#include "CandidateWindow.h"
#include <memory>

class QingyuTextService
    : public ITfTextInputProcessorEx
    , public ITfThreadMgrEventSink
    , public ITfKeyEventSink
    , public ITfCompositionSink {
public:
    QingyuTextService();
    ~QingyuTextService();

    // IUnknown
    STDMETHODIMP QueryInterface(REFIID riid, void** ppvObj) override;
    STDMETHODIMP_(ULONG) AddRef() override;
    STDMETHODIMP_(ULONG) Release() override;

    // ITfTextInputProcessor
    STDMETHODIMP Activate(ITfThreadMgr* ptim, TfClientId tid) override;
    STDMETHODIMP Deactivate() override;

    // ITfTextInputProcessorEx
    STDMETHODIMP ActivateEx(ITfThreadMgr* ptim, TfClientId tid, DWORD dwFlags) override;

    // ITfThreadMgrEventSink
    STDMETHODIMP OnInitDocumentMgr(ITfDocumentMgr* pdim) override { return S_OK; }
    STDMETHODIMP OnUninitDocumentMgr(ITfDocumentMgr* pdim) override { return S_OK; }
    STDMETHODIMP OnSetFocus(ITfDocumentMgr* pdimFocus, ITfDocumentMgr* pdimPrevFocus) override;
    STDMETHODIMP OnPushContext(ITfContext* pic) override { return S_OK; }
    STDMETHODIMP OnPopContext(ITfContext* pic) override { return S_OK; }

    // ITfKeyEventSink
    STDMETHODIMP OnSetFocus(BOOL fForeground) override;
    STDMETHODIMP OnTestKeyDown(ITfContext* pic, WPARAM wParam, LPARAM lParam, BOOL* pfEaten) override;
    STDMETHODIMP OnKeyDown(ITfContext* pic, WPARAM wParam, LPARAM lParam, BOOL* pfEaten) override;
    STDMETHODIMP OnTestKeyUp(ITfContext* pic, WPARAM wParam, LPARAM lParam, BOOL* pfEaten) override;
    STDMETHODIMP OnKeyUp(ITfContext* pic, WPARAM wParam, LPARAM lParam, BOOL* pfEaten) override;
    STDMETHODIMP OnPreservedKey(ITfContext* pic, REFGUID rguid, BOOL* pfEaten) override {
        *pfEaten = FALSE;
        return S_OK;
    }

    // ITfCompositionSink
    STDMETHODIMP OnCompositionTerminated(TfEditCookie ecWrite, ITfComposition* pComposition) override;

    // Helpers used by EditSession
    ITfComposition* GetComposition() const { return m_composition; }
    void SetComposition(ITfComposition* comp);
    void UpdateCaretRect(const RECT& rc);
    void SetSurroundingContext(const std::string& utf8);
    const std::string& SurroundingContext() const { return m_surrounding; }
    const RECT& CaretRect() const { return m_caretRect; }
    void NotifyFocusState(bool focused, const RECT& caret);
    uint64_t FocusGeneration() const { return m_focusGeneration; }

private:
    bool IsComposing() const { return !m_pinyin.empty(); }
    void QueryAndRefresh(ITfContext* pic);
    void CommitCandidate(ITfContext* pic, size_t index);
    void CommitCandidateWithSuffix(ITfContext* pic, size_t index, const std::wstring& suffix);
    void InsertDirectText(ITfContext* pic, const std::wstring& text);
    bool TryMapChinesePunctuation(WPARAM wParam, bool shift, bool toggleQuotes, std::wstring& out);
    void CommitRaw(ITfContext* pic);
    void CancelComposition(ITfContext* pic);
    void CancelOnFocusLoss();
    void ResetInput();
    void AcceptGhostText(ITfContext* pic);
    void PollAsyncFromDaemon();
    void RequestFocusState(bool focused, ITfContext* context);

    std::atomic<long> m_refCount{1};
    ITfThreadMgr* m_threadMgr = nullptr;
    TfClientId m_clientId = TF_CLIENTID_NULL;
    DWORD m_threadMgrSinkCookie = TF_INVALID_COOKIE;
    ITfComposition* m_composition = nullptr;

    PipeClient m_pipe;
    CandidateWindow m_candWnd;

    bool m_chineseMode = true;
    bool m_chinesePunct = true;
    bool m_openDoubleQuote = true;
    bool m_openSingleQuote = true;
    bool m_shiftDownAlone = false;

    std::string m_pinyin;
    size_t m_page = 0;
    uint64_t m_focusGeneration = 0;
    uint64_t m_pendingAsyncSeq = 0;
    bool m_pendingIsGhost = false;

    std::wstring m_preedit;
    std::vector<CandidateItem> m_candidates;
    std::wstring m_ghostText;
    std::string m_surrounding;
    RECT m_caretRect = {200, 200, 202, 224};
};
