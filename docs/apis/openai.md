# OpenAI-compatible API

Set your app's base URL to `http://127.0.0.1:7718/openai/v1`.
`transcribe-api` sends recordings to your configured provider.
You don't need an OpenAI account.

If you set [`TRANSCRIBE_API_KEY`](../../README.md#configuration), enter the same
key in your app without the `Bearer` prefix.
Keep it separate from provider credentials.
Without a server key, apps that omit `Origin` can leave the key blank or
enter `local` if required.

## Desktop apps

If your app sends `Origin: null`, set `TRANSCRIBE_API_KEY` in `.env` and
restart the server.
The server accepts this origin only for listing models and uploading audio.
It blocks all other origins.

| Error            | Possible cause                                                             |
|------------------|----------------------------------------------------------------------------|
| HTTP 403         | `Origin: null` with no key set on the server                               |
| HTTP 401         | Missing or incorrect client key                                            |
| Connection error | Failed `OPTIONS` preflight, which only requests permission to send the key |

## Upload a recording

If you set a key, export `TRANSCRIBE_API_KEY` in your shell and add
`-H "Authorization: Bearer $TRANSCRIBE_API_KEY"` to both curl commands.

```bash
curl http://127.0.0.1:7718/openai/v1/audio/transcriptions \
  -F file=@recording.m4a \
  -F model=gemini-natural \
  -F language=en
```

The JSON response contains `text`.
Models that return word fragments, such as `gemini-detailed`, also include
`word_parts`.
Add `-F response_format=text` for plain text.

## Models and languages

List the models available on your server.

```bash
curl http://127.0.0.1:7718/openai/v1/models
```

Use the full `id` from the list, such as `gemini-smart` or `gemini-natural`.
You can append a language code, as in `gemini-smart-en-US`.

Omit `model` to use the [default model](../../README.md#model-selection).
Some apps send `whisper-1`, `gpt-transcribe`, `gpt-4o-transcribe` or
`gpt-4o-mini-transcribe` automatically.
If that ID is missing from the list, the server uses the default model.

Send one language hint (`language` or `languages[]`).
It overrides the [model's language suffix](../../README.md#language-selection).

## Limits

- Send one file up to 25 MiB per `multipart/form-data` request.
  The server allows 60 seconds to receive the upload.
  Set your client's timeout to allow for
  [transcription time](../providers/gemini.md#recordings) as well.
- New uploads return HTTP 429 while both transcription slots are busy.
- Leave `prompt` empty and omit `temperature` or set it to zero.
- No streaming, subtitles, timestamps or speaker labels.

[Server setup and providers](../../README.md#supported-integrations)
