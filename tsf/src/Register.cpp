#include "Globals.h"
#include <shlwapi.h>

static const wchar_t* kServiceDesc = L"轻语 AI 输入法 (QingyuIME)";
static const LANGID kLangId = MAKELANGID(LANG_CHINESE, SUBLANG_CHINESE_SIMPLIFIED);

static const GUID kSupportedCategories[] = {
    GUID_TFCAT_TIP_KEYBOARD,
    GUID_TFCAT_TIPCAP_SECUREMODE,
    GUID_TFCAT_TIPCAP_UIELEMENTENABLED,
    GUID_TFCAT_TIPCAP_INPUTMODECOMPARTMENT,
    GUID_TFCAT_TIPCAP_IMMERSIVESUPPORT,
    GUID_TFCAT_TIPCAP_SYSTRAYSUPPORT,
};

static bool ClsidToStr(REFCLSID clsid, wchar_t* buf, size_t cch) {
    return StringFromGUID2(clsid, buf, (int)cch) > 0;
}

static HRESULT RegisterComServer() {
    wchar_t clsidStr[64] = {};
    if (!ClsidToStr(CLSID_QingyuTextService, clsidStr, 64)) return E_FAIL;

    std::wstring keyPath = std::wstring(L"CLSID\\") + clsidStr;
    HKEY hKey = nullptr;
    if (RegCreateKeyExW(HKEY_CLASSES_ROOT, keyPath.c_str(), 0, nullptr, 0,
                        KEY_WRITE, nullptr, &hKey, nullptr) != ERROR_SUCCESS) {
        return E_FAIL;
    }
    RegSetValueExW(hKey, nullptr, 0, REG_SZ, (const BYTE*)kServiceDesc,
                   (DWORD)((wcslen(kServiceDesc) + 1) * sizeof(wchar_t)));

    HKEY hInproc = nullptr;
    if (RegCreateKeyExW(hKey, L"InprocServer32", 0, nullptr, 0,
                        KEY_WRITE, nullptr, &hInproc, nullptr) == ERROR_SUCCESS) {
        wchar_t dllPath[MAX_PATH] = {};
        GetModuleFileNameW(g_hInst, dllPath, MAX_PATH);
        RegSetValueExW(hInproc, nullptr, 0, REG_SZ, (const BYTE*)dllPath,
                       (DWORD)((wcslen(dllPath) + 1) * sizeof(wchar_t)));
        const wchar_t* model = L"Apartment";
        RegSetValueExW(hInproc, L"ThreadingModel", 0, REG_SZ, (const BYTE*)model,
                       (DWORD)((wcslen(model) + 1) * sizeof(wchar_t)));
        RegCloseKey(hInproc);
    }
    RegCloseKey(hKey);
    return S_OK;
}

static void UnregisterComServer() {
    wchar_t clsidStr[64] = {};
    if (ClsidToStr(CLSID_QingyuTextService, clsidStr, 64)) {
        std::wstring keyPath = std::wstring(L"CLSID\\") + clsidStr;
        SHDeleteKeyW(HKEY_CLASSES_ROOT, keyPath.c_str());
    }
}

STDAPI DllRegisterServer() {
    HRESULT hr = RegisterComServer();
    if (FAILED(hr)) return hr;

    ITfInputProcessorProfileMgr* profileMgr = nullptr;
    hr = CoCreateInstance(CLSID_TF_InputProcessorProfiles, nullptr, CLSCTX_INPROC_SERVER,
                          IID_ITfInputProcessorProfileMgr, (void**)&profileMgr);
    if (SUCCEEDED(hr) && profileMgr) {
        wchar_t dllPath[MAX_PATH] = {};
        GetModuleFileNameW(g_hInst, dllPath, MAX_PATH);
        hr = profileMgr->RegisterProfile(
            CLSID_QingyuTextService,
            kLangId,
            GUID_QingyuProfile,
            kServiceDesc,
            (ULONG)wcslen(kServiceDesc),
            dllPath,
            (ULONG)wcslen(dllPath),
            0,
            nullptr,
            0,
            TRUE,
            0);
        profileMgr->Release();
    }
    if (FAILED(hr)) return hr;

    ITfCategoryMgr* catMgr = nullptr;
    hr = CoCreateInstance(CLSID_TF_CategoryMgr, nullptr, CLSCTX_INPROC_SERVER,
                          IID_ITfCategoryMgr, (void**)&catMgr);
    if (SUCCEEDED(hr) && catMgr) {
        for (const auto& cat : kSupportedCategories) {
            catMgr->RegisterCategory(CLSID_QingyuTextService, cat, CLSID_QingyuTextService);
        }
        catMgr->Release();
    }
    return S_OK;
}

STDAPI DllUnregisterServer() {
    ITfCategoryMgr* catMgr = nullptr;
    if (SUCCEEDED(CoCreateInstance(CLSID_TF_CategoryMgr, nullptr, CLSCTX_INPROC_SERVER,
                                   IID_ITfCategoryMgr, (void**)&catMgr)) && catMgr) {
        for (const auto& cat : kSupportedCategories) {
            catMgr->UnregisterCategory(CLSID_QingyuTextService, cat, CLSID_QingyuTextService);
        }
        catMgr->Release();
    }

    ITfInputProcessorProfileMgr* profileMgr = nullptr;
    if (SUCCEEDED(CoCreateInstance(CLSID_TF_InputProcessorProfiles, nullptr, CLSCTX_INPROC_SERVER,
                                   IID_ITfInputProcessorProfileMgr, (void**)&profileMgr)) && profileMgr) {
        profileMgr->UnregisterProfile(CLSID_QingyuTextService, kLangId, GUID_QingyuProfile, 0);
        profileMgr->Release();
    }

    UnregisterComServer();
    return S_OK;
}
