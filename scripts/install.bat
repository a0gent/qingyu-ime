@echo off
chcp 65001 >nul
setlocal

:: Auto-elevate to Administrator for TSF COM registration
net session >nul 2>&1
if %errorlevel% neq 0 (
    echo [QingyuIME] 请求管理员权限以注册 Windows 原生 TSF 输入法...
    powershell -Command "Start-Process -FilePath '%~f0' -Verb RunAs"
    exit /b
)

set "DIR=%~dp0"
if "%DIR:~-1%"=="\" set "DIR=%DIR:~0,-1%"

echo [QingyuIME] 1/3 授予 UWP / Win11 应用沙盒读取权限 (ALL APPLICATION PACKAGES)...
icacls "%DIR%" /grant "*S-1-15-2-1:(OI)(CI)(RX)" /T /Q >nul 2>&1

echo [QingyuIME] 2/3 注册原生 TSF 输入法组件 qingyu_tsf.dll...
regsvr32 /s "%DIR%\qingyu_tsf.dll"
if %errorlevel% neq 0 (
    echo [错误] regsvr32 注册失败，请确认本机已安装 VC++ 运行库并处于 x64 Windows 环境。
    pause
    exit /b 1
)

echo [QingyuIME] 3/3 启动后台预测引擎与系统托盘图标...
start "" "%DIR%\qingyu-daemon.exe"

echo.
echo ====================================================================
echo   轻语输入法 (QingyuIME) 安装完成！
echo   - 按 Win + Space 切换到「轻语 AI 输入法 (QingyuIME)」即可打全拼
echo   - 右键右下角托盘图标可一键切换：
echo       * 模型：轻量极速 (LFM2-350M) / 主力聪明 (Qwen3-0.6B) / 关闭 AI
echo       * 算力：自动 Vulkan 显卡优先 / 纯 CPU
echo       * 闲置自动卸载内存时间
echo   - 上屏后出现灰字续写提示时，按 Tab 一键采纳！
echo   - 也可双击 run-playground.bat 直接在控制台对比双模型速度与效果
echo ====================================================================
pause
