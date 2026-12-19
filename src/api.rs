use std::{collections::HashMap, sync::Arc};

use axum::{
    Router,
    body::{Body, to_bytes},
    extract::{Request, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header::*, request::Parts, uri::Authority},
    response::{Html, IntoResponse, Response},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use percent_encoding::percent_decode_str;
use serde_json::{Value, json};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use tower_http::cors::{Any, CorsLayer};
use uuid::Uuid;

use crate::{
    Config,
    input::{URL_LIMIT, Upload},
    markup,
    schema::paste::Model,
    storage::{Store, Target, now},
    web,
};

pub type Result<T> = std::result::Result<T, Error>;
type Map = HashMap<String, String>;

#[derive(Debug)]
pub struct Error(pub StatusCode, pub &'static str);

impl Error {
    pub fn bad(msg: &'static str) -> Self {
        Self(StatusCode::BAD_REQUEST, msg)
    }
    pub fn large() -> Self {
        Self(StatusCode::PAYLOAD_TOO_LARGE, "paste too large")
    }
    pub fn missing() -> Self {
        Self(StatusCode::NOT_FOUND, "not found")
    }
    pub fn conflict(msg: &'static str) -> Self {
        Self(StatusCode::CONFLICT, msg)
    }
    fn internal(e: impl std::fmt::Display) -> Self {
        tracing::error!(error = %e, "request failed");
        Self(StatusCode::INTERNAL_SERVER_ERROR, "internal server error")
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.1)
    }
}
impl std::error::Error for Error {}
impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Self::internal(e)
    }
}
impl From<sea_orm::DbErr> for Error {
    fn from(e: sea_orm::DbErr) -> Self {
        Self::internal(e)
    }
}

pub struct App {
    pub store: Store,
    pub config: Config,
    pub conversions: tokio::sync::Semaphore,
}

pub fn router(app: Arc<App>) -> Router {
    Router::new().fallback(handle).with_state(app).layer(
        CorsLayer::new()
            .allow_origin(Any)
            .allow_methods(Any)
            .allow_headers(Any)
            .expose_headers([LOCATION, ETAG]),
    )
}

async fn handle(State(app): State<Arc<App>>, req: Request) -> Response {
    let (parts, body) = req.into_parts();
    let json = parts
        .headers
        .get(ACCEPT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.split(',').any(|s| s.trim() == "application/json"));
    let mut resp = match dispatch(&app, &parts, body, json).await {
        Ok(r) => r,
        Err(Error(code, msg)) => {
            let mut r = dict(&json!({"status":msg}), json);
            *r.status_mut() = code;
            r
        }
    };
    if parts.method == Method::HEAD {
        *resp.body_mut() = Body::empty();
    }
    let headers = resp.headers_mut();
    headers.insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    headers
        .entry(CACHE_CONTROL)
        .or_insert(HeaderValue::from_static("no-store"));
    headers.insert(REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    resp
}

fn dict(data: &Value, json: bool) -> Response {
    let mut resp = if json {
        axum::Json(data).into_response()
    } else {
        yaml_serde::to_string(data)
            .expect("serializable metadata")
            .into_response()
    };
    resp.headers_mut()
        .insert(VARY, HeaderValue::from_static("Accept"));
    resp
}

fn iso(ts: i64) -> String {
    OffsetDateTime::from_unix_timestamp_nanos(i128::from(ts) * 1_000_000)
        .unwrap()
        .format(&Rfc3339)
        .unwrap()
        .replace('Z', "+00:00")
}

fn suffix(name: &str) -> &str {
    name.rsplit_once('.')
        .map(|(_, ext)| ext)
        .filter(|ext| {
            ext.len() <= 64
                && ext
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"-_+".contains(&c))
        })
        .unwrap_or("")
}

fn escaped(label: &str) -> String {
    let mut url = url::Url::parse("http://localhost/").unwrap();
    url.path_segments_mut().unwrap().push(label);
    url.path().to_string()
}

fn receipt(row: &Model, status: &str, origin: &str, args: &Map, json: bool) -> Result<Response> {
    let mut data = json!({
        "status":status, "digest":row.digest, "size":row.size,
        "date":iso(row.created), "sunset":iso(row.expires),
    });
    let mut id = &row.long;
    if row.namespace.is_empty() {
        data["long"] = json!(row.long);
        if let Some(s) = &row.short {
            data["short"] = json!(s);
            id = s;
        }
    } else {
        data["namespace"] = json!(row.namespace);
    }
    if let Some(label) = &row.label {
        data["label"] = json!(label);
        if !row.private || !row.namespace.is_empty() {
            id = label;
        }
    }
    if row.redirect {
        data["redirect"] = json!(1);
    }
    if status == "created" && row.namespace.is_empty() {
        data["uuid"] = json!(row.id);
    }
    let mut url = format!("{origin}{}", escaped(id));
    let ext = suffix(&row.filename);
    if !ext.is_empty() {
        url.push('.');
        url.push_str(ext);
    }
    data["url"] = json!(url);
    let mut resp = if args.get("u").is_some_and(|v| !v.is_empty()) {
        format!("{url}\n").into_response()
    } else {
        dict(&data, json)
    };
    if args.get("r").is_some_and(|v| !v.is_empty()) {
        *resp.status_mut() = StatusCode::FOUND;
    }
    resp.headers_mut().insert(
        LOCATION,
        HeaderValue::from_str(&url).map_err(Error::internal)?,
    );
    resp.headers_mut()
        .insert(VARY, HeaderValue::from_static("Accept"));
    Ok(resp)
}

fn paste_headers(headers: &HeaderMap) -> String {
    let allowed: Map = headers
        .iter()
        .filter_map(|(name, value)| {
            let name = name.as_str();
            let keep = matches!(name, "content-encoding" | "content-disposition")
                || (name.starts_with("x-")
                    && !name.starts_with("x-forwarded-")
                    && ![
                        "auth",
                        "token",
                        "secret",
                        "cookie",
                        "key",
                        "real-ip",
                        "accel-",
                        "security",
                        "frame-options",
                        "content-type-options",
                    ]
                    .iter()
                    .any(|s| name.contains(s)));
            keep.then(|| {
                (
                    name.to_string(),
                    value.to_str().unwrap_or_default().to_string(),
                )
            })
        })
        .collect();
    serde_json::to_string(&allowed).unwrap()
}

fn check_label(s: &str, ns: bool) -> Result<&str> {
    let s = s.split_once('.').map_or(s, |(label, _)| label);
    let name = if ns {
        s
    } else {
        s.strip_prefix('~').ok_or_else(Error::missing)?
    };
    if name.is_empty() || name.contains(['/', '\\']) || name.chars().any(char::is_control) {
        return Err(Error::bad("invalid label"));
    }
    Ok(s)
}

async fn dispatch(app: &App, parts: &Parts, body: Body, json: bool) -> Result<Response> {
    let path = percent_decode_str(parts.uri.path())
        .decode_utf8()
        .map_err(|_| Error::bad("invalid path"))?;
    let segments: Vec<_> = path.strip_prefix('/').unwrap_or(&path).split('/').collect();
    let args: Map = serde_urlencoded::from_str(parts.uri.query().unwrap_or_default())
        .map_err(|_| Error::bad("invalid query"))?;
    let headers = &parts.headers;
    let host = headers
        .get(HOST)
        .and_then(|v| v.to_str().ok())
        .or_else(|| parts.uri.authority().map(|a| a.as_str()))
        .unwrap_or("localhost")
        .parse::<Authority>()
        .map_err(|_| Error::bad("invalid host"))?;
    if host.as_str().contains('@') {
        return Err(Error::bad("invalid host"));
    }
    let name = host.host().to_ascii_lowercase();
    let ns = if app
        .config
        .default_namespace
        .as_ref()
        .is_some_and(|n| n != &name)
    {
        if !app.config.allowed_namespaces.contains(&name) {
            return Err(Error::missing());
        }
        name.as_str()
    } else {
        ""
    };
    let protocol = if headers
        .get("x-forwarded-proto")
        .is_some_and(|p| p == "https")
    {
        "https"
    } else {
        "http"
    };
    let origin = match &app.config.public_url {
        Some(url) if ns.is_empty() => url.clone(),
        _ => format!("{protocol}://{host}"),
    };
    let store = &app.store;
    let method = parts.method.as_str();
    let read = matches!(method, "GET" | "HEAD");
    if read {
        match segments.as_slice() {
            [""] | ["f"] | ["a"] => return web::asset("index.html"),
            ["assets", file] => return web::asset(&format!("assets/{file}")),
            ["s"] => {
                return Ok(dict(
                    &json!({"pastes":store.count(ns).await?, "max_bytes":app.config.limit}),
                    json,
                ));
            }
            [kind @ ("l" | "lf" | "ls")] => return Ok(dict(&web::CATALOG[*kind], json)),
            ["static", style] if style.ends_with(".css") => {
                return web::asset(&format!("static/{style}"));
            }
            _ => {}
        }
    }
    if let ["n", domain] = segments.as_slice() {
        if !ns.is_empty() {
            return Err(Error::missing());
        }
        let domain = domain.to_ascii_lowercase();
        if !app.config.allowed_namespaces.contains(&domain) {
            return Err(Error(StatusCode::FORBIDDEN, "invalid namespace"));
        }
        if method == "POST" {
            let secret = store.register(&domain).await?;
            let mut response = dict(
                &json!({"name":domain,"status":"created","uuid":secret}),
                json,
            );
            *response.status_mut() = StatusCode::CREATED;
            return Ok(response);
        }
        if read {
            store.namespace(&domain).await?;
            return Ok(dict(&json!({"name":domain,"status":"exists"}), json));
        }
    }
    if method == "POST" && matches!(path.as_ref(), "/t" | "/r") {
        let data = Upload::parse(headers, body, &store.tmp, app.config.limit).await?;
        let bytes = data.content.read().await?;
        if path == "/t" {
            return Ok(web::preview(&STANDARD.encode(bytes)));
        }
        return Ok(Html(markup::convert(app, &data.filename, bytes).await?).into_response());
    }
    if matches!(method, "POST" | "PUT" | "DELETE") {
        let redirect = matches!(segments.as_slice(), ["u"] | ["u", _]) && method == "POST";
        let raw = match segments.as_slice() {
            ["u"] if redirect => "",
            ["u", label] if redirect => label,
            [id] => id,
            _ => return Err(Error::missing()),
        };
        let mut target = Target {
            namespace: ns.to_string(),
            label: None,
            key: None,
            redirect,
        };
        if !ns.is_empty() {
            let auth = headers
                .get("x-namespace-auth")
                .and_then(|v| v.to_str().ok());
            if Some(store.namespace(ns).await?.as_str()) != auth {
                return Err(Error(StatusCode::FORBIDDEN, "invalid auth"));
            }
            let label = check_label(raw, true)?;
            if method == "POST" && matches!(label, "a" | "f" | "s" | "l" | "lf" | "ls") {
                return Err(Error::bad("reserved label"));
            }
            target.label = Some(label.to_owned());
            if method != "POST" {
                target.key = Some(String::new());
            }
        } else if method == "POST" {
            if !raw.is_empty() {
                target.label = Some(check_label(raw, false)?.to_owned());
            }
        } else {
            target.key = Some(
                Uuid::parse_str(raw)
                    .map_err(|_| Error::missing())?
                    .to_string(),
            );
        }
        if method == "DELETE" {
            return receipt(
                &store.delete(target).await?,
                "deleted",
                &origin,
                &args,
                json,
            );
        }
        let upload = Upload::parse(headers, body, &store.tmp, app.config.limit).await?;
        let (row, status) = store.save(target, upload, paste_headers(headers)).await?;
        return receipt(&row, status, &origin, &args, json);
    }
    if !read && method != "REPORT" {
        return Err(Error(StatusCode::METHOD_NOT_ALLOWED, "method not allowed"));
    }
    let (name, handler, lexer, formatter) = match segments.as_slice() {
        [id] => (*id, "", None, "html"),
        [h @ ("r" | "t"), id] if read => (*id, *h, None, "html"),
        [id, l] if read => (*id, "", Some(*l), "html"),
        [id, l, f] if read => (*id, "", Some(*l), *f),
        _ => return Err(Error::missing()),
    };
    let id = name.split('.').next().unwrap_or("");
    let browser = headers
        .get(ACCEPT)
        .and_then(|h| h.to_str().ok())
        .is_some_and(|v| v.contains("text/html"));
    let format = &web::CATALOG["formats"][formatter];
    let source_view = lexer.is_some()
        && (formatter.is_empty() || format == "html" || (browser && format == "terminal"));
    let metadata = method == "REPORT" || handler == "t" || source_view;
    let (row, content) = store.get(ns, id, metadata).await?;
    if row.expires <= now() {
        return Err(Error::missing());
    }
    if method == "REPORT" {
        return receipt(&row, "found", &origin, &args, json);
    }
    let filename = if suffix(name).is_empty() {
        row.filename.as_str()
    } else {
        name
    };
    if row.redirect {
        let bytes = to_bytes(content, URL_LIMIT)
            .await
            .map_err(Error::internal)?;
        let url = HeaderValue::from_bytes(&bytes).map_err(Error::internal)?;
        return Ok((StatusCode::FOUND, [(LOCATION, url)], bytes).into_response());
    }
    if let Some(lang) = lexer {
        if !lang.is_empty()
            && web::CATALOG["aliases"]
                .get(lang.to_ascii_lowercase())
                .is_none()
        {
            return Err(Error::bad("No such lexer."));
        }
        if !formatter.is_empty() && format.is_null() {
            return Err(Error::bad("No such formatter."));
        }
    }
    let mut response = if handler == "t" || source_view {
        web::asset("index.html")?
    } else if handler == "r" {
        let bytes = to_bytes(content, app.config.limit)
            .await
            .map_err(Error::internal)?
            .to_vec();
        web::preview(&markup::convert(app, filename, bytes).await?)
    } else if lexer.is_some() {
        ([(CONTENT_TYPE, "text/plain; charset=utf-8")], content).into_response()
    } else {
        let mut r = Response::new(content);
        let mime = match suffix(filename) {
            "py" => "text/x-python",
            "md" => "text/x-markdown",
            "rst" => "text/x-rst",
            _ => mime_guess::from_path(filename)
                .first_raw()
                .unwrap_or("text/plain"),
        };
        let h = r.headers_mut();
        h.insert(CONTENT_TYPE, HeaderValue::from_static(mime));
        h.insert(CONTENT_LENGTH, row.size.into());
        h.insert(
            CONTENT_SECURITY_POLICY,
            HeaderValue::from_static(
                "sandbox; default-src 'none'; img-src data:; style-src 'unsafe-inline'",
            ),
        );
        for (k, v) in serde_json::from_str::<Map>(&row.headers).map_err(Error::internal)? {
            if let (Ok(name), Ok(value)) = (k.parse::<HeaderName>(), v.parse::<HeaderValue>()) {
                h.insert(name, value);
            }
        }
        r
    };
    if row.expires <= now() {
        return Err(Error::missing());
    }
    if format == "terminal" {
        response
            .headers_mut()
            .insert(VARY, HeaderValue::from_static("Accept"));
    }
    if lexer.is_some() || !handler.is_empty() {
        return Ok(response);
    }
    let etag = format!("\"pb-{}\"", row.digest);
    if headers
        .get(IF_NONE_MATCH)
        .is_some_and(|v| v == etag.as_str())
    {
        response = StatusCode::NOT_MODIFIED.into_response();
    }
    response.headers_mut().insert(ETAG, etag.parse().unwrap());
    response.headers_mut().insert(
        CACHE_CONTROL,
        HeaderValue::from_static("private, no-cache, must-revalidate"),
    );
    Ok(response)
}
