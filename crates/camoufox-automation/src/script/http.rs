//! `http_request(#{ method, url, headers, query, json, body, form,
//! multipart, timeout })` — the only HTTP function scripts get.

use std::sync::Arc;
use std::time::{Duration, Instant};

use rhai::{Dynamic, Engine, EvalAltResult, Map, INT};

use super::{dynamic_to_json, json_to_dynamic, text_of, ScriptContext};
use crate::model::{EventKind, Level};

type RhaiResult<T> = std::result::Result<T, Box<EvalAltResult>>;

const EXCERPT: usize = 500;

pub(super) fn register(engine: &mut Engine, ctx: &Arc<ScriptContext>) {
    let c = ctx.clone();
    engine.register_fn("http_request", move |opts: Map| -> RhaiResult<Map> {
        request(&c, opts)
    });
}

fn get_str(opts: &Map, key: &str) -> Option<String> {
    opts.get(key).filter(|v| !v.is_unit()).map(text_of)
}

fn request(ctx: &ScriptContext, opts: Map) -> RhaiResult<Map> {
    for key in opts.keys() {
        if !matches!(
            key.as_str(),
            "method"
                | "url"
                | "headers"
                | "query"
                | "json"
                | "body"
                | "form"
                | "multipart"
                | "timeout"
        ) {
            return Err(format!(
                "http_request: unknown option '{key}' (method, url, headers, query, json, body, form, multipart, timeout)"
            )
            .into());
        }
    }
    let url = get_str(&opts, "url").ok_or("http_request: 'url' is required")?;
    let method = get_str(&opts, "method")
        .unwrap_or_else(|| "GET".into())
        .to_uppercase();
    let method = reqwest::Method::from_bytes(method.as_bytes())
        .map_err(|_| format!("http_request: bad method '{method}'"))?;
    let timeout = match opts.get("timeout") {
        Some(v) if v.is_int() => Duration::from_secs(v.as_int().unwrap_or(30).max(1) as u64),
        Some(v) if v.is_string() => crate::duration::parse_duration(&text_of(v))
            .map_err(|e| format!("http_request: timeout: {e}"))?,
        _ => Duration::from_secs(30),
    };

    let mut req = ctx.http.request(method.clone(), &url).timeout(timeout);
    if let Some(h) = opts
        .get("headers")
        .and_then(|v| v.read_lock::<Map>().map(|m| m.clone()))
    {
        for (k, v) in h {
            req = req.header(k.as_str(), text_of(&v));
        }
    }
    if let Some(q) = opts
        .get("query")
        .and_then(|v| v.read_lock::<Map>().map(|m| m.clone()))
    {
        let pairs: Vec<(String, String)> =
            q.iter().map(|(k, v)| (k.to_string(), text_of(v))).collect();
        req = req.query(&pairs);
    }
    if let Some(j) = opts.get("json") {
        req = req.json(&dynamic_to_json(j));
    } else if let Some(b) = opts.get("body") {
        req = req.body(text_of(b));
    } else if let Some(f) = opts
        .get("form")
        .and_then(|v| v.read_lock::<Map>().map(|m| m.clone()))
    {
        let pairs: Vec<(String, String)> =
            f.iter().map(|(k, v)| (k.to_string(), text_of(v))).collect();
        req = req.form(&pairs);
    } else if let Some(m) = opts
        .get("multipart")
        .and_then(|v| v.read_lock::<Map>().map(|m| m.clone()))
    {
        let mut form = reqwest::multipart::Form::new();
        for (k, v) in m {
            let value = text_of(&v);
            // "@name" attaches a file saved by this run (screenshot name)
            // or a path on disk.
            if let Some(reference) = value.strip_prefix('@') {
                let path = ctx
                    .artifacts()
                    .into_iter()
                    .rev()
                    .find(|a| a.name == reference)
                    .map(|a| a.path)
                    .unwrap_or_else(|| reference.to_string());
                let bytes = std::fs::read(&path)
                    .map_err(|e| format!("http_request: multipart '{k}': {path}: {e}"))?;
                let file_name = std::path::Path::new(&path)
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| "file".into());
                form = form.part(
                    k.to_string(),
                    reqwest::multipart::Part::bytes(bytes).file_name(file_name),
                );
            } else {
                form = form.text(k.to_string(), value);
            }
        }
        req = req.multipart(form);
    }

    let request = req
        .build()
        .map_err(|e| format!("http_request: {}", ctx.redact(&e.to_string())))?;
    if ctx.is_dry_run() {
        return Ok(dry_run(ctx, &request));
    }

    let start = Instant::now();
    let shown_url = ctx.redact(&url);
    let client = ctx.http.clone();
    let outcome = ctx.handle.block_on(async move {
        let resp = client.execute(request).await?;
        let status = resp.status().as_u16();
        let headers: Vec<(String, String)> = resp
            .headers()
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_str().unwrap_or("").to_string()))
            .collect();
        let text = resp.text().await?;
        Ok::<_, reqwest::Error>((status, headers, text))
    });
    let elapsed = start.elapsed();
    match outcome {
        Ok((status, headers, text)) => {
            let excerpt: String = text.chars().take(EXCERPT).collect();
            let level = if status >= 400 {
                Level::Warn
            } else {
                Level::Info
            };
            ctx.record_blocking(
                EventKind::Http,
                level,
                &format!("{method} {shown_url} -> {status}"),
                Some(elapsed),
                Some(serde_json::json!({
                    "method": method.as_str(),
                    "url": shown_url,
                    "status": status,
                    "response": excerpt,
                })),
            );
            let mut out = Map::new();
            out.insert("status".into(), Dynamic::from(status as INT));
            out.insert("ok".into(), Dynamic::from((200..300).contains(&status)));
            let mut hmap = Map::new();
            for (k, v) in headers {
                hmap.insert(k.into(), Dynamic::from(v));
            }
            out.insert("headers".into(), Dynamic::from_map(hmap));
            let json = serde_json::from_str::<serde_json::Value>(&text)
                .map(|v| json_to_dynamic(&v))
                .unwrap_or(Dynamic::UNIT);
            out.insert("json".into(), json);
            out.insert("text".into(), Dynamic::from(text));
            Ok(out)
        }
        Err(e) => {
            let msg = ctx.redact(&format!("{method} {shown_url} failed: {e}"));
            ctx.record_blocking(EventKind::Http, Level::Error, &msg, Some(elapsed), None);
            Err(format!("http_request: {msg}").into())
        }
    }
}

/// Records the request a dry run would have sent and answers with a stand-in
/// response: `#{ status: 200, ok: true, dry_run: true, json: (), text: "" }`.
fn dry_run(ctx: &ScriptContext, request: &reqwest::Request) -> Map {
    let method = request.method().as_str().to_string();
    let url = ctx.redact(request.url().as_str());
    let headers: serde_json::Map<String, serde_json::Value> = request
        .headers()
        .iter()
        .map(|(k, v)| {
            (
                k.to_string(),
                serde_json::Value::String(ctx.redact(v.to_str().unwrap_or(""))),
            )
        })
        .collect();
    let body = match request.body() {
        None => serde_json::Value::Null,
        Some(b) => match b.as_bytes() {
            Some(bytes) => {
                let text: String = String::from_utf8_lossy(bytes)
                    .chars()
                    .take(EXCERPT)
                    .collect();
                serde_json::Value::String(ctx.redact(&text))
            }
            None => serde_json::Value::String("<multipart form>".into()),
        },
    };
    ctx.record_blocking(
        EventKind::Http,
        Level::Info,
        &format!("dry run: would send {method} {url}"),
        None,
        Some(serde_json::json!({
            "dry_run": true,
            "method": method,
            "url": url,
            "headers": headers,
            "body": body,
        })),
    );
    let mut out = Map::new();
    out.insert("status".into(), Dynamic::from(200 as INT));
    out.insert("ok".into(), Dynamic::from(true));
    out.insert("dry_run".into(), Dynamic::from(true));
    out.insert("headers".into(), Dynamic::from_map(Map::new()));
    out.insert("json".into(), Dynamic::UNIT);
    out.insert("text".into(), Dynamic::from(String::new()));
    out
}
