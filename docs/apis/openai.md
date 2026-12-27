# OpenAI-compatible API

Set your app’s base URL to `http://127.0.0.1:7718/openai/v1` or replace `127.0.0.1:7718` with your server’s address.
`transcribe-api` sends recordings to your configured provider.
You don't need an OpenAI account.

## API key

Set [`TRANSCRIBE_API_KEY`](../../README.md#configuration) in `.env`, restart the server, and enter the same key in your app’s **API Key** field.

If no key is configured, leave the field blank or enter `local` if your app requires a value.

## Upload a recording

If you set a key, export `TRANSCRIBE_API_KEY` in your shell and add
`-H "Authorization: Bearer $TRANSCRIBE_API_KEY"` to curl commands.

```bash
curl http://127.0.0.1:7718/openai/v1/audio/transcriptions \
  -F file=@recording.m4a \
  -F model=gemini-smart \
  -F language=en
```

The JSON response contains `text`.
Models that return word fragments, such as `gemini-detailed`, also include
`word_parts`.
Add `-F response_format=text` for plain text.

For more details, see [OpenAI’s transcription API reference][transcriptions].

[transcriptions]: https://developers.openai.com/api/reference/resources/audio/subresources/transcriptions/methods/create/

## Models and languages

List the models available on your server.

```bash
curl http://127.0.0.1:7718/openai/v1/models
```

Use the full `id` from the list, such as `gemini-smart`. You can append a language code, as in `gemini-smart-en-US`.

Omit `model` or leave it blank to use the
[default model](../../README.md#model-selection).
If your app sends an unknown model ID, the server logs a warning and
uses the default model.

Send one language hint (`language` or `languages[]`).
It overrides the [model's language suffix](../../README.md#language-selection).
An invalid language suffix on a known model returns HTTP 400.

## Limits

- Send one file per `multipart/form-data` request.
- Set your client's timeout to cover both the upload and transcription.
- Leave `prompt` empty and omit `temperature` or set it to zero.
- No streaming, subtitles, timestamps or speaker labels.
