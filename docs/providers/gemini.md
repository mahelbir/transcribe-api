# Gemini dictation

`transcribe-api` uses the same dictation interface as the microphone in the
[Gemini web app](https://gemini.google.com/).
This unofficial interface may change.
It doesn't use Google AI Studio.
You don't need a Gemini API key, Google account or
[session cookies](#optional-google-session).

## Models

| Model ID                 | What to expect                                                         |
|--------------------------|------------------------------------------------------------------------|
| `gemini-smart` (default) | Applies spoken corrections and may drop earlier sentences.             |
| `gemini-natural`         | Preserves more of your speech, including repetitions and false starts. |
| `gemini-detailed`        | Returns word fragments alongside the transcript.                       |

If you say “Monday, sorry, Tuesday”, `gemini-smart` may keep only “Tuesday”.
Choose `gemini-natural` to keep the correction itself.

## Language selection

Without a language hint, `gemini-smart` detects the language from the audio.
It can follow language changes within a recording.

`gemini-natural` and `gemini-detailed` use `DICTATION_LANGUAGE` when you omit
the hint. The default is `en`.

## Streaming and segment times

All three models stream text as Gemini finalizes it.
Natural and Detailed can send several updates during a session.
Smart may keep revising the text until the session ends, so you may receive
the entire transcript in one update.

Only `gemini-detailed` provides segment timestamps.
Each segment can include silence around the speech.
Gemini doesn't provide timestamps for individual words.

## Recordings

Upload WAV, WebM, M4A, MP4, MP3, FLAC, AAC or Ogg audio.

For recordings up to and including 60 seconds, the server sends up to
128,000 bytes per request without adding delays, regardless of the model.
For longer recordings, the server uses the selected model's settings.

| Model             | Bytes per audio request | Upload speed   |
|-------------------|------------------------:|----------------|
| `gemini-smart`    |                  24,000 | 6×             |
| `gemini-natural`  |                  64,000 | 4×             |
| `gemini-detailed` |                  64,000 | Uncapped       |

Upload speeds are relative to real time.
Sending audio too quickly can cause Gemini to miss speech or spoken corrections.
These limits help prevent that without changing the audio itself.

For example, a two-minute recording takes at least 20 seconds to upload
at 6× and 30 seconds at 4×.
Allow extra time for conversion, network delays and Gemini's reply.

Each Gemini model handles up to three minutes per dictation session.
When more than three minutes remain, the server splits the recording
at the quietest point between 2:55 and 3:00 in the current session.
A cut can split a word.
The server keeps the same upload settings for all parts, including a short
final part, and joins the transcripts in order.
Gemini can miss spoken corrections within a session.
A correction in a later session cannot change an earlier transcript.

## Optional Google session

Leave the session settings unset for cookie-free dictation (the default).
Replace the placeholders with cookie pairs from one Google session.
Restart after adding cookies or replacing expired ones.

In `.env`, use one line and single quotes to preserve spaces, `$` and `#`.

```dotenv
GEMINI_COOKIE='name1=value1; name2=value2'
```

### Cookie file

For standalone runs, save one line of plain text outside the project folder.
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
