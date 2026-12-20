# Gemini dictation

`transcribe-api` uses the same dictation interface as the microphone in the
[Gemini web app](https://gemini.google.com/).
This unofficial interface may change.
It doesn't use Google AI Studio.
You don't need a Gemini API key, Google account or
[session cookies](#optional-google-session).

## Models

| Model ID | What to expect |
| --- | --- |
| `gemini-smart` (default) | Applies spoken corrections and may drop earlier sentences. |
| `gemini-natural` | Preserves more of your speech, including repetitions and false starts. |
| `gemini-detailed` | Returns word fragments alongside the transcript. |

If you say “Monday, sorry, Tuesday”, `gemini-smart` may keep only “Tuesday”.
Choose `gemini-natural` to keep the correction itself.

## Recordings

Upload up to 30 minutes of WAV, WebM, M4A, MP4, MP3, FLAC, AAC or Ogg audio.
For recordings over 30 seconds, the server splits the audio at quieter
points every 25 to 30 seconds and transcribes the parts in order.
A cut can split a word.

## Optional Google session

Leave the session settings unset for cookie-free dictation (the default).
To use your Google session, set `GEMINI_COOKIE` in `.env` to the cookie
pairs from one session and restart the server.

### Cookie file

For standalone runs, save the cookie pairs on one line in a plain text file.
The `Cookie:` prefix is optional.

```text
name1=value1; name2=value2
```

Set `GEMINI_COOKIE_FILE` to the path or pass
`--gemini-cookie-file /path/to/google.cookie`.
`--gemini-cookie-file` overrides both environment variables.
Without it, set only one of `GEMINI_COOKIE` and `GEMINI_COOKIE_FILE`.

Keep other sites' cookies out of the file.
The server reads it once at startup and sends the entire line to Google's
dictation service without filtering by domain.
It doesn't read browser cookie databases.
