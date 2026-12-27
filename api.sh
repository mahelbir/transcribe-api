#!/bin/bash
set -euo pipefail

fail() {
  printf '%s\n' "$1" >&2
  exit 1
}

usage() {
  printf 'Usage: ./api.sh [docker|foreground|background|stop]\n' >&2
  exit 2
}

start_docker() {
  docker compose version >/dev/null 2>&1 ||
    fail "Install Docker with Compose from https://docs.docker.com/get-docker/"
  docker info >/dev/null 2>&1 ||
    fail "Start Docker Desktop or the Docker daemon and try again."
  docker compose up -d --build --wait
  docker compose exec -T transcribe-api transcribe-api --health-check
}

find_local_server() {
  local server_name="${server_path##*/}"
  if [[ -d /proc/self ]]; then
    local process_dir process_name
    for process_dir in /proc/[0-9]*; do
      [[ "$process_dir/cwd" -ef "$PWD" ]] || continue
      IFS= read -r process_name 2>/dev/null < "$process_dir/comm" || continue
      [[ "$process_name" == "$server_name" ]] || continue
      printf '%s\n' "${process_dir##*/}"
    done
  else
    lsof -nP -a -c "/^${server_name}$/" -d cwd -t "$PWD" || true
  fi
}

find_service() {
  printf 'gui/%s/transcribe-api.%s\n' "$UID" "$(cksum <<< "$PWD" | cut -d ' ' -f 1)"
}

remove_service() {
  launchctl bootout "$(find_service)" 2>/dev/null || true
}

start_service() (
  set -e
  service_target="$(find_service)"
  service_dir="$(mktemp -d)"
  trap 'rm -rf "$service_dir"' EXIT
  service_file="$service_dir/server.plist"
  service_settings=(
    "Label=${service_target##*/}"
    "Program=$server_path"
    "WorkingDirectory=$PWD"
    "StandardOutPath=$PWD/$server_log"
    "StandardErrorPath=$PWD/$server_log"
    "ProcessType=Interactive"
  )
  for variable in $(compgen -e); do
    service_settings+=("EnvironmentVariables.$variable=${!variable}")
  done
  plutil -create xml1 "$service_file"
  plutil -insert EnvironmentVariables -dictionary "$service_file"
  for setting in "${service_settings[@]}"; do
    plutil -insert "${setting%%=*}" -string "${setting#*=}" "$service_file"
  done
  remove_service
  launchctl bootstrap "${service_target%/*}" "$service_file"
  launchctl kickstart -p "$service_target"
)

stop_local_server() {
  local server_pid server_pids attempt
  server_pids="$(find_local_server)"
  [[ -n "$server_pids" ]] || return 1
  for server_pid in $server_pids; do
    kill -INT "$server_pid"
    for ((attempt = 0; attempt < 100; attempt++)); do
      kill -0 "$server_pid" 2>/dev/null || break
      sleep 0.1
    done
    if kill -0 "$server_pid" 2>/dev/null; then
      fail "Shutdown requested. The server is still running."
    fi
  done
  remove_service
  printf 'Local server stopped.\n'
}

stop_server() {
  local docker_server docker_env=.env
  if stop_local_server; then
    return
  elif docker compose version >/dev/null 2>&1 && docker info >/dev/null 2>&1; then
    [[ -f "$docker_env" ]] || docker_env=.env.example
    docker_server="$(docker compose --env-file "$docker_env" ps --quiet transcribe-api)"
    if [[ -n "$docker_server" ]]; then
      docker compose --env-file "$docker_env" stop transcribe-api
    else
      printf 'No server is running.\n'
    fi
  else
    printf 'No local server is running. Docker is unavailable.\n'
  fi
}

start_background() {
  local server_pid attempt server_log=target/transcribe-api.log
  umask 077
  if [[ "$(launchctl managername 2>/dev/null)" == Aqua ]]; then
    : >"$server_log"
    server_pid="$(start_service)"
  else
    {
      nohup "$server_path" &
      server_pid=$!
    } </dev/null >"$server_log" 2>&1
  fi
  for ((attempt = 0; attempt < 100; attempt++)); do
    if ! kill -0 "$server_pid" 2>/dev/null && ! ps -p "$server_pid" >/dev/null 2>&1; then
      cat "$server_log" >&2
      fail "The local server failed to start."
    fi
    if grep -qs '^http://' "$server_log" && "$server_path" --health-check 2>/dev/null; then
      return
    fi
    sleep 0.1
  done
  kill -INT "$server_pid" 2>/dev/null || true
  fail "The server did not become ready. Check $server_log."
}

start_local() {
  local should_restart=0 restart_answer=""
  if [[ -n "$(find_local_server)" ]]; then
    [[ -t 0 ]] || fail "The local server is already running."
    printf 'The local server is already running. Restart? [y/N] '
    IFS= read -r restart_answer || return 0
    case "$restart_answer" in
      y|Y|yes|YES) should_restart=1 ;;
      *) return 0 ;;
    esac
  fi
  if ! rustc --version >/dev/null 2>&1 || ! cargo --version >/dev/null 2>&1; then
    fail "Install Rust and Cargo from https://rustup.rs/ and reopen the terminal."
  fi

  if ! ffmpeg -hide_banner -protocols 2>/dev/null |
      grep -E '^[[:space:]]*fd[[:space:]]*$' >/dev/null ||
      ! ffmpeg -hide_banner -encoders 2>/dev/null |
      grep -w libopus >/dev/null; then
    fail "Install FFmpeg with fd and libopus from https://ffmpeg.org/download.html"
  fi

  cargo build --release --locked --target-dir target
  if (( should_restart )); then
    stop_local_server || true
  fi
  if [[ "$1" == background ]]; then
    start_background
  else
    exec "$server_path"
  fi
}

main() {
  (( $# <= 1 )) || usage
  local launch_mode="${1:-}"
  if (( $# == 0 )); then
    printf '%s\n' '1. Start with Docker' '2. Start locally (foreground)' \
      '3. Start locally (background)' '4. Stop server'
    printf 'Select an option: '
    IFS= read -r launch_mode || usage
    case "${launch_mode}" in
      1) launch_mode=docker ;;
      2) launch_mode=foreground ;;
      3) launch_mode=background ;;
      4) launch_mode=stop ;;
      *) usage ;;
    esac
  fi
  cd -- "$(dirname -- "${BASH_SOURCE[0]}")"
  local server_path="$PWD/target/release/transcribe-api"
  case "$launch_mode" in
    stop) stop_server; return ;;
    docker|local|foreground|background) ;;
    *) usage ;;
  esac
  if [[ ! -e .env && ! -L .env ]]; then
    (umask 077 && cp -n .env.example .env) || fail "Cannot create .env."
  fi
  [[ -f .env && -r .env ]] || fail "Cannot read .env."

  if [[ "${launch_mode}" == docker ]]; then
    start_docker
  else
    start_local "$launch_mode"
  fi
}

main "$@"
