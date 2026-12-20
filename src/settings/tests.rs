use super::*;

const BINARY_NAME: &str = env!("CARGO_BIN_NAME");

#[test]
fn command_line_port_wins_with_or_without_a_configured_port() {
    for configured_port in [None, Some("9666"), Some("invalid")] {
        let options = Options::try_parse_from([BINARY_NAME, "--port", "9456"]).unwrap();
        let settings = Settings::resolve(options, |name| match name {
            "PORT" => configured_port.map(str::to_owned),
            _ => None,
        })
        .unwrap();
        assert_eq!(settings.port, 9456);
    }
}

#[test]
fn rejects_invalid_port_overrides_instead_of_using_the_file() {
    for port in ["0", "65536", "abc"] {
        assert!(Options::try_parse_from([BINARY_NAME, "--port", port]).is_err());
    }
}

#[test]
fn requires_a_port_and_rejects_invalid_ports() {
    for port in [None, Some(""), Some("0"), Some("65536"), Some("abc")] {
        let options = Options::try_parse_from([BINARY_NAME]).unwrap();
        let settings = Settings::resolve(options, |name| {
            if name == "PORT" {
                port.map(str::to_owned)
            } else {
                None
            }
        });
        assert!(matches!(settings, Err(message) if message.contains("PORT")));
    }
}

#[test]
fn starts_in_english_with_only_a_port() {
    let options = Options::try_parse_from([BINARY_NAME]).unwrap();
    let settings =
        Settings::resolve(options, |name| (name == "PORT").then(|| "9456".into())).unwrap();
    assert_eq!(settings.port, 9456);
    assert_eq!(settings.bind_address, std::net::Ipv4Addr::LOCALHOST);
    assert!(!settings.health_check);
    assert!(settings.transcribe_api_key.is_none());
    assert!(settings.gemini_cookie_file.is_none());
    assert!(settings.gemini_cookie.is_none());
    assert_eq!(settings.language.as_str(), "en");
}

#[test]
fn enables_api_authentication_only_with_a_nonblank_key() {
    for api_key in ["", "   ", "test-only-secret"] {
        let options = Options::try_parse_from([BINARY_NAME, "--port", "9456"]).unwrap();
        let settings = Settings::resolve(options, |name| {
            (name == "TRANSCRIBE_API_KEY").then(|| api_key.to_owned())
        })
        .unwrap();
        assert_eq!(
            settings.transcribe_api_key.as_deref(),
            (!api_key.trim().is_empty()).then_some(api_key)
        );
    }
}

#[test]
fn rejects_an_unusable_api_key_without_printing_it() {
    let options = Options::try_parse_from([BINARY_NAME, "--port", "9456"]).unwrap();
    let settings = Settings::resolve(options, |name| {
        (name == "TRANSCRIBE_API_KEY").then(|| "secret\nkey".into())
    });
    assert!(matches!(settings, Err(message) if !message.contains("secret")));
}

#[test]
fn health_check_uses_the_configured_port() {
    let options = Options::try_parse_from([BINARY_NAME, "--health-check"]).unwrap();
    let settings =
        Settings::resolve(options, |name| (name == "PORT").then(|| "8532".into())).unwrap();
    assert!(settings.health_check);
    assert_eq!(settings.port, 8532);
}

#[test]
fn preserves_spaces_and_special_characters_in_quoted_cookies() {
    let config = b"GEMINI_COOKIE='name1=example; name2=$sample#test'\n";
    let entries = read_settings(&config[..]).unwrap();
    assert_eq!(
        entries["GEMINI_COOKIE"],
        "name1=example; name2=$sample#test"
    );
}

#[test]
fn accepts_a_cookie_value_and_keeps_empty_values_disabled() {
    for cookie in ["", "  ", "test=sample"] {
        let options = Options::try_parse_from([BINARY_NAME, "--port", "9456"]).unwrap();
        let settings = Settings::resolve(options, |name| {
            (name == "GEMINI_COOKIE").then(|| cookie.to_owned())
        })
        .unwrap();
        assert_eq!(
            settings.gemini_cookie.as_deref(),
            (!cookie.trim().is_empty()).then_some(cookie)
        );
        assert!(settings.gemini_cookie_file.is_none());
    }
}

#[test]
fn rejects_ambiguous_session_sources_unless_a_file_is_explicit() {
    let resolve = |name: &str| match name {
        "PORT" => Some("9456".into()),
        "GEMINI_COOKIE" => Some("test=sample".into()),
        "GEMINI_COOKIE_FILE" => Some("/tmp/legacy".into()),
        _ => None,
    };
    let options = Options::try_parse_from([BINARY_NAME]).unwrap();
    assert!(Settings::resolve(options, resolve).is_err());
    let options =
        Options::try_parse_from([BINARY_NAME, "--gemini-cookie-file", "/tmp/session"]).unwrap();
    let settings = Settings::resolve(options, resolve).unwrap();
    assert_eq!(
        settings.gemini_cookie_file.unwrap(),
        PathBuf::from("/tmp/session")
    );
    assert!(settings.gemini_cookie.is_none());
}

#[test]
fn allows_an_explicit_container_bind_address() {
    let options =
        Options::try_parse_from([BINARY_NAME, "--bind-address", "0.0.0.0", "--port", "9456"])
            .unwrap();
    let settings = Settings::resolve(options, |_| None).unwrap();
    assert_eq!(settings.bind_address, std::net::Ipv4Addr::UNSPECIFIED);
    assert_eq!(settings.port, 9456);
}

#[test]
fn rejects_bind_addresses_unreachable_from_the_local_health_check() {
    for address in ["127.0.0.2", "192.0.2.1"] {
        let options =
            Options::try_parse_from([BINARY_NAME, "--bind-address", address, "--port", "9456"])
                .unwrap();
        assert!(Settings::resolve(options, |_| None).is_err());
    }
}

#[test]
fn reads_personal_settings_and_prioritizes_command_line_over_the_file() {
    let config = b"DICTATION_LANGUAGE=fr\nPORT=9666\nGEMINI_COOKIE_FILE=/tmp/demo\n";
    let entries = read_settings(&config[..]).unwrap();
    let options =
        Options::try_parse_from([BINARY_NAME, "--gemini-cookie-file", "/tmp/override"]).unwrap();
    let settings = Settings::resolve(options, |name| entries.get(name).cloned()).unwrap();
    assert_eq!(settings.port, 9666);
    assert_eq!(
        settings.gemini_cookie_file.unwrap(),
        PathBuf::from("/tmp/override")
    );
    assert_eq!(settings.language.as_str(), "fr");
}

#[test]
fn rejects_invalid_settings_and_keeps_blank_cookie_paths_signed_out() {
    let options = Options::try_parse_from([BINARY_NAME]).unwrap();
    let invalid = Settings::resolve(options, |name| match name {
        "PORT" => Some("9456".into()),
        "DICTATION_LANGUAGE" => Some("!".into()),
        _ => None,
    });
    assert!(invalid.is_err());
    let options = Options::try_parse_from([BINARY_NAME]).unwrap();
    let settings = Settings::resolve(options, |name| match name {
        "PORT" => Some("9456".into()),
        "GEMINI_COOKIE_FILE" => Some(String::new()),
        _ => None,
    })
    .unwrap();
    assert!(settings.gemini_cookie_file.is_none());
}
