@echo off
setlocal
title DisplayMaster - Native Rust Build

echo Building DisplayMaster native Rust application...
set "CARGO=cargo"
where cargo >nul 2>nul
if errorlevel 1 if exist "%USERPROFILE%\.cargo\bin\cargo.exe" set "CARGO=%USERPROFILE%\.cargo\bin\cargo.exe"
if "%CARGO%"=="cargo" where cargo >nul 2>nul
if errorlevel 1 (
  echo [ERROR] Rust stable and Cargo are required. Install rustup from https://rustup.rs/
  echo The Python/Tkinter migration remains runnable with: python main.py
  exit /b 1
)

"%CARGO%" fmt --check
if errorlevel 1 exit /b 1
"%CARGO%" clippy --all-targets -- -D warnings
if errorlevel 1 exit /b 1
"%CARGO%" test
if errorlevel 1 exit /b 1
"%CARGO%" build --release --features windows-integration
if errorlevel 1 exit /b 1

copy /y target\release\displaymaster.exe DisplayMaster.exe >nul
if errorlevel 1 exit /b 1
echo.
echo SUCCESS: DisplayMaster.exe is ready (native windowed Rust build).
echo It runs as a standard user and requests elevation only for protected device operations.
endlocal
