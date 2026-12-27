# transcribe-api

[![license](https://img.shields.io/github/license/mahelbir/transcribe-api.svg)](https://github.com/mahelbir/transcribe-api/blob/HEAD/LICENSE)

A local speech-to-text server written in Rust.
The server sends recordings to a dictation provider and returns the
transcript in the API format your app expects.

## Supported Integrations

- **API formats**
    - [OpenAI](docs/apis/openai.md)
- **Dictation providers**
    - [Gemini](docs/providers/gemini.md) uses web dictation with or without
      Google session cookies. It doesn't use Google AI Studio.

## Usage

Keep the server on localhost.
It accepts two recordings at a time.

### Docker

```bash
git clone https://github.com/mahelbir/transcribe-api.git
cd transcribe-api
cp .env.example .env
docker compose up -d --build --wait
```

After cloning, you can also use **Start with Docker** in the
[launcher](#launcher) to build and start the container in the background.

### Manual

**Requirements**

- Rust and Cargo
- FFmpeg with `fd` and `libopus` support

```bash
git clone https://github.com/mahelbir/transcribe-api.git
cd transcribe-api
cp .env.example .env
cargo run --release --locked
```

The [launcher](#launcher) offers two local modes.

- **Start locally (foreground)** keeps the server in your terminal.
- **Start locally (background)** lets you close the terminal once the
  server is ready. Output goes to `target/transcribe-api.log`.
  On macOS, you can also quit the terminal app. The server runs until you
  stop it or log out.
  On Windows, errors go to `target/transcribe-api.err`.

### Launcher

Open the launcher from the project folder.

- On **macOS or Linux**, run `./api.sh`.
- On **Windows**, run `.\api.bat` or double-click `api.bat`.

The launcher checks dependencies and creates `.env` from
[`.env.example`](.env.example) if `.env` is missing.
The first build can take a few minutes.
When the launcher prints the API URL, paste it into your app.

### Health Check

Check the server without contacting a dictation provider.
`http://127.0.0.1:7718`

## Configuration

| `.env` variable      | Description                                                                          |
|----------------------|--------------------------------------------------------------------------------------|
| `PORT`               | Required local TCP port. The template uses `7718`.                                   |
| `TRANSCRIBE_API_KEY` | Optional API key shared by all clients.                                              |
| `DICTATION_LANGUAGE` | Default language for transcription (`en`).                                           |
| `GEMINI_COOKIE`      | Optional [Google session cookies](docs/providers/gemini.md#optional-google-session). |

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
