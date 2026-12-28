@echo off
setlocal
chcp 65001 >nul
set PYTHONUTF8=1
cd /d "%~dp0"
echo =========================================================
echo   Moly Studio - Moly OS Hardware Workbench
echo   Web UI : http://127.0.0.1:8765
echo   [Tip] Keep this window open (you may minimize it).
echo         Closing this window stops the local server.
echo =========================================================
start "" "http://127.0.0.1:8765"
python "tools\moly-studio\server.py"
pause
