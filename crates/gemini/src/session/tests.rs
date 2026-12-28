use super::*;
use std::io::Write;

#[test]
fn accepts_an_inline_session_without_echoing_invalid_input() {
    let session = Session::parse("Cookie: SAPISID=sample; __Secure-1PSID=fake").unwrap();
    assert!(session.speech_headers()["cookie"].is_sensitive());
    assert!(session.opening_headers().unwrap()["authorization"].is_sensitive());
    assert!(Session::parse("SAPISID=sample\nOther: fake").is_err());
    let error = Session::parse("other=private").err().unwrap();
    assert!(!error.contains("private"));
}

#[test]
fn starts_without_any_account_headers_by_default() {
    let session = Session::load(None).unwrap();
    let headers = session.opening_headers().unwrap();
    assert!(!headers.contains_key("cookie"));
    assert!(!headers.contains_key("authorization"));
    assert_eq!(
        session.endpoint(),
        "https://speechs3proto2-pa.googleapis.com/s3web/prod/streaming/channel"
    );
}

#[test]
fn accepts_only_explicit_cookie_input_and_marks_credentials_sensitive() {
    let mut file = tempfile::NamedTempFile::new().unwrap();
    writeln!(file, "SAPISID=example; __Secure-1PSID=fake").unwrap();
    let session = Session::load(Some(file.path())).unwrap();
    assert!(
        session
            .endpoint()
            .starts_with("https://speechs3proto2-pa.clients6.google.com/")
    );
    let headers = session.opening_headers().unwrap();
    assert!(headers["authorization"].is_sensitive());
    assert!(session.speech_headers()["cookie"].is_sensitive());
    assert!(!session.speech_headers().contains_key("authorization"));
    writeln!(file, "Other: header").unwrap();
    assert!(Session::load(Some(file.path())).is_err());
}

#[test]
fn selects_the_web_configuration_and_rejects_missing_or_partial_keys() {
    let fixture = r#"{"VVlN6d":"AIza00000000000000000000000000000000000"}"#;
    assert_eq!(web_key(fixture).unwrap().len(), 39);
    assert!(web_key("consent").is_err());
    assert!(web_key(r#"{"VVlN6d":"short"}"#).is_err());
}
