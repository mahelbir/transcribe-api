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

stop_server() {
  local server_pid server_pids attempt docker_server docker_env=.env
  server_pids="$(find_local_server)"
  if [[ -n "$server_pids" ]]; then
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
    printf 'Local server stopped.\n'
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
  {
    nohup "$server_path" &
    server_pid=$!
  } </dev/null >"$server_log" 2>&1
  for ((attempt = 0; attempt < 100; attempt++)); do
    if ! kill -0 "$server_pid" 2>/dev/null; then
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
  [[ -z "$(find_local_server)" ]] || fail "The local server is already running."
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
