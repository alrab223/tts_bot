@echo off
setlocal DisableDelayedExpansion
powershell.exe -NoLogo -NoProfile -ExecutionPolicy Bypass -File "%~dp0tools\Prepare-WslArm64.ps1" %*
set "prepare_exit=%ERRORLEVEL%"
if not "%prepare_exit%"=="0" (
    echo Preparation failed. See the message above.
    powershell.exe -NoLogo -NoProfile -Command "if (-not [Console]::IsInputRedirected) { $null = Read-Host 'Press Enter to close' }"
)
exit /b %prepare_exit%
