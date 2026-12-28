mod settings;

use std::{
    net::{Ipv4Addr, SocketAddr},
    sync::Arc,
    time::Duration,
};

use clap::Parser;
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;
use transcribe_api::{
    HEALTH_BODY, HEALTH_PATH, dictation::Dictation, gemini, openai, router_with_api_key,
};

#[derive(Parser)]
#[command(version, about = "Local dictation server")]
struct Command {
    #[arg(long, hide = true, conflicts_with = "health_check")]
    check_setup: bool,
    #[command(flatten)]
    server: settings::Options,
    #[command(flatten)]
    gemini: gemini::settings::GeminiOptions,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let command = Command::parse();
    let (options, setting) = settings::Settings::load(command.server)?;
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, options.port));
    let shutdown = CancellationToken::new();
    let apis = [openai::router_with_shutdown(shutdown.clone())];
    let paths = apis.each_ref().map(|api| api.base_path);
    let print_api_urls = || {
        for path in paths {
            println!("http://{address}{path}");
        }
    };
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
        print_api_urls();
        return Ok(());
    }
    let provider = command.gemini.build(setting).await?;
    let dictation = Dictation::new(provider)?.with_language(options.language);
    let app = router_with_api_key(
        Arc::new(dictation),
        apis,
        options.transcribe_api_key.as_deref(),
    );
    if command.check_setup {
        return Ok(());
    }
    let listener = TcpListener::bind((options.bind_address, options.port)).await?;
    print_api_urls();
    axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            let _ = tokio::signal::ctrl_c().await;
            shutdown.cancel();
        })
        .await?;
    Ok(())
}
