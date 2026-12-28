use std::path::PathBuf;

use crate::Gemini;

#[cfg(test)]
mod tests;

#[derive(clap::Args)]
pub struct GeminiOptions {
    #[arg(long, help = "Use a local Cookie header file for Gemini")]
    gemini_cookie_file: Option<PathBuf>,
}

enum SessionSource {
    Cookie(String),
    File(PathBuf),
    Anonymous,
}

impl GeminiOptions {
    fn resolve(
        self,
        setting: impl Fn(&str) -> Option<String>,
    ) -> Result<SessionSource, &'static str> {
        if let Some(path) = self.gemini_cookie_file {
            return Ok(SessionSource::File(path));
        }
        let optional = |name: &str| setting(name).filter(|entry| !entry.trim().is_empty());
        match (optional("GEMINI_COOKIE"), optional("GEMINI_COOKIE_FILE")) {
            (Some(_), Some(_)) => Err("Set either GEMINI_COOKIE or GEMINI_COOKIE_FILE"),
            (Some(cookie), None) => Ok(SessionSource::Cookie(cookie)),
            (None, Some(path)) => Ok(SessionSource::File(path.into())),
            (None, None) => Ok(SessionSource::Anonymous),
        }
    }

    pub async fn build(
        self,
        setting: impl Fn(&str) -> Option<String>,
    ) -> Result<Gemini, &'static str> {
        let provider = match self.resolve(setting)? {
            SessionSource::Cookie(cookie) => Gemini::with_cookie(&cookie),
            SessionSource::File(path) => Gemini::new(Some(&path)),
            SessionSource::Anonymous => Gemini::new(None),
        }?;
        transcribe_audio::check_ffmpeg().await?;
        Ok(provider)
    }
}
