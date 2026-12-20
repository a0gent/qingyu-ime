@echo off
setlocal

set "DIR=%~dp0"
if "%DIR:~-1%"=="\" set "DIR=%DIR:~0,-1%"
set "QINGYU_INSTALL_BAT=%~f0"
set "QINGYU_INSTALL_DIR=%DIR%"

:: Elevate registration only. The original process starts the daemon after it succeeds.
powershell -NoProfile -Command "if ((New-Object Security.Principal.WindowsPrincipal([Security.Principal.WindowsIdentity]::GetCurrent())).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) { exit 0 } else { exit 1 }"
if not errorlevel 1 goto elevated
if /i "%~1"=="--register" exit /b 1

echo [QingyuIME] Requesting administrator access to register the input method...
powershell -NoProfile -Command "try { $p = Start-Process -FilePath $env:QINGYU_INSTALL_BAT -ArgumentList '--register' -Verb RunAs -Wait -PassThru -ErrorAction Stop; exit $p.ExitCode } catch { Write-Error $_; exit 1 }"
if errorlevel 1 goto failed
goto launch

:elevated
echo [QingyuIME] 1/3 Granting read access to packaged Windows apps...
icacls "%DIR%" /grant "*S-1-15-2-1:(OI)(CI)(RX)" /T /Q >nul 2>&1

:: Release the pipe and model port from the previous registered package after replacing registration.
echo [QingyuIME] 2/3 Registering qingyu_tsf.dll...
powershell -NoProfile -Command ^
    "$key = Get-Item -LiteralPath 'HKLM:\SOFTWARE\Classes\CLSID\{9C8A4B31-6E12-4F55-9A7D-2C1E8B4A0101}\InprocServer32' -ErrorAction SilentlyContinue;" ^
    "$paths = @((Join-Path $env:QINGYU_INSTALL_DIR 'qingyu-daemon.exe'));" ^
    "if ($key) { $previous = $key.GetValue(''); if ($previous) { $paths += Join-Path (Split-Path -LiteralPath $previous) 'qingyu-daemon.exe' } };" ^
    "$reg = Start-Process -FilePath regsvr32.exe -ArgumentList ('/s ' + [char]34 + (Join-Path $env:QINGYU_INSTALL_DIR 'qingyu_tsf.dll') + [char]34) -Wait -PassThru;" ^
    "if ($reg.ExitCode -ne 0) { exit $reg.ExitCode };" ^
    "foreach ($daemon in (Get-CimInstance Win32_Process -Filter 'Name=''qingyu-daemon.exe''')) { if ($daemon.ExecutablePath -in $paths) { $children = Get-CimInstance Win32_Process -Filter ('Name=''llama-server.exe'' AND ParentProcessId=' + $daemon.ProcessId); Stop-Process -Id $daemon.ProcessId -Force; $children | ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue } } }"
if %errorlevel% neq 0 (
    echo [QingyuIME] Registration failed. Check the VC++ runtime and Windows architecture.
    if /i not "%~1"=="--register" pause
    exit /b 1
)

if /i "%~1"=="--register" exit /b 0

:: When started from an elevated console, ask the interactive Explorer to launch it.
echo [QingyuIME] 3/3 Starting the daemon and tray icon...
powershell -NoProfile -Command "try { $shell = New-Object -ComObject Shell.Application; $desktop = $shell.Windows().FindWindowSW(0, 0, 8, [ref]0, 1); if (!$desktop) { throw 'Explorer is unavailable' }; $desktop.Document.Application.ShellExecute((Join-Path $env:QINGYU_INSTALL_DIR 'qingyu-daemon.exe'), '', $env:QINGYU_INSTALL_DIR, 'open', 0) } catch { exit 1 }"
if errorlevel 1 start "" /d "%DIR%" "%DIR%\qingyu-daemon.exe"
goto done

:launch
echo [QingyuIME] 3/3 Starting the daemon and tray icon...
start "" /d "%DIR%" "%DIR%\qingyu-daemon.exe"

:done

echo.
echo [QingyuIME] Installation complete.
echo   Press Win + Space to choose QingyuIME.
echo   Left-click the tray icon (or run open-keyboard.bat) to toggle the on-screen keyboard.
echo   Right-click the tray icon to change model, device, or idle timeout.
echo   Press Tab to accept a continuation.
pause
exit /b 0

:failed
echo [QingyuIME] Installation did not complete.
pause
exit /b 1
