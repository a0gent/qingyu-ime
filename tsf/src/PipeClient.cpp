#include "PipeClient.h"
#include <sstream>

static std::string JsonEscape(const std::string& s) {
    std::string out;
    out.reserve(s.size() + 8);
    for (unsigned char c : s) {
        switch (c) {
            case '"': out += "\\\""; break;
            case '\\': out += "\\\\"; break;
            case '\n': out += "\\n"; break;
            case '\r': out += "\\r"; break;
            case '\t': out += "\\t"; break;
            default:
                if (c < 0x20) {
                    char buf[8];
                    snprintf(buf, sizeof(buf), "\\u%04x", c);
                    out += buf;
                } else {
                    out.push_back((char)c);
                }
        }
    }
    return out;
}

static bool ExtractJsonString(const std::string& json, const std::string& key, std::string& out, size_t startPos = 0, size_t* endPos = nullptr) {
    std::string needle = "\"" + key + "\":\"";
    size_t pos = json.find(needle, startPos);
    if (pos == std::string::npos) return false;
    pos += needle.size();
    std::string val;
    while (pos < json.size()) {
        char c = json[pos++];
        if (c == '\\' && pos < json.size()) {
            char next = json[pos++];
            switch (next) {
                case '"': val.push_back('"'); break;
                case '\\': val.push_back('\\'); break;
                case 'n': val.push_back('\n'); break;
                case 'r': val.push_back('\r'); break;
                case 't': val.push_back('\t'); break;
                default: val.push_back(next); break;
            }
        } else if (c == '"') {
            out = std::move(val);
            if (endPos) *endPos = pos;
            return true;
        } else {
            val.push_back(c);
        }
    }
    return false;
}

static bool ExtractJsonBool(const std::string& json, const std::string& key, bool& out, size_t startPos = 0) {
    std::string needle = "\"" + key + "\":";
    size_t pos = json.find(needle, startPos);
    if (pos == std::string::npos) return false;
    pos += needle.size();
    if (json.compare(pos, 4, "true") == 0) { out = true; return true; }
    if (json.compare(pos, 5, "false") == 0) { out = false; return true; }
    return false;
}

static bool ExtractJsonUInt(const std::string& json, const std::string& key, uint64_t& out, size_t startPos = 0) {
    std::string needle = "\"" + key + "\":";
    size_t pos = json.find(needle, startPos);
    if (pos == std::string::npos) return false;
    pos += needle.size();
    char* endPtr = nullptr;
    out = strtoull(json.c_str() + pos, &endPtr, 10);
    return endPtr != json.c_str() + pos;
}

PipeClient::~PipeClient() {
    Close();
}

void PipeClient::Close() {
    if (m_pipe != INVALID_HANDLE_VALUE) {
        CloseHandle(m_pipe);
        m_pipe = INVALID_HANDLE_VALUE;
    }
}

void PipeClient::TryLaunchDaemon() {
    if (m_triedLaunch) return;
    m_triedLaunch = true;

    wchar_t dllPath[MAX_PATH] = {};
    if (GetModuleFileNameW(g_hInst, dllPath, MAX_PATH) == 0) return;
    std::wstring dir(dllPath);
    size_t slash = dir.find_last_of(L"\\/");
    if (slash == std::wstring::npos) return;
    std::wstring exe = dir.substr(0, slash + 1) + L"qingyu-daemon.exe";

    STARTUPINFOW si = {};
    si.cb = sizeof(si);
    PROCESS_INFORMATION pi = {};
    if (CreateProcessW(exe.c_str(), nullptr, nullptr, nullptr, FALSE,
                       CREATE_NO_WINDOW | DETACHED_PROCESS, nullptr,
                       dir.substr(0, slash).c_str(), &si, &pi)) {
        CloseHandle(pi.hThread);
        CloseHandle(pi.hProcess);
        Sleep(150);
    }
}

bool PipeClient::EnsureConnected() {
    if (m_pipe != INVALID_HANDLE_VALUE) return true;

    const wchar_t* kPipeName = L"\\\\.\\pipe\\QingyuIME";
    m_pipe = CreateFileW(kPipeName, GENERIC_READ | GENERIC_WRITE, 0, nullptr,
                         OPEN_EXISTING, 0, nullptr);
    if (m_pipe == INVALID_HANDLE_VALUE) {
        TryLaunchDaemon();
        m_pipe = CreateFileW(kPipeName, GENERIC_READ | GENERIC_WRITE, 0, nullptr,
                             OPEN_EXISTING, 0, nullptr);
    }
    return m_pipe != INVALID_HANDLE_VALUE;
}

bool PipeClient::SendAndReceive(const std::string& jsonLine, std::string& responseLine) {
    if (!EnsureConnected()) return false;

    std::string payload = jsonLine + "\n";
    DWORD written = 0;
    if (!WriteFile(m_pipe, payload.data(), (DWORD)payload.size(), &written, nullptr) || written == 0) {
        Close();
        if (!EnsureConnected()) return false;
        if (!WriteFile(m_pipe, payload.data(), (DWORD)payload.size(), &written, nullptr) || written == 0) {
            Close();
            return false;
        }
    }

    responseLine.clear();
    char buf[4096];
    while (true) {
        DWORD readBytes = 0;
        if (!ReadFile(m_pipe, buf, sizeof(buf), &readBytes, nullptr) || readBytes == 0) {
            Close();
            return false;
        }
        responseLine.append(buf, readBytes);
        size_t nl = responseLine.find('\n');
        if (nl != std::string::npos) {
            responseLine.resize(nl);
            return true;
        }
    }
}

bool PipeClient::Query(uint64_t seq, const std::string& pinyin, const std::string& context,
                       size_t page, size_t pageSize, QueryReply& out) {
    std::ostringstream oss;
    oss << "{\"op\":\"query\",\"seq\":" << seq
        << ",\"pinyin\":\"" << JsonEscape(pinyin)
        << "\",\"context\":\"" << JsonEscape(context)
        << "\",\"page\":" << page
        << ",\"page_size\":" << pageSize << "}";

    std::string resp;
    if (!SendAndReceive(oss.str(), resp)) return false;

    out = QueryReply{};
    ExtractJsonUInt(resp, "seq", out.seq);
    std::string preeditUtf8, ghostUtf8;
    if (ExtractJsonString(resp, "preedit", preeditUtf8)) out.preedit = Utf8ToWide(preeditUtf8);
    if (ExtractJsonString(resp, "ghost_text", ghostUtf8)) out.ghost_text = Utf8ToWide(ghostUtf8);
    ExtractJsonBool(resp, "ai_pending", out.ai_pending);
    uint64_t totalVal = 0;
    if (ExtractJsonUInt(resp, "total", totalVal)) out.total = (size_t)totalVal;

    // Parse "candidates":[{...}, ...]
    size_t arrPos = resp.find("\"candidates\":[");
    if (arrPos != std::string::npos) {
        size_t arrEnd = resp.find(']', arrPos);
        if (arrEnd != std::string::npos) {
            size_t cur = arrPos;
            while (cur < arrEnd) {
                size_t objStart = resp.find('{', cur);
                if (objStart == std::string::npos || objStart >= arrEnd) break;
                size_t objEnd = resp.find('}', objStart);
                if (objEnd == std::string::npos || objEnd > arrEnd) break;
                std::string obj = resp.substr(objStart, objEnd - objStart + 1);
                CandidateItem item;
                std::string t, c;
                if (ExtractJsonString(obj, "text", t)) item.text = Utf8ToWide(t);
                if (ExtractJsonString(obj, "comment", c)) item.comment = Utf8ToWide(c);
                ExtractJsonBool(obj, "is_ai", item.is_ai);
                if (!item.text.empty()) out.candidates.push_back(std::move(item));
                cur = objEnd + 1;
            }
        }
    }
    return true;
}

bool PipeClient::PollAsync(uint64_t seq, AsyncReply& out) {
    std::ostringstream oss;
    oss << "{\"op\":\"poll_async\",\"seq\":" << seq << "}";
    std::string resp;
    if (!SendAndReceive(oss.str(), resp)) return false;

    out = AsyncReply{};
    out.seq = seq;
    ExtractJsonBool(resp, "ready", out.ready);
    std::string ghostUtf8;
    if (ExtractJsonString(resp, "ghost_text", ghostUtf8)) {
        out.ghost_text = Utf8ToWide(ghostUtf8);
    }

    size_t aiPos = resp.find("\"ai_candidate\":{");
    if (aiPos != std::string::npos) {
        size_t aiEnd = resp.find('}', aiPos);
        if (aiEnd != std::string::npos) {
            std::string obj = resp.substr(aiPos, aiEnd - aiPos + 1);
            std::string t, c;
            if (ExtractJsonString(obj, "text", t)) {
                out.has_ai_candidate = true;
                out.ai_candidate.text = Utf8ToWide(t);
                if (ExtractJsonString(obj, "comment", c)) {
                    out.ai_candidate.comment = Utf8ToWide(c);
                }
                out.ai_candidate.is_ai = true;
            }
        }
    }
    return true;
}

bool PipeClient::Commit(const std::string& pinyin, const std::wstring& text, const std::string& context,
                        uint64_t& outSeq, bool& outAiPending) {
    std::ostringstream oss;
    oss << "{\"op\":\"commit\",\"pinyin\":\"" << JsonEscape(pinyin)
        << "\",\"text\":\"" << JsonEscape(WideToUtf8(text))
        << "\",\"context\":\"" << JsonEscape(context) << "\"}";
    std::string resp;
    if (!SendAndReceive(oss.str(), resp)) return false;

    outSeq = 0;
    outAiPending = false;
    ExtractJsonUInt(resp, "seq", outSeq);
    ExtractJsonBool(resp, "ai_pending", outAiPending);
    return true;
}

bool PipeClient::SendFocusState(bool focused, const RECT& caret) {
    std::ostringstream oss;
    oss << "{\"op\":\"focus_state\",\"focused\":" << (focused ? "true" : "false")
        << ",\"caret_left\":" << caret.left
        << ",\"caret_top\":" << caret.top
        << ",\"caret_right\":" << caret.right
        << ",\"caret_bottom\":" << caret.bottom << "}";
    std::string resp;
    return SendAndReceive(oss.str(), resp);
}

void PipeClient::ClearContext() {
    std::string resp;
    SendAndReceive("{\"op\":\"clear_context\"}", resp);
}
