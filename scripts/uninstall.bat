@echo off
chcp 65001 >nul
setlocal

net session >nul 2>&1
if %errorlevel% neq 0 (
    powershell -Command "Start-Process -FilePath '%~f0' -Verb RunAs"
    exit /b
)

set "DIR=%~dp0"
if "%DIR:~-1%"=="\" set "DIR=%DIR:~0,-1%"

echo [QingyuIME] 停止后台引擎与内置推理进程...
taskkill /f /im qingyu-daemon.exe >nul 2>&1
taskkill /f /im llama-server.exe >nul 2>&1

echo [QingyuIME] 反注册 TSF 输入法组件...
regsvr32 /u /s "%DIR%\qingyu_tsf.dll"

echo [QingyuIME] 卸载完成！可直接删除本文件夹。
pause
