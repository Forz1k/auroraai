@echo off
cd /d "%~dp0"
echo Personal, non-commercial evaluation only. See voice_v1\RESEARCH.md.
echo Downloads the Python runtime, CPU dependencies and local voice models including CC BY-NC 4.0.
choice /C YN /M "Proceed with downloads"
if errorlevel 2 exit /b
powershell.exe -NoProfile -File "%~dp0Install-Voice.ps1" -PrivateEvaluation
if errorlevel 1 (echo Setup failed. See the error above.) else (echo Launch Studio.cmd)
pause
