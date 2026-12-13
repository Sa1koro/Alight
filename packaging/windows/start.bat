@echo off
chcp 65001 >nul
rem Alight phase 0 prototype launcher.
rem The library folder (database + thumbnails) is library-data next to this file unless moved
rem in Settings (saved in alight.json next to this file). Override: alight-server.exe --library D:\Alight\library
cd /d "%~dp0"
start "" http://127.0.0.1:7878
alight-server.exe
pause
