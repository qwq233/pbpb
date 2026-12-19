use std::sync::LazyLock;

use axum::{
    http::header::CONTENT_TYPE,
    response::{Html, IntoResponse, Response},
};
use include_dir::{Dir, include_dir};
use serde_json::Value;

use crate::api::{Error, Result};

static WEB: Dir = include_dir!("$OUT_DIR/web");
pub static CATALOG: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!(concat!(env!("OUT_DIR"), "/web/catalog.json")))
        .expect("Vite syntax catalog")
});

pub fn asset(name: &str) -> Result<Response> {
    let file = WEB.get_file(name).ok_or_else(Error::missing)?;
    let mime = mime_guess::from_path(name)
        .first_raw()
        .unwrap_or("application/octet-stream");
    Ok(([(CONTENT_TYPE, mime)], file.contents()).into_response())
}

// Only sanitized document fragments or base64 recordings enter the preview slot.
pub fn preview(payload: &str) -> Response {
    let index = include_str!(concat!(env!("OUT_DIR"), "/web/index.html"));
    Html(index.replacen("__PBPB_PREVIEW__", payload, 1)).into_response()
}
