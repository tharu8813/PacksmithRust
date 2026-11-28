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
cargo test
if errorlevel 1 goto fail
cargo build --release
if errorlevel 1 goto fail
if not exist dist mkdir dist
copy /Y "target\release\packsmith-studio.exe" "dist\PacksmithStudio.exe" >nul
if errorlevel 1 goto fail
echo Built dist\PacksmithStudio.exe
pause
exit /b 0
:fail
echo Build or tests failed. See errors above.
pause
exit /b 1
