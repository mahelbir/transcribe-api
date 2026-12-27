@echo off
setlocal EnableExtensions DisableDelayedExpansion
pushd "%~dp0" || exit /b 1
set "launch_menu="
set "launch_exit=1"
set "launch_mode=foreground"
set "server_path=%CD%\target\release\transcribe-api.exe"
if not "%~2"=="" goto usage
if /i "%~1"=="docker" goto docker
if /i "%~1"=="local" goto local
if /i "%~1"=="foreground" goto local
if /i "%~1"=="background" goto background
if /i "%~1"=="stop" goto stop
if not "%~1"=="" goto usage

set "launch_menu=1"
echo 1. Start with Docker
echo 2. Start locally (foreground)
echo 3. Start locally (background)
echo 4. Stop server
choice /c 1234 /n /m "Select an option: "
if errorlevel 5 goto finish
if errorlevel 4 goto stop
if errorlevel 3 goto background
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

:background
set "launch_mode=background"

:local
call :prepare_env || goto finish
set "should_restart="
call :check_local
if "%errorlevel%"=="3" goto prompt_restart
if errorlevel 1 goto finish
goto check_tools

:prompt_restart
choice /c yn /n /m "The local server is already running. Restart? [y/N] "
if errorlevel 2 goto success
if not errorlevel 1 goto finish
set "should_restart=1"

:check_tools
rustc --version >nul 2>&1 || goto rust_missing
cargo --version >nul 2>&1 || goto rust_missing
ffmpeg -hide_banner -protocols 2>nul | findstr /r /x /c:" *fd *" >nul
if errorlevel 1 goto ffmpeg_missing
ffmpeg -hide_banner -encoders 2>nul | findstr /c:" libopus " >nul
if errorlevel 1 goto ffmpeg_missing
if not defined should_restart goto build_local
call :stop_local
if "%errorlevel%"=="2" goto build_local
if errorlevel 1 goto finish

:build_local
cargo build --release --locked --target-dir target || goto finish
if "%launch_mode%"=="background" goto start_background
"%server_path%" || goto finish
goto success

:start_background
powershell.exe -NoProfile -NonInteractive -Command ^
    "$ErrorActionPreference = 'Stop';" ^
    "$server = Start-Process -FilePath $env:server_path -WindowStyle Hidden -PassThru -RedirectStandardOutput 'target\transcribe-api.log' -RedirectStandardError 'target\transcribe-api.err';" ^
    "for ($attempt = 0; $attempt -lt 100; $attempt++) {" ^
    "    if ($server.WaitForExit(100)) { Get-Content 'target\transcribe-api.err'; exit 1 };" ^
    "    if (Select-String -Quiet -SimpleMatch 'http://' -Path 'target\transcribe-api.log') {" ^
    "        & $env:server_path --health-check; if ($LASTEXITCODE -eq 0) { exit 0 }" ^
    "    }" ^
    "};" ^
    "$server.Kill(); throw 'The server did not become ready. Check target\transcribe-api.err.'"
if errorlevel 1 goto finish
goto success

:stop
call :stop_local
if "%errorlevel%"=="2" goto stop_docker
if errorlevel 1 goto finish
goto success

:stop_local
set "local_action=stop"
call :run_local_check
exit /b %errorlevel%

:check_local
set "local_action=check"
call :run_local_check
exit /b %errorlevel%

:run_local_check
powershell.exe -NoProfile -NonInteractive -Command ^
    "$ErrorActionPreference = 'Stop';" ^
    "$servers = Get-Process -Name transcribe-api -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $env:server_path };" ^
    "if ($env:local_action -eq 'stop') {" ^
    "    if (!$servers) { exit 2 };" ^
    "    foreach ($server in $servers) { Stop-Process -InputObject $server; if (!$server.WaitForExit(10000)) { throw 'The server is still running.' } };" ^
    "    Write-Output 'Local server stopped.'" ^
    "} elseif ($servers) {" ^
    "    if ([Console]::IsInputRedirected) { throw 'The local server is already running.' };" ^
    "    exit 3" ^
    "}"
exit /b %errorlevel%

:stop_docker
docker compose version >nul 2>&1 || goto docker_unavailable
docker info >nul 2>&1 || goto docker_unavailable
set "docker_env=.env"
if not exist ".env" set "docker_env=.env.example"
docker compose --env-file "%docker_env%" stop transcribe-api || goto finish
goto success

:docker_unavailable
echo No local server is running. Docker is unavailable.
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
echo Usage: api.bat [docker^|foreground^|background^|stop] 1>&2
set "launch_exit=2"
goto finish

:success
set "launch_exit=0"

:finish
if defined launch_menu if not "%launch_exit%"=="0" pause
popd
exit /b %launch_exit%
