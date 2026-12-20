#!/bin/bash
set -euo pipefail

fail() {
  printf '%s\n' "$1" >&2
  exit 1
}

usage() {
  printf 'Usage: ./start.sh [docker|local]\n' >&2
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

start_local() {
  if ! rustc --version >/dev/null 2>&1 || ! cargo --version >/dev/null 2>&1; then
    fail "Install Rust and Cargo from https://rustup.rs/ and reopen the terminal."
  fi

  if ! ffmpeg -hide_banner -protocols 2>/dev/null |
      grep -E '^[[:space:]]*fd[[:space:]]*$' >/dev/null ||
      ! ffmpeg -hide_banner -encoders 2>/dev/null |
      grep -w libopus >/dev/null; then
    fail "Install FFmpeg with fd and libopus from https://ffmpeg.org/download.html"
  fi

  exec cargo run --release --locked
}

main() {
  (( $# <= 1 )) || usage
  local launch_mode="${1:-}"
  if (( $# == 0 )); then
    printf '1. Start with Docker\n2. Start without Docker\nChoose 1 or 2: '
    IFS= read -r launch_mode || usage
    case "${launch_mode}" in
      1) launch_mode=docker ;;
      2) launch_mode=local ;;
      *) usage ;;
    esac
  fi
  [[ "${launch_mode}" == docker || "${launch_mode}" == local ]] || usage

  cd -- "$(dirname -- "${BASH_SOURCE[0]}")"
  if [[ ! -e .env && ! -L .env ]]; then
    (umask 077 && cp -n .env.example .env) || fail "Cannot create .env."
  fi
  [[ -f .env && -r .env ]] || fail "Cannot read .env."

  if [[ "${launch_mode}" == docker ]]; then
    start_docker
  else
    start_local
  fi
}

main "$@"
