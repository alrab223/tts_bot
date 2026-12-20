@echo off
setlocal DisableDelayedExpansion
powershell.exe -NoLogo -NoProfile -ExecutionPolicy Bypass -File "%~dp0tools\Package-Linux.ps1" %*
set "package_exit=%ERRORLEVEL%"
if not "%package_exit%"=="0" (
    echo Packaging failed. See the message above.
    powershell.exe -NoLogo -NoProfile -Command "if (-not [Console]::IsInputRedirected) { $null = Read-Host 'Press Enter to close' }"
)
exit /b %package_exit%
