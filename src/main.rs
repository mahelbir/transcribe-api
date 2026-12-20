mod settings;

use std::{
    net::{Ipv4Addr, SocketAddr},
    sync::Arc,
    time::Duration,
};

use tokio::net::TcpListener;
use transcribe_api::{dictation::Dictation, gemini::Gemini, openai, router};

fn print_api_url(address: SocketAddr) {
    println!("http://{address}{}", openai::BASE_PATH);
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let options = settings::Settings::load()?;
    if options.health_check {
        let address = SocketAddr::from((Ipv4Addr::LOCALHOST, options.port));
        let response = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(3))
            .build()?
            .get(format!("http://{address}/health"))
            .send()
            .await?;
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
    let app = router(Arc::new(dictation), openai::router());
    let listener = TcpListener::bind((options.bind_address, options.port)).await?;
    print_api_url(listener.local_addr()?);
    axum::serve(listener, app)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(())
}
