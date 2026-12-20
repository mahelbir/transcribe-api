@echo off
setlocal EnableExtensions DisableDelayedExpansion
pushd "%~dp0" || exit /b 1
set "launch_menu="
set "launch_exit=1"
if not "%~2"=="" goto usage
if /i "%~1"=="docker" goto docker
if /i "%~1"=="local" goto local
if not "%~1"=="" goto usage

set "launch_menu=1"
echo 1. Start with Docker
echo 2. Start without Docker
choice /c 12 /n /m "Choose 1 or 2: "
if errorlevel 3 goto finish
if errorlevel 2 goto local
if errorlevel 1 goto docker
goto finish

:docker
call :prepare_env || goto finish
docker compose version >nul 2>&1
if errorlevel 1 (
    echo Install Docker Desktop from https://docs.docker.com/get-docker/ 1>&2
    goto finish
)
docker info >nul 2>&1
if errorlevel 1 (
    echo Start Docker Desktop and try again. 1>&2
    goto finish
)
docker compose up -d --build --wait || goto finish
docker compose exec -T transcribe-api transcribe-api --health-check || goto finish
goto success

:local
call :prepare_env || goto finish
rustc --version >nul 2>&1 || goto rust_missing
cargo --version >nul 2>&1 || goto rust_missing
ffmpeg -hide_banner -protocols 2>nul | findstr /r /x /c:" *fd *" >nul
if errorlevel 1 goto ffmpeg_missing
ffmpeg -hide_banner -encoders 2>nul | findstr /c:" libopus " >nul
if errorlevel 1 goto ffmpeg_missing
cargo run --release --locked || goto finish
goto success

:prepare_env
if exist ".env\" goto env_error
if exist ".env" exit /b 0
copy /b ".env.example" ".env" >nul || goto env_error
exit /b 0

:env_error
echo Cannot create or read .env. 1>&2
exit /b 1

:rust_missing
echo Install Rust and Cargo from https://rustup.rs/ and reopen the terminal. 1>&2
goto finish

:ffmpeg_missing
echo Install FFmpeg with fd and libopus from https://ffmpeg.org/download.html 1>&2
goto finish

:usage
echo Usage: start.bat [docker^|local] 1>&2
set "launch_exit=2"
goto finish

:success
set "launch_exit=0"

:finish
if defined launch_menu pause
popd
exit /b %launch_exit%
