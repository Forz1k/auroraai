@echo off
cd /d "%~dp0"
chcp 65001 >nul
set "PYTHONNOUSERSITE=1"
set "PYTHONHOME="
set "PYTHONPATH="
set "PYTHONUTF8=1"
set "OPENBLAS_NUM_THREADS=1"
set "OMP_NUM_THREADS=1"
"runtime\python.exe" -m voice_v1.desktop %*
if errorlevel 1 exit /b 1
if "%~1"=="" pause
