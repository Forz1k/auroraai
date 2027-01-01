@echo off
cd /d "%~dp0"
set "PYTHONNOUSERSITE=1"
set "PYTHONUTF8=1"
set "PYTHONHOME="
set "PYTHONPATH="
set "OPENBLAS_NUM_THREADS=1"
set "ENGINE=.voice11\tools\python.exe"
if not exist "%ENGINE%" set "ENGINE=.voice\Scripts\python.exe"
if not exist "%ENGINE%" goto setup
if not exist "voice-models\v5_6_ru.pt" goto setup
"%ENGINE%" -m voice_v1.server --models voice-models --warm-cues --open
pause
exit /b
:setup
echo Start Install-Voice.cmd first. See voice_v1\README.md.
pause
