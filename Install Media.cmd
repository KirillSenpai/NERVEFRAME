@echo off
setlocal
set "nf_pwsh=%ProgramFiles%\PowerShell\7\pwsh.exe"
if exist "%nf_pwsh%" goto setup
for %%P in (pwsh.exe) do set "nf_pwsh=%%~$PATH:P"
if defined nf_pwsh goto setup
echo NERVEFRAME Host requires PowerShell 7.2 or newer.
echo https://github.com/PowerShell/PowerShell/releases
pause
exit /b 1
:setup
"%nf_pwsh%" -NoProfile -File "%~dp0scripts\Install-HostMedia.ps1"
set "result=%ERRORLEVEL%"
pause
exit /b %result%
