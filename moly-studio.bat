@echo off
chcp 65001 >nul
setlocal
cd /d "%~dp0"
echo =========================================================
echo   Moly Studio v0.5.1 - Moly OS 硬件工作台
echo   访问地址: http://127.0.0.1:8765
echo   [提示] 请保持本窗口在后台运行（可最小化），关闭将停止服务
echo =========================================================
start "" "http://127.0.0.1:8765"
python "tools\moly-studio\server.py"
pause
