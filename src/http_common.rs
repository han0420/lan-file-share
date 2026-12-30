use crate::error::{AppError, AppResult};
use crate::state::{content_disposition, now_ms};
use axum::body::Body;
use axum::http::{header, HeaderMap, Method, StatusCode};
use axum::response::Response;
use percent_encoding::percent_decode_str;
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::path::Path;
use tokio::io::AsyncReadExt;
use tokio_util::io::ReaderStream;

pub fn peer_ip(addr: SocketAddr) -> String {
    addr.ip().to_canonical().to_string()
}

pub fn is_loopback_ip(ip: &IpAddr) -> bool {
    ip.is_loopback()
}

fn host_from_host_header(raw: &str) -> String {
    let value = raw.trim().to_lowercase();
    if value.is_empty() {
        return String::new();
    }
    if let Some(rest) = value.strip_prefix('[') {
        if let Some(end) = rest.find(']') {
            return rest[..end].to_string();
        }
        return String::new();
    }
    value.split(':').next().unwrap_or("").to_string()
}

fn host_from_origin(raw: &str) -> String {
    let value = raw.trim();
    let Some((_, rest)) = value.split_once("://") else {
        return String::new();
    };
    let authority = rest.split('/').next().unwrap_or("");
    host_from_host_header(authority)
}

pub fn is_loopback_hostname(name: &str) -> bool {
    matches!(name, "localhost" | "127.0.0.1" | "::1")
}

fn local_interface_ips() -> Vec<IpAddr> {
    if_addrs::get_if_addrs()
        .map(|interfaces| {
            interfaces
                .into_iter()
                .map(|interface| interface.addr.ip().to_canonical())
                .filter(|ip| !ip.is_loopback())
                .collect()
        })
        .unwrap_or_default()
}

pub fn lan_addresses(host: &str) -> Vec<(String, String)> {
    let mut addresses = Vec::new();
    for interface in if_addrs::get_if_addrs().unwrap_or_default() {
        let IpAddr::V4(ip) = interface.addr.ip() else {
            continue;
        };
        if ip.is_loopback() || ip.is_link_local() {
            continue;
        }
        let address = ip.to_string();
        if host == "0.0.0.0" || host == address {
            addresses.push((interface.name, address));
        }
    }
    addresses.sort_by_key(|(name, _)| {
        let name = name.to_lowercase();
        let preferred = name.starts_with("en")
            || name.starts_with("wi-fi")
            || name.starts_with("ethernet")
            || name.starts_with("以太网");
        (!preferred, name)
    });
    addresses
}

pub fn is_local_request(headers: &HeaderMap, peer: SocketAddr) -> bool {
    let local_ips = local_interface_ips();
    let peer_ip = peer.ip().to_canonical();
    if !peer_ip.is_loopback() && !local_ips.contains(&peer_ip) {
        return false;
    }
    let allowed_host = |name: &str| {
        is_loopback_hostname(name)
            || name
                .parse::<IpAddr>()
                .map(|ip| local_ips.contains(&ip.to_canonical()))
                .unwrap_or(false)
    };
    let host = headers
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("");
    if !allowed_host(&host_from_host_header(host)) {
        return false;
    }
    if let Some(origin) = headers
        .get(header::ORIGIN)
        .and_then(|value| value.to_str().ok())
    {
        if !allowed_host(&host_from_origin(origin)) {
            return false;
        }
    }
    if let Some(site) = headers
        .get("sec-fetch-site")
        .and_then(|value| value.to_str().ok())
    {
        if !matches!(site, "same-origin" | "none") {
            return false;
        }
    }
    true
}

pub fn is_admin_request_allowed(headers: &HeaderMap, peer: SocketAddr, allow_remote: bool) -> bool {
    if is_local_request(headers, peer) {
        return true;
    }
    if !allow_remote {
        return false;
    }
    let host = headers
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
        .map(host_from_host_header)
        .unwrap_or_default();
    if host.is_empty() {
        return false;
    }
    if let Some(origin) = headers
        .get(header::ORIGIN)
        .and_then(|value| value.to_str().ok())
    {
        if host_from_origin(origin) != host {
            return false;
        }
    }
    if let Some(site) = headers
        .get("sec-fetch-site")
        .and_then(|value| value.to_str().ok())
    {
        if !matches!(site, "same-origin" | "none") {
            return false;
        }
    }
    true
}

pub fn json_response(status: StatusCode, value: &Value) -> Response {
    let body = serde_json::to_vec(value)
        .unwrap_or_else(|_| "{\"error\":\"服务遇到问题\"}".as_bytes().to_vec());
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "application/json; charset=utf-8")
        .header(header::CACHE_CONTROL, "no-store")
        .header("x-content-type-options", "nosniff")
        .body(Body::from(body))
        .unwrap()
}

pub fn ok_json(value: Value) -> Response {
    json_response(StatusCode::OK, &value)
}

pub fn created_json(value: Value) -> Response {
    json_response(StatusCode::CREATED, &value)
}

pub fn text_response(status: StatusCode, content_type: &str, text: &str) -> Response {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, content_type)
        .header(header::CACHE_CONTROL, "no-store")
        .header("x-content-type-options", "nosniff")
        .body(Body::from(text.to_string()))
        .unwrap()
}

pub fn text_ok(text: &str) -> Response {
    text_response(StatusCode::OK, "text/plain; charset=utf-8", text)
}

pub async fn read_body_limited(body: Body, max_bytes: usize) -> AppResult<Vec<u8>> {
    use futures_util::StreamExt;
    let mut stream = body.into_data_stream();
    let mut out = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|_| AppError::bad_request("请求内容读取失败。"))?;
        if out.len() + chunk.len() > max_bytes {
            return Err(AppError::payload_too_large("请求内容过大。"));
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

pub async fn read_json_object(body: Body, max_bytes: usize) -> AppResult<Map<String, Value>> {
    let bytes = read_body_limited(body, max_bytes).await?;
    let value: Value = serde_json::from_slice(&bytes)
        .map_err(|_| AppError::bad_request("请求内容不是有效 JSON。"))?;
    match value {
        Value::Object(map) => Ok(map),
        _ => Err(AppError::bad_request("请提交 JSON 对象。")),
    }
}

pub fn parse_query(raw: Option<&str>) -> HashMap<String, Vec<String>> {
    let mut result: HashMap<String, Vec<String>> = HashMap::new();
    let Some(raw) = raw else { return result };
    for pair in raw.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        let decode = |text: &str| -> String {
            let spaced = text.replace('+', " ");
            percent_decode_str(&spaced).decode_utf8_lossy().to_string()
        };
        result.entry(decode(key)).or_default().push(decode(value));
    }
    result
}

pub fn query_first<'a>(query: &'a HashMap<String, Vec<String>>, key: &str) -> Option<&'a str> {
    query
        .get(key)
        .and_then(|values| values.first())
        .map(String::as_str)
}

pub fn query_has(query: &HashMap<String, Vec<String>>, key: &str) -> bool {
    query.contains_key(key)
}

pub fn format_size(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else if bytes < 1024 * 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / 1024.0 / 1024.0)
    } else {
        format!("{:.2} GB", bytes as f64 / 1024.0 / 1024.0 / 1024.0)
    }
}

pub fn parse_byte_range(header_value: &str, size: u64) -> Option<(u64, u64)> {
    let value = header_value.trim();
    let spec = value.strip_prefix("bytes=")?;
    let (start_raw, end_raw) = spec.split_once('-')?;
    if start_raw.is_empty() && end_raw.is_empty() {
        return None;
    }
    let start: u64;
    let mut end: u64;
    if start_raw.is_empty() {
        let suffix: u64 = end_raw.parse().ok()?;
        if suffix == 0 || size == 0 {
            return None;
        }
        start = size.saturating_sub(suffix);
        end = size - 1;
    } else {
        start = start_raw.parse().ok()?;
        if start >= size {
            return None;
        }
        end = if end_raw.is_empty() {
            size.saturating_sub(1)
        } else {
            end_raw.parse().ok()?
        };
        if end >= size {
            end = size.saturating_sub(1);
        }
        if end < start {
            return None;
        }
    }
    Some((start, end))
}

pub fn etag_for(size: u64, mtime_ms: i64) -> String {
    format!("W/\"{:x}-{:x}\"", size, mtime_ms)
}

pub async fn serve_file_response(
    method: &Method,
    headers: &HeaderMap,
    path: &Path,
    file_name: &str,
) -> AppResult<Response> {
    let metadata = tokio::fs::metadata(path).await.map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            AppError::not_found("没有找到这个文件。")
        } else {
            AppError::internal("读取文件失败。")
        }
    })?;
    if !metadata.is_file() {
        return Err(AppError::not_found("没有找到这个文件。"));
    }
    let size = metadata.len();
    let mtime = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
        .unwrap_or_else(now_ms);
    let mut builder = Response::builder()
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .header(header::CONTENT_DISPOSITION, content_disposition(file_name))
        .header(header::CACHE_CONTROL, "no-store")
        .header("x-content-type-options", "nosniff")
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::ETAG, etag_for(size, mtime));

    let range_header = headers
        .get(header::RANGE)
        .and_then(|value| value.to_str().ok());
    let mut status = StatusCode::OK;
    let mut start = 0u64;
    let mut length = size;
    if let Some(range_value) = range_header {
        match parse_byte_range(range_value, size) {
            Some((from, to)) => {
                status = StatusCode::PARTIAL_CONTENT;
                start = from;
                length = to - from + 1;
                builder = builder
                    .header(header::CONTENT_RANGE, format!("bytes {from}-{to}/{size}"))
                    .header(header::CONTENT_LENGTH, length.to_string());
            }
            None => {
                return Ok(Response::builder()
                    .status(StatusCode::RANGE_NOT_SATISFIABLE)
                    .header(header::CONTENT_RANGE, format!("bytes */{size}"))
                    .header(header::ACCEPT_RANGES, "bytes")
                    .header("x-content-type-options", "nosniff")
                    .body(Body::empty())
                    .unwrap());
            }
        }
    } else {
        builder = builder.header(header::CONTENT_LENGTH, size.to_string());
    }
    builder = builder.status(status);
    if method == Method::HEAD {
        return Ok(builder.body(Body::empty()).unwrap());
    }
    let mut file = tokio::fs::File::open(path).await?;
    if start > 0 {
        use tokio::io::AsyncSeekExt;
        file.seek(std::io::SeekFrom::Start(start)).await?;
    }
    let reader = file.take(length);
    let stream = ReaderStream::new(reader);
    Ok(builder.body(Body::from_stream(stream)).unwrap())
}

pub fn method_is_head(method: &Method) -> bool {
    method == Method::HEAD
}

#[allow(dead_code)]
pub async fn read_small_file(path: &Path) -> AppResult<Vec<u8>> {
    let mut file = tokio::fs::File::open(path).await?;
    let mut buffer = Vec::new();
    file.read_to_end(&mut buffer).await?;
    Ok(buffer)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    fn headers(host: &'static str, origin: &'static str, site: &'static str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(header::HOST, HeaderValue::from_static(host));
        headers.insert(header::ORIGIN, HeaderValue::from_static(origin));
        headers.insert("sec-fetch-site", HeaderValue::from_static(site));
        headers
    }

    #[test]
    fn admin_requests_require_opt_in_and_same_origin() {
        let remote: SocketAddr = "192.168.31.50:50000".parse().unwrap();
        let local: SocketAddr = "127.0.0.1:50000".parse().unwrap();
        let local_headers = headers("127.0.0.1:8766", "http://127.0.0.1:8766", "same-origin");
        assert!(is_admin_request_allowed(&local_headers, local, false));

        let remote_headers = headers(
            "192.168.31.73:8766",
            "http://192.168.31.73:8766",
            "same-origin",
        );
        assert!(!is_admin_request_allowed(&remote_headers, remote, false));
        assert!(is_admin_request_allowed(&remote_headers, remote, true));

        let cross_origin = headers("192.168.31.73:8766", "http://evil.example", "same-origin");
        assert!(!is_admin_request_allowed(&cross_origin, remote, true));

        let cross_site = headers(
            "192.168.31.73:8766",
            "http://192.168.31.73:8766",
            "cross-site",
        );
        assert!(!is_admin_request_allowed(&cross_site, remote, true));

        let mut no_origin = HeaderMap::new();
        no_origin.insert(header::HOST, HeaderValue::from_static("192.168.31.73:8766"));
        assert!(is_admin_request_allowed(&no_origin, remote, true));
    }
}
