# transcribe-api

[![license](https://img.shields.io/github/license/mahelbir/transcribe-api.svg)](https://github.com/mahelbir/transcribe-api/blob/HEAD/LICENSE)

A self-hosted speech-to-text gateway written in Rust.
The server sends recordings to a dictation provider and returns the transcript in the API format your app expects.

## Supported Integrations

- **API formats**
    - [OpenAI](docs/apis/openai.md)
- **Dictation providers**
    - [Gemini](docs/providers/gemini.md) uses web dictation with optional Google session cookies and no Google
      AI Studio.

## Usage

### Docker

```bash
git clone https://github.com/mahelbir/transcribe-api.git
cd transcribe-api
cp .env.example .env
docker compose up -d --build --wait
```

After cloning, you can also use **Start with Docker** in the
[launcher](#launcher) to build and start the container in the background.

Compose uses the `recordings` volume for temporary audio files.
Allow space for the original upload and about 110 MiB per hour of decoded audio.
The server releases these files when the request finishes or is cancelled.

### Manual

**Requirements**

- Rust and Cargo
- For Gemini, FFmpeg with `fd` and `libopus` support

```bash
git clone https://github.com/mahelbir/transcribe-api.git
cd transcribe-api
cp .env.example .env
cargo run --release --locked
```

The [launcher](#launcher) offers two local modes.

- **Start locally (foreground)** keeps the server in your terminal.
- **Start locally (background)** lets you close the terminal once the
  server is ready.

### Launcher

- **macOS or Linux:** `./api.sh`
- **Windows:** `.\api.bat`

The launcher checks dependencies and creates `.env` from
[`.env.example`](.env.example) if `.env` is missing.
The server checks FFmpeg when it starts Gemini.

The first build can take a few minutes.
Copy the URL for your app’s API format from the launcher into your app.

### Health Check

Open `http://127.0.0.1:7718` to check the server without contacting a provider.
If you changed `PORT`, use that port instead of `7718`.

## Configuration

| `.env` variable         | Default                  | Description                                                                          |
|-------------------------|--------------------------|--------------------------------------------------------------------------------------|
| `PORT`                  | `7718` in `.env.example` | Required local TCP port.                                                             |
| `TRANSCRIBE_API_KEY`    | None                     | Optional [API key](#api-key) shared by all clients.                                  |
| `DICTATION_LANGUAGE`    | `en`                     | Default language for transcription.                                                  |
| `GEMINI_COOKIE`         | None                     | Optional [Google session cookies](docs/providers/gemini.md#optional-google-session). |

### API Key

Without an API key, any website that can reach the server can submit recordings and read the responses.

Set `TRANSCRIBE_API_KEY` in `.env` and enter the same key in your app’s **API Key** field.
Restart the standalone server or run `docker compose up -d --force-recreate` to apply the change.

### Model Selection

[Gemini](docs/providers/gemini.md) is the default provider for all API formats.
If your app omits the model or leaves it blank, the server uses the
provider’s default model.
For unknown model IDs, the server uses the same default and logs a warning
with both model IDs.

### Language Selection

Set `language` in your app or append a language code to the full model ID.
For US English, add `-en-US` to `gemini-natural` to get `gemini-natural-en-US`.
The server checks `language` first, then the suffix, then `DICTATION_LANGUAGE`.

## How to Update

Run `git pull` in the project folder, then rebuild with Docker or Cargo.

## Support

If this project helps you, please consider giving it a [Star ⭐️](https://github.com/mahelbir/transcribe-api) on
GitHub.
This will encourage us to continue developing and maintaining this project.
