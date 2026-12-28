# OpenAI-compatible API

Set your app’s base URL to `http://127.0.0.1:7718/openai/v1` or replace `127.0.0.1:7718` with your server’s address.
`transcribe-api` sends recordings to your configured provider.
You don't need an OpenAI account.

If you haven’t set a [server API key](../../README.md#api-key), leave your app’s **API Key** field blank or enter
`local` if required.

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

For default and streaming requests, omit `model` or leave it blank to use the
[default model](../../README.md#model-selection).
In both modes, the server logs a warning and uses the default model if
your app sends an unknown model ID.

You can send one language hint (`language` or `languages[]`).
It overrides the [model's language suffix](../../README.md#language-selection).
An invalid language suffix on a known model returns HTTP 400.

For automatic detection, omit both the hint and the suffix.
Models without this capability use `DICTATION_LANGUAGE` instead.

## Compatibility

| Mode               | Multipart fields                           | Response                 |
|--------------------|--------------------------------------------|--------------------------|
| Default            | `file`, optional `model`                   | JSON or plain text       |
| Streaming          | Add `stream=true` or `stream=1`            | Server-sent events       |
| Segment timestamps | `model` and `response_format=verbose_json` | JSON with timed segments |

### Supported

All models support `response_format=json` (the default), plain text and
streaming.
To stream, add `-F stream=true` to the upload example and keep the JSON format.
Streaming starts after the file upload.
Live microphone input isn't supported.

Append each `transcript.text.delta` event's `delta` exactly as received.
Each piece is final.
Some models send the entire transcript in one piece.
On success, `transcript.text.done` contains the full transcript in `text`.

For segment timestamps, explicitly select a model that supports them.
For example, with [Gemini](../providers/gemini.md#streaming-and-segment-times),
use `model=gemini-detailed`. 
With `response_format=verbose_json`, `timestamp_granularities[]=segment` is optional.
The response includes `text`, total `duration` in seconds, `language` and
`segments`.
The `language` field reports the language the server sent to the provider.

Each segment includes a zero-based `id`, `text`, `start` and `end`.
Both times are in seconds from the start of the recording, even across
dictation sessions.
The server returns HTTP 502 if segment times are missing or inconsistent.

Strict SDK validation may fail because the server omits `avg_logprob`,
`compression_ratio`, `no_speech_prob`, `seek`, `temperature` and `tokens`
from each segment.

### Ignored

The server accepts `prompt`, `temperature` and `keywords` without using them.
You can repeat `keywords` or its alias `keywords[]`.
On success, the `X-Ignored-Parameters` response header lists each supplied
name once, without values.
Both keyword forms appear as `keywords`.

### Unsupported

The server returns HTTP 400 for these requests.

- Streaming with `text` or `verbose_json`.
- `verbose_json` with a missing, blank or unknown model ID, or a model that
  lacks segment timestamps.
- `timestamp_granularities[]` without `verbose_json`.
- Word timestamps, speaker diarization, logprobs, subtitles (`srt` or `vtt`),
  unknown fields or unsupported response formats.

## Limits

- Send one file per `multipart/form-data` request.
- Set your client's timeout to cover both the upload and transcription.
