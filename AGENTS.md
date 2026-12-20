# Repository Guidelines

## Project structure

`src/main.rs` wires providers and API formats together.
Define routes in each API module and pass its router through `src/lib.rs`
so the local access checks cover every format.

- If `.reference/` exists, check it for material relevant to the task.
- Implement `Provider` for each dictation backend. Share one `Dictation`
  across API formats so they enforce the same concurrency limit.
  Keep model selection and language precedence in `src/dictation.rs`.
  Reserve a slot before reading an upload to reject excess requests early.
- Handle multipart fields, response formats, and HTTP errors in
  `src/openai.rs` and `src/openai/`.
- Keep session and protocol handling in `src/gemini.rs` and `src/gemini/`.
  Use `src/audio.rs` for FFmpeg conversion and splitting.
- The `Dockerfile` builds a minimal FFmpeg. When `src/audio.rs` needs another
  format, codec, or filter, enable it there too, because a full local FFmpeg
  hides the gap.
- Read settings in `src/settings.rs`. Pass each one Docker needs through
  `docker-compose.yaml`, because the container never sees `.env`.
- Update `docs/apis/` for client-facing changes and `docs/providers/` for
  provider behavior.

## Coding style

Before submitting, run `cargo fmt --all -- --check` and
`cargo clippy --locked --all-targets -- -D warnings`.

## Testing

Run `cargo test --locked` for the full suite. The audio tests run the real
FFmpeg, so install the build `README.md` requires for a standalone setup.
Place unit tests in the module's `tests.rs`.
Name tests after observable behavior, such as `rejects_duplicate_provider_ids`.

Cover HTTP behavior in `tests/api.rs` and provider selection in
`tests/adapters.rs`. Run the latter with `cargo test --locked --test adapters`.
Add regression coverage for each fix.
Use generated audio and allow loopback connections for local mock servers.
For Gemini protocol changes, test the exchange in `src/gemini/tests.rs`.
Health checks and model listings run locally. Report a successful live
transcription only when the provider returns the expected text.
Keep real recordings, session cookies, and network captures out of Git and
pull requests.
