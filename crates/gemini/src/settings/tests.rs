use super::*;
use clap::Parser;

#[derive(Parser)]
struct Command {
    #[command(flatten)]
    options: GeminiOptions,
}

#[test]
fn accepts_a_cookie_value_and_keeps_empty_values_disabled() {
    for cookie in ["", "  ", "test=sample"] {
        let options = Command::parse_from(["server"]).options;
        let source = options
            .resolve(|name| (name == "GEMINI_COOKIE").then(|| cookie.to_owned()))
            .unwrap();
        if cookie.trim().is_empty() {
            assert!(matches!(source, SessionSource::Anonymous));
        } else {
            assert!(matches!(source, SessionSource::Cookie(header) if header == cookie));
        }
    }
}

#[test]
fn rejects_ambiguous_session_sources_unless_a_file_is_explicit() {
    let resolve = |name: &str| match name {
        "GEMINI_COOKIE" => Some("test=sample".into()),
        "GEMINI_COOKIE_FILE" => Some("/tmp/legacy".into()),
        _ => None,
    };
    let options = Command::parse_from(["server"]).options;
    assert!(options.resolve(resolve).is_err());
    let options = Command::parse_from(["server", "--gemini-cookie-file", "/tmp/session"]).options;
    assert!(matches!(
        options.resolve(resolve).unwrap(),
        SessionSource::File(path) if path == std::path::Path::new("/tmp/session")
    ));
}

#[test]
fn keeps_missing_or_blank_cookie_paths_signed_out() {
    for path in [None, Some(""), Some("  ")] {
        let options = Command::parse_from(["server"]).options;
        let source = options
            .resolve(|name| match name {
                "GEMINI_COOKIE_FILE" => path.map(str::to_owned),
                _ => None,
            })
            .unwrap();
        assert!(matches!(source, SessionSource::Anonymous));
    }
}
