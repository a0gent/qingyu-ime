#pragma once

#include <windows.h>
#include <msctf.h>
#include <atomic>
#include <string>
#include <vector>

// {9C8A4B31-6E12-4F55-9A7D-2C1E8B4A0101}
static const CLSID CLSID_QingyuTextService =
    {0x9c8a4b31, 0x6e12, 0x4f55, {0x9a, 0x7d, 0x2c, 0x1e, 0x8b, 0x4a, 0x01, 0x01}};

// {9C8A4B31-6E12-4F55-9A7D-2C1E8B4A0102}
static const GUID GUID_QingyuProfile =
    {0x9c8a4b31, 0x6e12, 0x4f55, {0x9a, 0x7d, 0x2c, 0x1e, 0x8b, 0x4a, 0x01, 0x02}};

extern HINSTANCE g_hInst;
extern std::atomic<long> g_dllRefCount;

inline void DllAddRef() { g_dllRefCount.fetch_add(1, std::memory_order_relaxed); }
inline void DllRelease() { g_dllRefCount.fetch_sub(1, std::memory_order_relaxed); }

std::wstring Utf8ToWide(const std::string& utf8);
std::string WideToUtf8(const std::wstring& wide);

struct CandidateItem {
    std::wstring text;
    std::wstring comment;
    bool is_ai = false;
};

struct QueryReply {
    uint64_t seq = 0;
    std::wstring preedit;
    std::vector<CandidateItem> candidates;
    size_t total = 0;
    std::wstring ghost_text;
    bool ai_pending = false;
};

struct AsyncReply {
    uint64_t seq = 0;
    bool has_ai_candidate = false;
    CandidateItem ai_candidate;
    std::wstring ghost_text;
    bool ready = false;
};
