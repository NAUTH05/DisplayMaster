@echo off
setlocal
title DisplayMaster - Rust Build
cargo fmt --all -- --check
if errorlevel 1 exit /b 1
cargo clippy --locked --all-targets -- -D warnings
if errorlevel 1 exit /b 1
cargo test --locked --all-targets
if errorlevel 1 exit /b 1
cargo build --locked --release --target x86_64-pc-windows-msvc
if errorlevel 1 exit /b 1
if not exist dist mkdir dist
copy /y target\x86_64-pc-windows-msvc\release\displaymaster.exe dist\DisplayMaster.exe >nul
echo Built dist\DisplayMaster.exe
endlocal
