mod model;
use axum::{
    Json, Router,
    extract::{Request, State},
    http::{Method, StatusCode, header},
    response::{IntoResponse, Response},
};
use std::{env, path::PathBuf, sync::Arc};

const ADDRESS: &str = "127.0.0.1:8787";
const CSP: &str = "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'unsafe-inline'; connect-src 'self'; frame-src 'self'; frame-ancestors 'self'; base-uri 'none'; form-action 'none'";

#[cfg(not(test))]
const JS: &str = include_str!("../../../target/history/runtime-site/samsara_history.js");
#[cfg(not(test))]
const WASM: &[u8] = include_bytes!("../../../target/history/runtime-site/samsara_history_bg.wasm");
#[cfg(test)]
const JS: &str = "";
#[cfg(test)]
const WASM: &[u8] = &[];

async fn serve(State(paths): State<Arc<Vec<PathBuf>>>, request: Request) -> Response {
    if request
        .headers()
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        != Some(ADDRESS)
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    if request.method() != Method::GET {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    let html = [(header::CONTENT_TYPE, "text/html; charset=utf-8")];
    let js = [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")];
    let response = match request.uri().to_string().as_str() {
        "/" => (html, include_str!("../web/index.html")).into_response(),
        "/app.js" => (js, include_str!("../web/app.js")).into_response(),
        "/canvas" => (html, include_str!("../web/canvas.html")).into_response(),
        "/canvas.js" => (js, include_str!("../web/canvas.js")).into_response(),
        "/samsara_history.js" => (js, JS).into_response(),
        "/samsara_history_bg.wasm" => {
            ([(header::CONTENT_TYPE, "application/wasm")], WASM).into_response()
        }
        "/history.json" => match tokio::task::spawn_blocking(move || model::load(&paths)).await {
            Ok(Some(model)) => Json(model).into_response(),
            _ => StatusCode::UNPROCESSABLE_ENTITY.into_response(),
        },
        _ => StatusCode::NOT_FOUND.into_response(),
    };
    (
        [
            ("cache-control", "no-store"),
            ("content-security-policy", CSP),
            ("x-content-type-options", "nosniff"),
            ("cross-origin-resource-policy", "same-origin"),
        ],
        response,
    )
        .into_response()
}

fn main() -> std::io::Result<()> {
    let paths: Vec<PathBuf> = env::args_os().skip(1).map(PathBuf::from).collect();
    if !(1..=model::MAX_FILES).contains(&paths.len()) {
        eprintln!("usage: history-server FILE.json ... (1–8 files)");
        std::process::exit(2);
    }
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async move {
            let listener = tokio::net::TcpListener::bind(ADDRESS).await?;
            eprintln!("Open http://{ADDRESS}/ (Ctrl-C to stop)");
            axum::serve(
                listener,
                Router::new().fallback(serve).with_state(Arc::new(paths)),
            )
            .await
        })
}
