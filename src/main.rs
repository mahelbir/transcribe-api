mod settings;

use std::{
    net::{Ipv4Addr, SocketAddr},
    sync::Arc,
    time::Duration,
};

use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;
use transcribe_api::{
    HEALTH_BODY, HEALTH_PATH, dictation::Dictation, gemini::Gemini, openai, router_with_api_key,
};

fn print_api_url(address: SocketAddr) {
    println!("http://{address}{}", openai::BASE_PATH);
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let options = settings::Settings::load()?;
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, options.port));
    if options.health_check {
        let response = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(3))
            .build()?
            .get(format!("http://{address}{HEALTH_PATH}"))
            .send()
            .await?;
        if response.status() != reqwest::StatusCode::OK
            || response.content_length() != Some(HEALTH_BODY.len() as u64)
            || response.bytes().await? != HEALTH_BODY
        {
            return Err("Local health check failed".into());
        }
        print_api_url(address);
        return Ok(());
    }
    let provider = match options.gemini_cookie.as_deref() {
        Some(cookie) => Gemini::with_cookie(cookie)?,
        None => Gemini::new(options.gemini_cookie_file.as_deref())?,
    };
    let dictation = Dictation::new(provider)?.with_language(options.language);
    let shutdown = CancellationToken::new();
    let app = router_with_api_key(
        Arc::new(dictation),
        openai::router_with_shutdown(shutdown.clone()),
        options.transcribe_api_key.as_deref(),
    );
    let listener = TcpListener::bind((options.bind_address, options.port)).await?;
    print_api_url(address);
    axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            let _ = tokio::signal::ctrl_c().await;
            shutdown.cancel();
        })
        .await?;
    Ok(())
}
