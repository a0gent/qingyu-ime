@echo off
setlocal
set "DIR=%~dp0"
if "%DIR:~-1%"=="\" set "DIR=%DIR:~0,-1%"
start "" /d "%DIR%" "%DIR%\qingyu-daemon.exe" --osk
exit /b 0
