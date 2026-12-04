@echo off
title Display Master — Build EXE
color 0B
echo.
echo  Building DisplayMaster.exe ...
echo.
pip install pyinstaller -q --upgrade
if exist build rmdir /s /q build
if exist dist  rmdir /s /q dist
if exist DisplayMaster.spec del /q DisplayMaster.spec

pyinstaller ^
  --onefile ^
  --windowed ^
  --uac-admin ^
  --name "DisplayMaster" ^
  --add-data "engines.py;." ^
  --add-data "widgets.py;." ^
  --add-data "tabs.py;." ^
  main.py

if %errorlevel% neq 0 (
    echo [ERROR] Build failed!
    pause & exit /b 1
)

copy /y dist\DisplayMaster.exe DisplayMaster.exe >nul
echo.
echo  SUCCESS! DisplayMaster.exe is ready.
echo.
pause
