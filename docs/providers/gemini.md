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

`gemini-smart` keeps up to three minutes of speech in one dictation session.
Gemini can apply spoken corrections within a session, but it may miss some.
The server sends up to four seconds of audio per second on average.
Allow at least 45 seconds for a three-minute recording, plus time for
conversion and Gemini's reply.

The server splits longer recordings at the quietest point in the last
five seconds of each three-minute window.
`gemini-natural` and `gemini-detailed` use 30-second windows.
A cut can split a word.
Each part starts a new session, so a correction in one part can't
change the transcript of an earlier part.
The server joins the transcripts in order.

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
