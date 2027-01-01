@echo off
cd /d "%~dp0"
if not exist ".voice\Scripts\python.exe" goto setup
if not exist "voice-models\v5_6_ru.pt" goto setup
".voice\Scripts\python.exe" -m voice_v1.server --models voice-models --open
pause
exit /b
:setup
echo See voice_v1\README.md for the one-time private evaluation setup.
pause
