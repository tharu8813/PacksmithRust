@echo off
setlocal
cd /d "%~dp0"
where cargo >nul 2>&1
if errorlevel 1 (
  if exist "%USERPROFILE%\.cargo\bin\cargo.exe" set "PATH=%USERPROFILE%\.cargo\bin;%PATH%"
)
where cargo >nul 2>&1
if errorlevel 1 (
  echo Rust is not installed. Install stable Rust from https://rustup.rs/
  echo Windows also needs Visual Studio Build Tools with Desktop development with C++.
  pause
  exit /b 1
)
cargo run --release --locked
if errorlevel 1 pause
