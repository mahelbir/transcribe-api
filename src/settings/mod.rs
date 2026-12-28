use clap::Parser;
use std::{
    collections::HashMap,
    env,
    fs::File,
    io::{self, Read},
    net::Ipv4Addr,
    num::NonZeroU16,
};
use transcribe_api::dictation::{LANGUAGE_DEFAULT, Language, parse_language};

#[cfg(test)]
mod tests;

const TRANSCRIBE_API_KEY: &str = "TRANSCRIBE_API_KEY";

#[derive(Parser)]
pub struct Options {
    #[arg(long, help = "Check the local health endpoint and exit")]
    health_check: bool,
    #[arg(long, default_value_t = Ipv4Addr::LOCALHOST)]
    bind_address: Ipv4Addr,
    #[arg(long, help = "Override PORT for this run")]
    port: Option<NonZeroU16>,
}

pub struct Settings {
    pub health_check: bool,
    pub bind_address: Ipv4Addr,
    pub port: u16,
    pub transcribe_api_key: Option<String>,
    pub language: Language,
}

fn read_settings(reader: impl Read) -> Result<HashMap<String, String>, &'static str> {
    dotenvy::from_read_iter(reader)
        .collect::<Result<_, _>>()
        .map_err(|_| "Invalid .env file")
}

impl Settings {
    pub fn load(options: Options) -> Result<(Self, impl Fn(&str) -> Option<String>), &'static str> {
        if let Err(env::VarError::NotUnicode(_)) = env::var(TRANSCRIBE_API_KEY) {
            return Err("TRANSCRIBE_API_KEY must be valid UTF-8.");
        }
        let file = match File::open(".env") {
            Ok(reader) => read_settings(reader)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => HashMap::new(),
            Err(_) => return Err("Cannot open .env"),
        };
        let setting = move |name: &str| env::var(name).ok().or_else(|| file.get(name).cloned());
        Ok((Self::resolve(options, &setting)?, setting))
    }

    fn resolve(
        options: Options,
        setting: impl Fn(&str) -> Option<String>,
    ) -> Result<Self, &'static str> {
        if !matches!(
            options.bind_address,
            Ipv4Addr::LOCALHOST | Ipv4Addr::UNSPECIFIED
        ) {
            return Err("Use 127.0.0.1 locally or 0.0.0.0 in Docker.");
        }
        let language = parse_language(
            &setting("DICTATION_LANGUAGE").unwrap_or_else(|| LANGUAGE_DEFAULT.to_owned()),
        )?;
        let port = match options.port {
            Some(port) => port,
            None => setting("PORT")
                .ok_or("Pass --port or set PORT in the environment or .env.")?
                .parse::<NonZeroU16>()
                .map_err(|_| "PORT must be an integer from 1 to 65535.")?,
        };
        let transcribe_api_key =
            setting(TRANSCRIBE_API_KEY).filter(|entry| !entry.trim().is_empty());
        if let Some(api_key) = &transcribe_api_key
            && !api_key.bytes().all(|byte| byte.is_ascii_graphic())
        {
            return Err("TRANSCRIBE_API_KEY must contain printable ASCII without spaces.");
        }
        Ok(Self {
            health_check: options.health_check,
            bind_address: options.bind_address,
            port: port.get(),
            transcribe_api_key,
            language,
        })
    }
}
