@echo off
setlocal
title DisplayMaster - Native Rust Build

echo Building DisplayMaster native Rust application...
set "CARGO="
if exist "%USERPROFILE%\.cargo\bin\cargo.exe" set "CARGO=%USERPROFILE%\.cargo\bin\cargo.exe"
if not defined CARGO for /f "delims=" %%C in ('where cargo 2^>nul') do set "CARGO=%%C"
if not defined CARGO (
  echo [ERROR] Rust stable and Cargo are required. Install rustup from https://rustup.rs/
  echo The Python/Tkinter migration remains runnable with: python main.py
  exit /b 1
)

rem Native Windows x64 builds use the project's rust-toolchain.toml MSVC toolchain.
rem Install Visual Studio C++ Build Tools and the Windows SDK before building.
"%CARGO%" fmt --check
if errorlevel 1 exit /b 1
"%CARGO%" clippy --all-targets --features windows-integration -- -D warnings
if errorlevel 1 exit /b 1
"%CARGO%" test --all-targets --features windows-integration
if errorlevel 1 exit /b 1
python -m unittest discover -s tests -v
if errorlevel 1 exit /b 1
"%CARGO%" build --release --features windows-integration
if errorlevel 1 exit /b 1

echo.
echo SUCCESS: target\release\displaymaster.exe is ready (native windowed Rust build).
echo The existing root DisplayMaster.exe has been preserved.
echo It runs as a standard user and requests elevation only for protected device operations.
endlocal
