cmake_minimum_required(VERSION 3.20)
project(QingyuTSF LANGUAGES CXX)

set(CMAKE_CXX_STANDARD 20)
set(CMAKE_CXX_STANDARD_REQUIRED ON)

add_library(qingyu_tsf SHARED
    src/DllMain.cpp
    src/Register.cpp
    src/PipeClient.cpp
    src/CandidateWindow.cpp
    src/EditSession.cpp
    src/TextService.cpp
    qingyu_tsf.def
)

target_include_directories(qingyu_tsf PRIVATE include)

if(MSVC)
    target_compile_options(qingyu_tsf PRIVATE /utf-8)
endif()

target_compile_definitions(qingyu_tsf PRIVATE
    UNICODE
    _UNICODE
    WIN32_LEAN_AND_MEAN
    NOMINMAX
)

target_link_libraries(qingyu_tsf PRIVATE
    ole32
    oleaut32
    uuid
    advapi32
    user32
    gdi32
    shlwapi
)

set_target_properties(qingyu_tsf PROPERTIES
    OUTPUT_NAME "qingyu_tsf"
    PREFIX ""
)
