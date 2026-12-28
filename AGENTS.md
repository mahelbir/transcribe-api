# Repository Guidelines

## Project structure

Register providers and API formats independently in `src/main.rs`.
Add a provider without editing existing API formats, and vice versa.
Share one `Dictation` across formats for consistent providers and defaults.
Keep these guidelines independent of which integrations are registered.

- If `.reference/` exists, check it for material relevant to the task.
- Give each provider and API format a separate crate under `crates/`.
  Declare its allowed dependencies in `tests/architecture.rs`.
  Run `cargo check --locked -p <package>` alone and again with `--all-targets`
  so tests and other members cannot supply missing dependency features.
- Implement `Provider` for each backend. Keep its sessions, protocol and
  model capabilities in the provider crate.
- Keep each API format's routes, request parsing, response encoding
  and error mapping in its crate. Pass its router through `src/lib.rs` for shared
  authentication and CORS.
- Keep model selection and language precedence in `crates/core/src/lib.rs`.
  Use its shared types for requests, results and errors. Providers must
  stay format-independent. API formats must depend on capabilities, never
  on specific providers or model IDs.
- Use `crates/audio/` for FFmpeg conversion and splitting.
  The `Dockerfile` builds a minimal FFmpeg. When the audio crate needs another
  format, codec, or filter, enable it there too, because a full local FFmpeg
  hides the gap.
- Read shared settings in `src/settings/mod.rs`. Resolve provider options
  in the provider crate. Check shell overrides of `.env` in
  `tests/compose.rs` when wiring settings through `docker-compose.yaml`.
- Keep `api.sh` and `api.bat` symmetric: apply launcher behavior, menu
  options, CLI arguments, and prompts to both scripts together.
- In `docs/providers/`, document provider setup, capabilities and behavior.
  Never include API format details, even in examples.
- In `docs/apis/`, describe the client contract in terms of capabilities.
  Name providers or models only as examples. Link to the provider guide
  for specifics. The instructions must still work with another provider
  that supports the same capability.

## Coding style

Before submitting, run `cargo fmt --all -- --check` and
`cargo clippy --workspace --locked --all-targets -- -D warnings`.

## Testing

Run `cargo test --workspace --locked` for the full suite.
Run `cargo test --locked --test architecture` after changing dependencies.
The audio tests run the real FFmpeg, so install the build `README.md` requires
for a standalone setup.
Place unit tests in the module's `tests.rs`.
Name tests after observable behavior, such as `rejects_duplicate_provider_ids`.

Cover HTTP behavior in `tests/api.rs`. In `tests/adapters.rs`, verify
that one format can use different providers and different formats can
share a provider. Run `cargo test --locked --test adapters`.
Add regression coverage for each fix.
Use generated audio and allow loopback connections for local mock servers.
Test protocol exchanges in the provider crate's `src/tests.rs`.
Health checks and model listings run locally. Report a successful live
transcription only when the provider returns the expected text.
Keep real recordings, session cookies, and network captures out of Git and
pull requests.
