//! Default-off diagnostic for Valve's official web-login finalization flow.
//!
//! This is not a general cookie jar or Web client. It exists to establish whether the
//! current account owner's retained PollAuthSessionStatus refresh token can create a
//! temporary Community session and read one `myvotes` page without another user login.
//! The flow is independently authored from public first-party behavior observed in:
//! `chunk~73a667b01.js?contenthash=f9a240b1e68b90dd3cf9`, SHA-256
//! `d237430c1294192a939e4951e475f9dbb43d307405ac99fa49958eda50268006`.
//! No cookie, token, transfer parameter, raw HTML, URL, or item list crosses this module.

use getrandom::fill;
use sc_protocol::{AsyncTlsTcpChannel, AsyncTlsTcpChannelConfig, CmEndpoint, CmTransport};
use sc_session::SecretText;
use serde_json::Value;
use std::{collections::BTreeSet, fmt, time::Duration};

const LOGIN: &str = "login.steampowered.com";
const COMMUNITY: &str = "steamcommunity.com";
const REDIR: &str = "https://steamcommunity.com/my/myworkshopfiles/?appid=431960&browsefilter=myvotes&p=1&numperpage=30&l=english";
const MAX_HEADERS: usize = 32 * 1024;
const MAX_JSON: usize = 128 * 1024;
const MAX_HTML: usize = 2 * 1024 * 1024;
const TOTAL_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct CommunityVotesPage {
    pub(crate) ids: Vec<u64>,
    pub(crate) total: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CommunityProbeError {
    Input,
    Random,
    Connect,
    Send,
    Receive,
    Timeout,
    Headers,
    Body,
    Framing,
    Redirect,
    Status(u16),
    Finalize,
    Identity,
    TransferPolicy,
    Transfer,
    Cookies,
    Html,
}
impl CommunityProbeError {
    pub(crate) fn stage(self) -> &'static str {
        match self {
            Self::Input => "community-session-probe: stage=input",
            Self::Random => "community-session-probe: stage=random",
            Self::Connect => "community-session-probe: stage=connect",
            Self::Send => "community-session-probe: stage=send",
            Self::Receive => "community-session-probe: stage=receive",
            Self::Timeout => "community-session-probe: stage=timeout",
            Self::Headers => "community-session-probe: stage=headers",
            Self::Body => "community-session-probe: stage=body",
            Self::Framing => "community-session-probe: stage=framing",
            Self::Redirect => "community-session-probe: stage=redirect",
            Self::Status(_) => "community-session-probe: stage=status",
            Self::Finalize => "community-session-probe: stage=finalize",
            Self::Identity => "community-session-probe: stage=identity",
            Self::TransferPolicy => "community-session-probe: stage=transfer-policy",
            Self::Transfer => "community-session-probe: stage=transfer",
            Self::Cookies => "community-session-probe: stage=cookies",
            Self::Html => "community-session-probe: stage=html",
        }
    }
}
impl fmt::Display for CommunityProbeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.stage())
    }
}
impl std::error::Error for CommunityProbeError {}

struct SecretBytes(Vec<u8>);
impl std::ops::Deref for SecretBytes {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        &self.0
    }
}
impl std::ops::DerefMut for SecretBytes {
    fn deref_mut(&mut self) -> &mut [u8] {
        &mut self.0
    }
}
impl Drop for SecretBytes {
    fn drop(&mut self) {
        self.0.fill(0);
    }
}
struct SecretBuffer([u8; 4096]);
impl Drop for SecretBuffer {
    fn drop(&mut self) {
        self.0.fill(0);
    }
}

struct Response {
    status: u16,
    headers: Vec<(String, SecretText)>,
    body: SecretBytes,
}

pub(crate) async fn read_first_myvotes_page(
    refresh: &SecretText,
    expected_steamid: u64,
    tls: &AsyncTlsTcpChannelConfig,
) -> Result<CommunityVotesPage, CommunityProbeError> {
    if refresh.expose_secret().is_empty() || expected_steamid == 0 {
        return Err(CommunityProbeError::Input);
    }
    let mut random = [0u8; 18];
    fill(&mut random).map_err(|_| CommunityProbeError::Random)?;
    let session = SecretText::new(hex(&random[..12]));
    let boundary = format!("----WallHub{}", hex(&random[12..]));
    let form = multipart(
        &boundary,
        &[
            ("nonce", refresh.expose_secret()),
            ("sessionid", session.expose_secret()),
            ("redir", REDIR),
        ],
    )?;
    let request = secret_post(LOGIN, "/jwt/finalizelogin", &boundary, &form)?;
    let finalized = exchange(tls, LOGIN, request, MAX_JSON).await?;
    if finalized.status != 200 {
        return Err(if (300..400).contains(&finalized.status) {
            CommunityProbeError::Redirect
        } else {
            CommunityProbeError::Status(finalized.status)
        });
    }
    let mut value: Value =
        serde_json::from_slice(&finalized.body).map_err(|_| CommunityProbeError::Finalize)?;
    let steam = value
        .get("steamID")
        .and_then(json_u64)
        .ok_or(CommunityProbeError::Finalize)?;
    if steam != expected_steamid {
        return Err(CommunityProbeError::Identity);
    }
    let primary = value
        .get("primary_domain")
        .and_then(Value::as_str)
        .ok_or(CommunityProbeError::Finalize)?;
    if primary != COMMUNITY {
        return Err(CommunityProbeError::TransferPolicy);
    }
    let transfers = value
        .get("transfer_info")
        .and_then(Value::as_array)
        .ok_or(CommunityProbeError::Finalize)?;
    if transfers.is_empty() || transfers.len() > 3 {
        return Err(CommunityProbeError::Finalize);
    }
    let mut planned = Vec::new();
    for transfer in transfers {
        let url = transfer
            .get("url")
            .and_then(Value::as_str)
            .ok_or(CommunityProbeError::Finalize)?;
        let (host, path) = transfer_url(url)?;
        let params = transfer
            .get("params")
            .and_then(Value::as_object)
            .ok_or(CommunityProbeError::Finalize)?;
        if params.len() > 16 {
            return Err(CommunityProbeError::Finalize);
        }
        let mut fields = Vec::<(String, SecretText)>::new();
        for (key, val) in params {
            if key == "steamID" || !safe_name(key) {
                return Err(CommunityProbeError::Finalize);
            }
            let text = match val {
                Value::String(v) => v.clone(),
                Value::Number(v) => v.to_string(),
                Value::Bool(v) => v.to_string(),
                _ => return Err(CommunityProbeError::Finalize),
            };
            if text.len() > 8192 || text.bytes().any(|b| matches!(b, b'\r' | b'\n' | 0)) {
                return Err(CommunityProbeError::Finalize);
            }
            fields.push((key.clone(), SecretText::new(text)));
        }
        fields.push(("steamID".into(), SecretText::new(steam.to_string())));
        planned.push((host, path, fields));
    }
    scrub_json_strings(&mut value);
    drop(value);
    let mut community_cookies = Vec::<(String, SecretText)>::new();
    for (host, path, fields) in planned {
        fill(&mut random).map_err(|_| CommunityProbeError::Random)?;
        let b = format!("----WallHub{}", hex(&random));
        let refs: Vec<(&str, &str)> = fields
            .iter()
            .map(|(k, v)| (k.as_str(), v.expose_secret()))
            .collect();
        let body = multipart(&b, &refs)?;
        let req = secret_post(host, path, &b, &body)?;
        let response = exchange(tls, host, req, MAX_JSON).await?;
        if response.status != 200 {
            return Err(CommunityProbeError::Transfer);
        }
        let mut result: Value =
            serde_json::from_slice(&response.body).map_err(|_| CommunityProbeError::Transfer)?;
        let accepted = result.get("result").and_then(Value::as_i64) == Some(1);
        scrub_json_strings(&mut result);
        if !accepted {
            return Err(CommunityProbeError::Transfer);
        }
        if host == COMMUNITY {
            community_cookies = parse_cookies(&response.headers, host)?;
        }
    }
    if !community_cookies
        .iter()
        .any(|(n, _)| n == "steamLoginSecure")
    {
        return Err(CommunityProbeError::Cookies);
    }
    let mut wire = format!("GET /my/myworkshopfiles/?appid=431960&browsefilter=myvotes&p=1&numperpage=30&l=english HTTP/1.1\r\nHost: {COMMUNITY}\r\nAccept: text/html\r\nAccept-Language: english\r\nAccept-Encoding: identity\r\nCookie: ");
    for (index, (name, value)) in community_cookies.iter().enumerate() {
        if index > 0 {
            wire.push_str("; ");
        }
        wire.push_str(name);
        wire.push('=');
        wire.push_str(value.expose_secret());
    }
    wire.push_str("\r\nConnection: close\r\n\r\n");
    let request = SecretText::new(wire);
    let page = exchange(tls, COMMUNITY, request, MAX_HTML).await?;
    if page.status != 200 {
        return Err(if (300..400).contains(&page.status) {
            CommunityProbeError::Redirect
        } else {
            CommunityProbeError::Status(page.status)
        });
    }
    parse_html(&page.body, expected_steamid)
}

fn transfer_url(url: &str) -> Result<(&'static str, &'static str), CommunityProbeError> {
    for host in [
        "steamcommunity.com",
        "store.steampowered.com",
        "help.steampowered.com",
    ] {
        let prefix = format!("https://{host}");
        if let Some(path) = url.strip_prefix(&prefix) {
            if path == "/login/settoken" {
                return Ok((host, "/login/settoken"));
            }
            if path == "/login/settoken/" {
                return Ok((host, "/login/settoken/"));
            }
        }
    }
    Err(CommunityProbeError::TransferPolicy)
}
fn json_u64(value: &Value) -> Option<u64> {
    value.as_u64().or_else(|| value.as_str()?.parse().ok())
}

fn scrub_json_strings(value: &mut Value) {
    match value {
        Value::String(text) => {
            // SAFETY: replacing every initialized UTF-8 byte with ASCII NUL preserves valid UTF-8
            // and never changes the allocation length while the mutable String borrow is exclusive.
            unsafe { text.as_bytes_mut().fill(0) }
        }
        Value::Array(values) => values.iter_mut().for_each(scrub_json_strings),
        Value::Object(values) => values.values_mut().for_each(scrub_json_strings),
        _ => {}
    }
}

fn safe_name(v: &str) -> bool {
    !v.is_empty()
        && v.len() <= 64
        && v.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}
fn hex(bytes: &[u8]) -> String {
    const H: &[u8] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push(H[(b >> 4) as usize] as char);
        s.push(H[(b & 15) as usize] as char)
    }
    s
}
fn multipart(boundary: &str, fields: &[(&str, &str)]) -> Result<SecretText, CommunityProbeError> {
    let mut s = String::new();
    for (name, value) in fields {
        if !safe_name(name) || value.bytes().any(|b| matches!(b, b'\r' | b'\n' | 0)) {
            return Err(CommunityProbeError::Input);
        }
        s.push_str("--");
        s.push_str(boundary);
        s.push_str("\r\nContent-Disposition: form-data; name=\"");
        s.push_str(name);
        s.push_str("\"\r\n\r\n");
        s.push_str(value);
        s.push_str("\r\n");
    }
    s.push_str("--");
    s.push_str(boundary);
    s.push_str("--\r\n");
    if s.len() > 64 * 1024 {
        return Err(CommunityProbeError::Body);
    }
    Ok(SecretText::new(s))
}
fn secret_post(
    host: &str,
    path: &str,
    boundary: &str,
    body: &SecretText,
) -> Result<SecretText, CommunityProbeError> {
    let mut head=format!("POST {path} HTTP/1.1\r\nHost: {host}\r\nOrigin: https://steamcommunity.com\r\nReferer: {REDIR}\r\nAccept: application/json\r\nAccept-Encoding: identity\r\nContent-Type: multipart/form-data; boundary={boundary}\r\nContent-Length: {}\r\n",body.expose_secret().len());
    head.push_str("Connection: close\r\n\r\n");
    head.push_str(body.expose_secret());
    Ok(SecretText::new(head))
}
async fn exchange(
    tls: &AsyncTlsTcpChannelConfig,
    host: &str,
    request: SecretText,
    max_body: usize,
) -> Result<Response, CommunityProbeError> {
    let mut channel =
        AsyncTlsTcpChannel::new(tls.clone()).map_err(|_| CommunityProbeError::Connect)?;
    let future = async {
        let endpoint = CmEndpoint::new(host, 443, CmTransport::Tcp)
            .map_err(|_| CommunityProbeError::Connect)?;
        channel
            .connect(&endpoint)
            .await
            .map_err(|_| CommunityProbeError::Connect)?;
        channel
            .send(request.expose_secret().as_bytes())
            .await
            .map_err(|_| CommunityProbeError::Send)?;
        let mut bytes = SecretBytes(Vec::new());
        let mut buffer = SecretBuffer([0u8; 4096]);
        loop {
            let n = channel
                .receive(&mut buffer.0)
                .await
                .map_err(|_| CommunityProbeError::Receive)?;
            if n == 0 {
                break;
            }
            if bytes.len() + n > MAX_HEADERS + max_body {
                return Err(CommunityProbeError::Body);
            }
            bytes.0.extend_from_slice(&buffer.0[..n]);
        }
        parse_response(bytes, max_body)
    };
    let result = tokio::time::timeout(TOTAL_TIMEOUT, future)
        .await
        .map_err(|_| CommunityProbeError::Timeout)?;
    channel.close();
    result
}
fn parse_response(bytes: SecretBytes, max_body: usize) -> Result<Response, CommunityProbeError> {
    let end = bytes
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or(CommunityProbeError::Headers)?
        + 4;
    if end > MAX_HEADERS {
        return Err(CommunityProbeError::Headers);
    }
    let head = std::str::from_utf8(&bytes[..end - 4]).map_err(|_| CommunityProbeError::Headers)?;
    let mut lines = head.split("\r\n");
    let status_line = lines.next().ok_or(CommunityProbeError::Headers)?;
    let status = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|v| v.parse::<u16>().ok())
        .ok_or(CommunityProbeError::Headers)?;
    let mut headers = Vec::new();
    let mut length = None;
    let mut chunked = false;
    for line in lines {
        let (n, v) = line.split_once(':').ok_or(CommunityProbeError::Headers)?;
        if n.is_empty()
            || v.bytes()
                .any(|b| b == 0 || b == '\r' as u8 || b == '\n' as u8)
        {
            return Err(CommunityProbeError::Headers);
        }
        let value = v.trim().to_string();
        if n.eq_ignore_ascii_case("content-length") {
            if length.is_some() {
                return Err(CommunityProbeError::Framing);
            }
            length = Some(
                value
                    .parse::<usize>()
                    .map_err(|_| CommunityProbeError::Framing)?,
            )
        }
        if n.eq_ignore_ascii_case("transfer-encoding") {
            if value.eq_ignore_ascii_case("chunked") {
                chunked = true
            } else {
                return Err(CommunityProbeError::Framing);
            }
        }
        if n.eq_ignore_ascii_case("content-encoding") {
            return Err(CommunityProbeError::Framing);
        }
        headers.push((n.to_ascii_lowercase(), SecretText::new(value)));
        if headers.len() > 128 {
            return Err(CommunityProbeError::Headers);
        }
    }
    if chunked && length.is_some() {
        return Err(CommunityProbeError::Framing);
    }
    let raw = &bytes[end..];
    let body = if chunked {
        decode_chunked(raw, max_body)?
    } else {
        let len = length.ok_or(CommunityProbeError::Framing)?;
        if len != raw.len() || len > max_body {
            return Err(CommunityProbeError::Body);
        }
        raw.to_vec()
    };
    Ok(Response {
        status,
        headers,
        body: SecretBytes(body),
    })
}
fn decode_chunked(mut raw: &[u8], max: usize) -> Result<Vec<u8>, CommunityProbeError> {
    let mut out = Vec::new();
    loop {
        let pos = raw
            .windows(2)
            .position(|w| w == b"\r\n")
            .ok_or(CommunityProbeError::Framing)?;
        let line = std::str::from_utf8(&raw[..pos]).map_err(|_| CommunityProbeError::Framing)?;
        if line.contains(';') {
            return Err(CommunityProbeError::Framing);
        }
        let n = usize::from_str_radix(line, 16).map_err(|_| CommunityProbeError::Framing)?;
        raw = &raw[pos + 2..];
        if n == 0 {
            if raw != b"\r\n" {
                return Err(CommunityProbeError::Framing);
            }
            break;
        }
        if n > raw.len() || out.len() + n > max || raw.get(n..n + 2) != Some(b"\r\n") {
            return Err(CommunityProbeError::Framing);
        }
        out.extend_from_slice(&raw[..n]);
        raw = &raw[n + 2..]
    }
    Ok(out)
}
fn parse_cookies(
    headers: &[(String, SecretText)],
    host: &str,
) -> Result<Vec<(String, SecretText)>, CommunityProbeError> {
    let mut out = Vec::new();
    for (_, raw) in headers.iter().filter(|(n, _)| n == "set-cookie") {
        let mut p = raw.expose_secret().split(';');
        let first = p.next().ok_or(CommunityProbeError::Cookies)?;
        let (name, value) = first.split_once('=').ok_or(CommunityProbeError::Cookies)?;
        if !matches!(name, "steamLoginSecure" | "sessionid") {
            continue;
        }
        if value.is_empty() || value.len() > 16384 || value.bytes().any(|b| b <= 0x20 || b == b';')
        {
            return Err(CommunityProbeError::Cookies);
        }
        let mut secure = false;
        for attr in p {
            let a = attr.trim();
            if a.eq_ignore_ascii_case("secure") {
                secure = true
            } else if let Some(d) = a
                .strip_prefix("Domain=")
                .or_else(|| a.strip_prefix("domain="))
            {
                if d.trim_start_matches('.') != host {
                    return Err(CommunityProbeError::Cookies);
                }
            } else if let Some(path) = a.strip_prefix("Path=").or_else(|| a.strip_prefix("path=")) {
                if path != "/" {
                    return Err(CommunityProbeError::Cookies);
                }
            }
        }
        if !secure {
            return Err(CommunityProbeError::Cookies);
        }
        out.push((name.into(), SecretText::new(value)));
    }
    Ok(out)
}
fn parse_html(body: &[u8], steamid: u64) -> Result<CommunityVotesPage, CommunityProbeError> {
    let html = std::str::from_utf8(body).map_err(|_| CommunityProbeError::Html)?;
    let marker = "data-userinfo=\"";
    if html.matches(marker).count() != 1 {
        return Err(CommunityProbeError::Identity);
    }
    let start = html.find(marker).ok_or(CommunityProbeError::Identity)? + marker.len();
    let end = html[start..]
        .find('"')
        .ok_or(CommunityProbeError::Identity)?
        + start;
    let decoded = SecretText::new(
        html[start..end]
            .replace("&quot;", "\"")
            .replace("&amp;", "&"),
    );
    let mut user: Value =
        serde_json::from_str(decoded.expose_secret()).map_err(|_| CommunityProbeError::Identity)?;
    let identity_matches = user.get("logged_in") == Some(&Value::Bool(true))
        && user.get("steamid").and_then(json_u64) == Some(steamid);
    scrub_json_strings(&mut user);
    if !identity_matches {
        return Err(CommunityProbeError::Identity);
    }
    let mut ids = BTreeSet::new();
    let mut rest = html;
    while let Some(pos) = rest.find("<a") {
        rest = &rest[pos + 2..];
        let end = rest.find('>').ok_or(CommunityProbeError::Html)?;
        let tag = &rest[..end];
        rest = &rest[end + 1..];
        let is_ugc =
            tag.contains("class=\"ugc\"") || tag.contains("class=\"ugc ") || tag.contains(" ugc\"");
        if !is_ugc || !tag.contains("data-appid=\"431960\"") {
            continue;
        }
        let key = "data-publishedfileid=\"";
        let start = tag.find(key).ok_or(CommunityProbeError::Html)? + key.len();
        let stop = tag[start..].find('"').ok_or(CommunityProbeError::Html)? + start;
        let id = tag[start..stop]
            .parse::<u64>()
            .map_err(|_| CommunityProbeError::Html)?;
        if id == 0 || !ids.insert(id) || ids.len() > 30 {
            return Err(CommunityProbeError::Html);
        }
    }
    if ids.is_empty() {
        return Err(CommunityProbeError::Html);
    }
    let total = parse_total(html).ok_or(CommunityProbeError::Html)?;
    if total < ids.len() as u32 {
        return Err(CommunityProbeError::Html);
    }
    Ok(CommunityVotesPage {
        ids: ids.into_iter().collect(),
        total,
    })
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transfer_policy_is_exact() {
        assert_eq!(
            transfer_url("https://steamcommunity.com/login/settoken").unwrap(),
            ("steamcommunity.com", "/login/settoken")
        );
        for value in [
            "http://steamcommunity.com/login/settoken",
            "https://steamcommunity.com.evil.test/login/settoken",
            "https://steamcommunity.com/login/other",
            "https://store.steampowered.com/login/settoken?x=1",
        ] {
            assert_eq!(
                transfer_url(value),
                Err(CommunityProbeError::TransferPolicy)
            );
        }
    }

    #[test]
    fn page_requires_matching_identity_and_unique_ids() {
        let html = br#"<div id="application_config" data-userinfo="{&quot;logged_in&quot;:true,&quot;steamid&quot;:&quot;76561198000000001&quot;}"></div><a class="ugc" data-appid="431960" data-publishedfileid="111"></a><a class="ugc" data-appid="431960" data-publishedfileid="222"></a>Showing 1-2 of 2 entries"#;
        let page = parse_html(html, 76561198000000001).unwrap();
        assert_eq!(page.ids, vec![111, 222]);
        assert_eq!(page.total, 2);
        let missing_total = std::str::from_utf8(html)
            .unwrap()
            .split("Showing ")
            .next()
            .unwrap()
            .as_bytes();
        assert_eq!(
            parse_html(missing_total, 76561198000000001),
            Err(CommunityProbeError::Html),
        );
        assert_eq!(
            parse_html(html, 76561198000000002),
            Err(CommunityProbeError::Identity)
        );
        let duplicate = [
            html.as_slice(),
            br#"<a class="ugc" data-appid="431960" data-publishedfileid="111"></a>"#,
        ]
        .concat();
        assert_eq!(
            parse_html(&duplicate, 76561198000000001),
            Err(CommunityProbeError::Html)
        );
    }

    #[test]
    fn framing_rejects_compression_and_ambiguous_lengths() {
        assert_eq!(
            parse_response(
                SecretBytes(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}".to_vec()),
                8
            )
            .unwrap()
            .status,
            200
        );
        for raw in [
            b"HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\nContent-Length: 0\r\n\r\n".as_slice(),
            b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nContent-Length: 0\r\n\r\n".as_slice(),
        ] {
            assert!(parse_response(SecretBytes(raw.to_vec()), 8).is_err());
        }
    }

    #[test]
    fn request_formatting_is_redacted() {
        let body = multipart(
            "boundary",
            &[
                ("nonce", "synthetic-secret"),
                ("sessionid", "0123456789abcdef01234567"),
            ],
        )
        .unwrap();
        let request = secret_post(LOGIN, "/jwt/finalizelogin", "boundary", &body).unwrap();
        assert_eq!(format!("{request:?}"), "[REDACTED]");
        assert!(!request.expose_secret().contains("Cookie: sessionid="));
    }
}

fn parse_total(html: &str) -> Option<u32> {
    let showing = html.find("Showing ")? + "Showing ".len();
    let text = &html[showing..];
    let separator = text.find(" of ")?;
    let range = &text[..separator];
    let mut bounds = range.split('-');
    bounds.next()?.trim().parse::<u32>().ok()?;
    bounds.next()?.trim().parse::<u32>().ok()?;
    if bounds.next().is_some() {
        return None;
    }
    let tail = &text[separator + 4..];
    let count = tail.bytes().take_while(|b| b.is_ascii_digit()).count();
    if count == 0 || !tail[count..].starts_with(" entries") {
        return None;
    }
    tail[..count].parse().ok()
}
