use std::{
    fs,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

use cookie::Cookie;
use reqwest::header::{AUTHORIZATION, COOKIE, HeaderMap, HeaderValue};
use sha1::{Digest, Sha1};

use crate::dictation::DictationError;

#[cfg(test)]
mod tests;

pub const ORIGIN: &str = "https://gemini.google.com";

pub struct Session(Option<Account>);

struct Account {
    cookie: HeaderValue,
    signatures: Vec<(&'static str, String)>,
}

impl Session {
    pub fn load(cookie_file: Option<&Path>) -> Result<Self, &'static str> {
        let Some(path) = cookie_file else {
            return Ok(Self(None));
        };
        let contents = fs::read_to_string(path).map_err(|_| "Cannot read cookie file")?;
        Self::parse(&contents)
    }

    pub fn parse(contents: &str) -> Result<Self, &'static str> {
        let line = contents.trim();
        let line = line.strip_prefix("Cookie:").unwrap_or(line).trim();
        let mut cookie = HeaderValue::from_str(line).map_err(|_| "Expected one Cookie header")?;
        cookie.set_sensitive(true);
        let parsed = Cookie::split_parse(line)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| "Invalid Google cookie")?;
        let mut signatures = Vec::new();
        for (name, scheme) in [
            ("SAPISID", "SAPISIDHASH"),
            ("__Secure-1PAPISID", "SAPISID1PHASH"),
            ("__Secure-3PAPISID", "SAPISID3PHASH"),
        ] {
            if let Some(part) = parsed
                .iter()
                .find(|c| c.name() == name && !c.value().is_empty())
            {
                signatures.push((scheme, part.value().to_owned()));
            }
        }
        if signatures.is_empty() {
            return Err("Missing Google session in cookie");
        }
        Ok(Self(Some(Account { cookie, signatures })))
    }

    pub fn endpoint(&self) -> &'static str {
        if self.0.is_some() {
            "https://speechs3proto2-pa.clients6.google.com/s3web/prod/streaming/channel"
        } else {
            "https://speechs3proto2-pa.googleapis.com/s3web/prod/streaming/channel"
        }
    }

    pub fn fetch_site(&self) -> &'static str {
        if self.0.is_some() {
            "same-site"
        } else {
            "cross-site"
        }
    }

    pub fn speech_headers(&self) -> HeaderMap {
        let mut headers = HeaderMap::new();
        if let Some(account) = &self.0 {
            headers.insert(COOKIE, account.cookie.clone());
        }
        headers
    }

    pub fn opening_headers(&self) -> Result<HeaderMap, DictationError> {
        let mut headers = self.speech_headers();
        if let Some(account) = &self.0 {
            let instant = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|_| DictationError::Unavailable)?
                .as_secs();
            let signatures = account
                .signatures
                .iter()
                .map(|(scheme, secret)| {
                    let digest = Sha1::digest(format!("{instant} {secret} {ORIGIN}").as_bytes());
                    format!(
                        "{scheme} {instant}_{:x}",
                        bytes::Bytes::copy_from_slice(&digest)
                    )
                })
                .collect::<Vec<_>>();
            let mut authorization = HeaderValue::from_str(&signatures.join(" "))
                .map_err(|_| DictationError::Authentication)?;
            authorization.set_sensitive(true);
            headers.insert(AUTHORIZATION, authorization);
            headers.insert("x-goog-authuser", HeaderValue::from_static("0"));
            headers.insert(
                "x-goog-encode-response-if-executable",
                HeaderValue::from_static("base64"),
            );
        }
        Ok(headers)
    }
}

pub fn web_key(page: &str) -> Result<String, DictationError> {
    page.split_once("\"VVlN6d\":\"")
        .and_then(|(_, fields)| fields.split_once('"'))
        .map(|(web_key, _)| web_key)
        .filter(|web_key| {
            web_key.len() == 39
                && web_key.starts_with("AIza")
                && web_key
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        })
        .map(str::to_owned)
        .ok_or(DictationError::Upstream)
}
