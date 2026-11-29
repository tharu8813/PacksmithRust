@echo off
setlocal
cd /d "%~dp0"
if exist "%USERPROFILE%\.cargo\bin\cargo.exe" set "PATH=%USERPROFILE%\.cargo\bin;%PATH%"
where cargo >nul 2>&1
if errorlevel 1 (
  echo Install Rust stable and Visual Studio C++ Build Tools first: https://rustup.rs/
  pause
  exit /b 1
)
rem Resolve the existing lock once before requiring locked builds.
cargo check --all-targets
if errorlevel 1 goto fail
cargo test --locked
if errorlevel 1 goto fail
cargo build --release --locked
if errorlevel 1 goto fail
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "scripts\package_windows.ps1"
if errorlevel 1 goto fail
echo Built dist\PacksmithStudio.exe and versioned ZIP package
pause
exit /b 0
:fail
echo Build or tests failed. See errors above.
pause
exit /b 1
