@echo off
setlocal DisableDelayedExpansion
powershell.exe -NoLogo -NoProfile -ExecutionPolicy Bypass -File "%~dp0tools\Build-And-Package-Arm64.ps1" %*
set "build_exit=%ERRORLEVEL%"
if not "%build_exit%"=="0" (
    echo Build or packaging failed. See the message above.
    powershell.exe -NoLogo -NoProfile -Command "if (-not [Console]::IsInputRedirected) { $null = Read-Host 'Press Enter to close' }"
)
exit /b %build_exit%
