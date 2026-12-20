#pragma once

#include "Globals.h"
#include <string>

class PipeClient {
public:
    PipeClient() = default;
    ~PipeClient();

    bool Query(uint64_t seq, const std::string& pinyin, const std::string& context,
               size_t page, size_t pageSize, QueryReply& out);
    bool PollAsync(uint64_t seq, AsyncReply& out);
    bool Commit(const std::string& pinyin, const std::wstring& text, const std::string& context,
                uint64_t& outSeq, bool& outAiPending);
    bool SendFocusState(bool focused, const RECT& caret);
    void ClearContext();

private:
    bool EnsureConnected();
    void Close();
    bool SendAndReceive(const std::string& jsonLine, std::string& responseLine);
    void TryLaunchDaemon();

    HANDLE m_pipe = INVALID_HANDLE_VALUE;
    bool m_triedLaunch = false;
};
