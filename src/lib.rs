pub use transcribe_core as dictation;
pub use transcribe_gemini as gemini;

use axum::{
    Router,
    extract::{Request, State},
    http::{HeaderMap, Method, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
};
use dictation::Dictation;
use std::sync::Arc;
use subtle::ConstantTimeEq;
use tower_http::cors::{Any, CorsLayer};

pub const HEALTH_PATH: &str = "/";
pub const HEALTH_BODY: &str = r#"{"status":"ok"}"#;

pub struct ApiFormat {
    pub base_path: &'static str,
    pub routes: Router<Arc<Dictation>>,
    pub cors: CorsLayer,
    pub unauthorized: fn() -> Response,
}

impl IntoIterator for ApiFormat {
    type Item = Self;
    type IntoIter = std::iter::Once<Self>;

    fn into_iter(self) -> Self::IntoIter {
        std::iter::once(self)
    }
}

pub mod openai {
    use super::ApiFormat;
    use tokio_util::sync::CancellationToken;
    pub use transcribe_openai::BASE_PATH;

    pub fn router() -> ApiFormat {
        router_with_shutdown(CancellationToken::new())
    }

    pub fn router_with_shutdown(shutdown: CancellationToken) -> ApiFormat {
        ApiFormat {
            base_path: BASE_PATH,
            routes: transcribe_openai::routes(shutdown),
            cors: transcribe_openai::cors(),
            unauthorized: transcribe_openai::unauthorized,
        }
    }
}

fn has_api_key(headers: &HeaderMap, transcribe_api_key: &str) -> bool {
    let mut credentials = headers.get_all(header::AUTHORIZATION).iter();
    let (Some(authorization), None) = (credentials.next(), credentials.next()) else {
        return false;
    };
    let Some((scheme, token)) = authorization
        .to_str()
        .ok()
        .and_then(|auth| auth.split_once(' '))
    else {
        return false;
    };
    scheme.eq_ignore_ascii_case("Bearer")
        && bool::from(token.as_bytes().ct_eq(transcribe_api_key.as_bytes()))
}

#[derive(Clone)]
struct Authentication {
    api_key: Arc<str>,
    unauthorized: fn() -> Response,
}

async fn check_api_key(
    State(auth): State<Authentication>,
    request: Request,
    next: Next,
) -> Response {
    if !has_api_key(request.headers(), &auth.api_key) {
        return (
            StatusCode::UNAUTHORIZED,
            [(header::WWW_AUTHENTICATE, "Bearer")],
            (auth.unauthorized)(),
        )
            .into_response();
    }
    next.run(request).await
}

pub fn router(dictation: Arc<Dictation>, apis: impl IntoIterator<Item = ApiFormat>) -> Router {
    router_with_api_key(dictation, apis, None)
}

fn protect_routes(
    routes: Router<Arc<Dictation>>,
    api_key: Option<&Arc<str>>,
    unauthorized: fn() -> Response,
    cors: CorsLayer,
) -> Router<Arc<Dictation>> {
    let routes = match api_key {
        Some(api_key) => routes.layer(middleware::from_fn_with_state(
            Authentication {
                api_key: api_key.clone(),
                unauthorized,
            },
            check_api_key,
        )),
        None => routes,
    };
    routes.layer(cors)
}

pub fn router_with_api_key(
    dictation: Arc<Dictation>,
    apis: impl IntoIterator<Item = ApiFormat>,
    transcribe_api_key: Option<&str>,
) -> Router {
    let api_key = transcribe_api_key
        .filter(|api_key| !api_key.trim().is_empty())
        .map(Arc::<str>::from);
    let apis: Vec<_> = apis.into_iter().collect();
    let (unauthorized, cors): (fn() -> Response, CorsLayer) = match apis.as_slice() {
        [api] => (api.unauthorized, api.cors.clone()),
        _ => (|| ().into_response(), CorsLayer::new()),
    };
    let mut fallback = protect_routes(Router::new(), api_key.as_ref(), unauthorized, cors);
    let mut app = Router::new()
        .route(
            HEALTH_PATH,
            get(async || ([(header::CONTENT_TYPE, "application/json")], HEALTH_BODY)),
        )
        .layer(
            CorsLayer::new()
                .allow_origin(Any)
                .allow_headers([header::AUTHORIZATION, header::CONTENT_TYPE])
                .allow_methods([Method::GET, Method::HEAD]),
        );
    let multiple = apis.len() > 1;
    let mut prefixes = std::collections::HashSet::new();
    for api in apis {
        if multiple && api.base_path != "/" && prefixes.insert(api.base_path) {
            let missing = protect_routes(
                Router::new(),
                api_key.as_ref(),
                api.unauthorized,
                api.cors.clone(),
            );
            fallback =
                fallback.nest_service(api.base_path, missing.with_state::<()>(dictation.clone()));
        }
        let routes = protect_routes(api.routes, api_key.as_ref(), api.unauthorized, api.cors);
        app = match api.base_path {
            "/" => {
                fallback = fallback.merge(routes.clone());
                app.merge(routes)
            }
            path => app.nest(path, routes),
        };
    }
    app.with_state(dictation.clone())
        .fallback_service(fallback.with_state::<()>(dictation))
}
