mod settings;

use std::{
    net::{Ipv4Addr, SocketAddr},
    sync::Arc,
    time::Duration,
};

use tokio::net::TcpListener;
use transcribe_api::{dictation::Dictation, gemini::Gemini, openai, router_with_api_key};

fn print_api_url(address: SocketAddr) {
    println!("http://{address}{}", openai::BASE_PATH);
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let options = settings::Settings::load()?;
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, options.port));
    if options.health_check {
        let mut request = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(3))
            .build()?
            .get(format!("http://{address}/health"));
        if let Some(api_key) = &options.transcribe_api_key {
            request = request.bearer_auth(api_key);
        }
        let response = request.send().await?;
        if !response.status().is_success() {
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
    let app = router_with_api_key(
        Arc::new(dictation),
        openai::router(),
        options.transcribe_api_key.as_deref(),
    );
    let listener = TcpListener::bind((options.bind_address, options.port)).await?;
    print_api_url(address);
    axum::serve(listener, app)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(())
}
