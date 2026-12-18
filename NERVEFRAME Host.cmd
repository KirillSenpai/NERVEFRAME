@echo off
setlocal
set "nf_pwsh=%ProgramFiles%\PowerShell\7\pwsh.exe"
if exist "%nf_pwsh%" goto run
set "nf_pwsh=%USERPROFILE%\.cache\codex-runtimes\codex-primary-runtime\dependencies\native\powershell\pwsh.exe"
if exist "%nf_pwsh%" goto run
for %%P in (pwsh.exe) do set "nf_pwsh=%%~$PATH:P"
if defined nf_pwsh goto run
echo NERVEFRAME Host requires PowerShell 7. Install it and reopen this launcher.
pause
exit /b 1
:run
start "" "%nf_pwsh%" -NoProfile -STA -WindowStyle Hidden -File "%~dp0scripts\Open-NerveframeHost.ps1"
