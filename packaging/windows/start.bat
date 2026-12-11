@echo off
chcp 65001 >nul
rem Alight phase 0 prototype launcher.
rem The library folder (database + thumbnails) defaults to library-data next to this file.
rem Put it on an SSD if you can, e.g.: alight-server.exe --library D:\Alight\library
cd /d "%~dp0"
start "" http://127.0.0.1:7878
alight-server.exe --library "%~dp0library-data"
pause
