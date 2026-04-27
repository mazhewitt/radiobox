use anyhow::{bail, Context, Result};
use reqwest::{StatusCode, Url};
use std::net::IpAddr;
use std::process::Stdio;
use std::str::FromStr;
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{lookup_host, TcpListener, TcpStream};
use tokio::task::JoinHandle;
use tokio::time::{sleep, Duration};

use crate::config::normalize_socks_proxy_url;

pub async fn play(url: &str, socks_proxy: Option<&str>) -> Result<()> {
    ensure_mpv_available().await?;

    if is_dash_manifest(url) {
        let proxy = socks_proxy.ok_or_else(|| {
            anyhow::anyhow!(
                "BBC live DASH manifests require the laptop VM SOCKS tunnel for segment fetches. Start the SSH SOCKS tunnel and export SOCKS_PROXY=socks5://localhost:1080."
            )
        })?;
        println!("Starting local mpv (streaming DASH via SOCKS)");
        return play_dash_manifest(url, proxy).await;
    }

    let direct_status = head_direct_status(url).await.ok();
    let needs_proxy = should_proxy_url(url, direct_status);
    let mut proxy_task = None;
    let proxy_flag = if needs_proxy {
        let proxy = socks_proxy.ok_or_else(|| {
            let reason = match direct_status {
                Some(s) => format!("returned {s}"),
                None => "failed (connection error)".to_string(),
            };
            anyhow::anyhow!(
                "Direct HEAD on {url} {reason} (likely UK geo-gated or broken upstream URL) \
                 and SOCKS_PROXY is not set. Start the SSH SOCKS tunnel and export \
                 SOCKS_PROXY=socks5://localhost:1080."
            )
        })?;
        let (proxy_arg, task) = prepare_mpv_proxy_arg(proxy).await?;
        proxy_task = task;
        Some(proxy_arg)
    } else {
        None
    };

    println!(
        "Starting local mpv ({})",
        if proxy_flag.is_some() { "via SOCKS proxy" } else { "direct" }
    );

    let mut cmd = tokio::process::Command::new("mpv");
    cmd.arg("--no-video");
    if let Some(flag) = &proxy_flag {
        cmd.arg(flag);
    }
    cmd.arg(url);

    let status = match cmd.status().await {
        Ok(status) => status,
        Err(e) => {
            stop_proxy_task(proxy_task).await;
            return Err(if e.kind() == std::io::ErrorKind::NotFound {
                mpv_missing_error()
            } else {
                anyhow::anyhow!("failed to spawn mpv: {e}")
            });
        }
    };

    stop_proxy_task(proxy_task).await;

    if !status.success() {
        bail!("mpv exited with {status}");
    }

    Ok(())
}

async fn play_dash_manifest(url: &str, socks_proxy: &str) -> Result<()> {
    let client = build_proxied_client(socks_proxy)?;
    let manifest_xml = client
        .get(url)
        .send()
        .await
        .map_err(|e| anyhow::anyhow!("fetching live DASH manifest {url}: {e}"))?
        .error_for_status()
        .map_err(|e| anyhow::anyhow!("live DASH manifest {url} returned error: {e}"))?
        .text()
        .await
        .map_err(|e| anyhow::anyhow!("reading live DASH manifest {url}: {e}"))?;
    let stream = parse_live_dash_manifest(&manifest_xml)?;

    let mut cmd = tokio::process::Command::new("mpv");
    cmd.arg("--no-video")
        .arg("--force-seekable=no")
        .arg("--demuxer-lavf-format=mp4")
        .arg("-")
        .stdin(Stdio::piped());

    let mut child = cmd.spawn().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            mpv_missing_error()
        } else {
            anyhow::anyhow!("failed to spawn mpv: {e}")
        }
    })?;
    let mut stdin = child
        .stdin
        .take()
        .context("failed to open stdin for local mpv process")?;

    let init = fetch_required_bytes(&client, &stream.init_url()).await?;
    write_fragment(&mut stdin, &mut child, &init).await?;

    let live_edge = find_live_segment_number(&client, &stream).await?;
    let mut next_segment = live_edge.saturating_sub(2).max(stream.start_number);

    loop {
        if let Some(status) = child
            .try_wait()
            .map_err(|e| anyhow::anyhow!("checking mpv status: {e}"))?
        {
            if status.success() {
                return Ok(());
            }
            bail!("mpv exited with {status}");
        }

        match fetch_optional_bytes(&client, &stream.media_url(next_segment)).await? {
            Some(fragment) => {
                write_fragment(&mut stdin, &mut child, &fragment).await?;
                next_segment += 1;
            }
            None => sleep(Duration::from_millis(stream.segment_duration_millis.max(1000) / 4)).await,
        }
    }
}

async fn write_fragment(
    stdin: &mut tokio::process::ChildStdin,
    child: &mut tokio::process::Child,
    fragment: &[u8],
) -> Result<()> {
    match stdin.write_all(fragment).await {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => {
            let status = child
                .wait()
                .await
                .map_err(|wait_err| anyhow::anyhow!("waiting for mpv after broken pipe: {wait_err}"))?;
            if status.success() {
                return Ok(());
            }
            bail!("mpv exited with {status}");
        }
        Err(e) => return Err(anyhow::anyhow!("writing fragment to mpv stdin: {e}")),
    }

    stdin
        .flush()
        .await
        .map_err(|e| anyhow::anyhow!("flushing fragment to mpv stdin: {e}"))?;
    Ok(())
}

async fn find_live_segment_number(client: &reqwest::Client, stream: &LiveDashStream) -> Result<u64> {
    let estimate = stream.estimate_live_segment_number()?;

    for offset in 0..128_u64 {
        let lower = estimate.saturating_sub(offset).max(stream.start_number);
        if segment_exists(client, &stream.media_url(lower)).await? {
            return Ok(lower);
        }

        if offset > 0 {
            let upper = estimate + offset;
            if segment_exists(client, &stream.media_url(upper)).await? {
                return Ok(upper);
            }
        }
    }

    bail!("could not locate a live BBC segment near estimated segment {estimate}")
}

async fn segment_exists(client: &reqwest::Client, url: &str) -> Result<bool> {
    let response = client
        .head(url)
        .send()
        .await
        .map_err(|e| anyhow::anyhow!("probing live DASH segment {url}: {e}"))?;

    match response.status() {
        StatusCode::OK => Ok(true),
        StatusCode::NOT_FOUND | StatusCode::GONE => Ok(false),
        other => Err(anyhow::anyhow!("live DASH segment probe {url} returned {other}")),
    }
}

async fn fetch_required_bytes(client: &reqwest::Client, url: &str) -> Result<Vec<u8>> {
    client
        .get(url)
        .send()
        .await
        .map_err(|e| anyhow::anyhow!("fetching {url}: {e}"))?
        .error_for_status()
        .map_err(|e| anyhow::anyhow!("fetching {url} returned error: {e}"))?
        .bytes()
        .await
        .map(|bytes| bytes.to_vec())
        .map_err(|e| anyhow::anyhow!("reading bytes from {url}: {e}"))
}

async fn fetch_optional_bytes(client: &reqwest::Client, url: &str) -> Result<Option<Vec<u8>>> {
    let response = client
        .get(url)
        .send()
        .await
        .map_err(|e| anyhow::anyhow!("fetching live DASH segment {url}: {e}"))?;

    match response.status() {
        StatusCode::OK => response
            .bytes()
            .await
            .map(|bytes| Some(bytes.to_vec()))
            .map_err(|e| anyhow::anyhow!("reading bytes from {url}: {e}")),
        StatusCode::NOT_FOUND | StatusCode::GONE => Ok(None),
        other => Err(anyhow::anyhow!("live DASH segment {url} returned {other}")),
    }
}

fn build_proxied_client(proxy: &str) -> Result<reqwest::Client> {
    let proxy = normalize_socks_proxy_url(proxy);
    let proxy = reqwest::Proxy::all(proxy.as_ref())
        .map_err(|e| anyhow::anyhow!("parsing SOCKS proxy '{}': {e}", proxy.as_ref()))?;
    reqwest::Client::builder()
        .proxy(proxy)
        .build()
        .map_err(|e| anyhow::anyhow!("building proxied reqwest client: {e}"))
}

fn should_proxy_url(url: &str, direct_status: Option<u16>) -> bool {
    is_dash_manifest(url) || direct_status.map_or(true, |s| !(200..400).contains(&s))
}

fn is_dash_manifest(url: &str) -> bool {
    Url::parse(url)
        .map(|parsed| parsed.path().to_ascii_lowercase().ends_with(".mpd"))
        .unwrap_or_else(|_| url.to_ascii_lowercase().ends_with(".mpd"))
}

fn parse_live_dash_manifest(xml: &str) -> Result<LiveDashStream> {
    let mpd_tag = first_opening_tag(xml, "MPD").context("live DASH manifest missing MPD tag")?;
    let availability_start = extract_attr(mpd_tag, "availabilityStartTime")
        .context("live DASH manifest missing availabilityStartTime")?;
    let base_url = extract_tag_text(xml, "BaseURL").context("live DASH manifest missing BaseURL")?;
    let availability_start_unix_secs = parse_rfc3339_z(availability_start)?;

    let mut remaining = xml;
    let mut selected: Option<(u64, LiveDashStream)> = None;

    while let Some(start_idx) = remaining.find("<AdaptationSet") {
        let tail = &remaining[start_idx..];
        let end_idx = tail
            .find("</AdaptationSet>")
            .context("unterminated AdaptationSet in live DASH manifest")?;
        let block = &tail[..end_idx + "</AdaptationSet>".len()];
        remaining = &tail[end_idx + "</AdaptationSet>".len()..];

        if !block.contains("contentType=\"audio\"") {
            continue;
        }

        let segment_template = first_opening_tag(block, "SegmentTemplate")
            .context("audio AdaptationSet missing SegmentTemplate")?;
        let init_template = extract_attr(segment_template, "initialization")
            .context("SegmentTemplate missing initialization")?
            .to_string();
        let media_template = extract_attr(segment_template, "media")
            .context("SegmentTemplate missing media")?
            .to_string();
        let start_number = extract_attr(segment_template, "startNumber")
            .unwrap_or("1")
            .parse::<u64>()
            .map_err(|e| anyhow::anyhow!("invalid startNumber in live DASH manifest: {e}"))?;
        let duration = extract_attr(segment_template, "duration")
            .context("SegmentTemplate missing duration")?
            .parse::<u64>()
            .map_err(|e| anyhow::anyhow!("invalid SegmentTemplate duration: {e}"))?;
        let timescale = extract_attr(segment_template, "timescale")
            .context("SegmentTemplate missing timescale")?
            .parse::<u64>()
            .map_err(|e| anyhow::anyhow!("invalid SegmentTemplate timescale: {e}"))?;
        if timescale == 0 {
            bail!("SegmentTemplate timescale must be non-zero")
        }

        let mut representation_scan = block;
        let mut best_representation: Option<(u64, String)> = None;
        while let Some(tag) = next_opening_tag(&mut representation_scan, "Representation") {
            let bandwidth = extract_attr(tag, "bandwidth")
                .context("Representation missing bandwidth")?
                .parse::<u64>()
                .map_err(|e| anyhow::anyhow!("invalid Representation bandwidth: {e}"))?;
            let representation_id = extract_attr(tag, "id")
                .context("Representation missing id")?
                .to_string();

            if best_representation
                .as_ref()
                .map_or(true, |(best_bandwidth, _)| bandwidth > *best_bandwidth)
            {
                best_representation = Some((bandwidth, representation_id));
            }
        }

        let Some((bandwidth, representation_id)) = best_representation else {
            continue;
        };

        let candidate = LiveDashStream {
            base_url: base_url.clone(),
            init_template: init_template.clone(),
            media_template: media_template.clone(),
            representation_id,
            start_number,
            segment_duration_millis: duration.saturating_mul(1000) / timescale,
            availability_start_unix_secs,
        };

        if selected
            .as_ref()
            .map_or(true, |(best_bandwidth, _)| bandwidth > *best_bandwidth)
        {
            selected = Some((bandwidth, candidate));
        }
    }

    selected
        .map(|(_, stream)| stream)
        .context("live DASH manifest did not contain any audio representations")
}

fn first_opening_tag<'a>(xml: &'a str, tag_name: &str) -> Option<&'a str> {
    let mut remaining = xml;
    next_opening_tag(&mut remaining, tag_name)
}

fn next_opening_tag<'a>(remaining: &mut &'a str, tag_name: &str) -> Option<&'a str> {
    let needle = format!("<{tag_name}");
    let start = remaining.find(&needle)?;
    let tail = &remaining[start..];
    let end = tail.find('>')?;
    *remaining = &tail[end + 1..];
    Some(&tail[..end + 1])
}

fn extract_attr<'a>(tag: &'a str, attr_name: &str) -> Option<&'a str> {
    let needle = format!(r#"{attr_name}=""#);
    let start = tag.find(&needle)? + needle.len();
    let rest = &tag[start..];
    let end = rest.find('"')?;
    Some(&rest[..end])
}

fn extract_tag_text(xml: &str, tag_name: &str) -> Option<String> {
    let open_needle = format!("<{tag_name}");
    let close_needle = format!("</{tag_name}>");
    let start = xml.find(&open_needle)?;
    let tail = &xml[start..];
    let open_end = tail.find('>')?;
    let content = &tail[open_end + 1..];
    let close = content.find(&close_needle)?;
    Some(content[..close].trim().to_string())
}

fn parse_rfc3339_z(value: &str) -> Result<i64> {
    if value.len() != 20 || !value.ends_with('Z') {
        bail!("unsupported RFC3339 timestamp '{value}'")
    }

    let year = value[0..4]
        .parse::<i32>()
        .map_err(|e| anyhow::anyhow!("invalid RFC3339 year in '{value}': {e}"))?;
    let month = value[5..7]
        .parse::<u32>()
        .map_err(|e| anyhow::anyhow!("invalid RFC3339 month in '{value}': {e}"))?;
    let day = value[8..10]
        .parse::<u32>()
        .map_err(|e| anyhow::anyhow!("invalid RFC3339 day in '{value}': {e}"))?;
    let hour = value[11..13]
        .parse::<u32>()
        .map_err(|e| anyhow::anyhow!("invalid RFC3339 hour in '{value}': {e}"))?;
    let minute = value[14..16]
        .parse::<u32>()
        .map_err(|e| anyhow::anyhow!("invalid RFC3339 minute in '{value}': {e}"))?;
    let second = value[17..19]
        .parse::<u32>()
        .map_err(|e| anyhow::anyhow!("invalid RFC3339 second in '{value}': {e}"))?;

    let days = days_from_civil(year, month, day);
    Ok(days * 86_400 + hour as i64 * 3600 + minute as i64 * 60 + second as i64)
}

fn days_from_civil(year: i32, month: u32, day: u32) -> i64 {
    let mut year = year as i64;
    let month = month as i64;
    let day = day as i64;

    year -= i64::from(month <= 2);
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let yoe = year - era * 400;
    let month_index = month + if month > 2 { -3 } else { 9 };
    let doy = (153 * month_index + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

async fn prepare_mpv_proxy_arg(proxy: &str) -> Result<(String, Option<JoinHandle<()>>)> {
    let parsed = Url::parse(proxy).map_err(|e| anyhow::anyhow!("parsing SOCKS_PROXY '{proxy}': {e}"))?;
    match parsed.scheme() {
        "http" | "https" => Ok((format!("--http-proxy={proxy}"), None)),
        "socks5" | "socks5h" => {
            let (http_proxy_url, task) =
                start_http_connect_proxy(SocksProxyConfig::from_url(&parsed)?).await?;
            Ok((format!("--http-proxy={http_proxy_url}"), Some(task)))
        }
        other => bail!(
            "SOCKS_PROXY scheme '{other}' is unsupported for local mpv playback; use socks5://, socks5h://, http://, or https://"
        ),
    }
}

async fn stop_proxy_task(task: Option<JoinHandle<()>>) {
    if let Some(task) = task {
        task.abort();
        let _ = task.await;
    }
}

async fn start_http_connect_proxy(proxy: SocksProxyConfig) -> Result<(String, JoinHandle<()>)> {
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .await
        .map_err(|e| anyhow::anyhow!("binding local mpv HTTP proxy: {e}"))?;
    let addr = listener
        .local_addr()
        .map_err(|e| anyhow::anyhow!("reading local mpv HTTP proxy address: {e}"))?;

    let task = tokio::spawn(async move {
        loop {
            let (stream, _) = match listener.accept().await {
                Ok(conn) => conn,
                Err(_) => break,
            };
            let proxy = proxy.clone();
            tokio::spawn(async move {
                if let Err(e) = handle_proxy_client(stream, proxy).await {
                    eprintln!("local mpv proxy error: {e}");
                }
            });
        }
    });

    Ok((format!("http://{addr}"), task))
}

async fn handle_proxy_client(mut client: TcpStream, proxy: SocksProxyConfig) -> Result<()> {
    let (request, buffered_tunnel_bytes) = read_http_request(&mut client).await?;
    let (host, port) = parse_connect_request(&request)?;
    let mut upstream = connect_via_socks(&proxy, &host, port).await?;

    client
        .write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
        .await
        .map_err(|e| anyhow::anyhow!("writing CONNECT response: {e}"))?;

    if !buffered_tunnel_bytes.is_empty() {
        upstream
            .write_all(&buffered_tunnel_bytes)
            .await
            .map_err(|e| anyhow::anyhow!("forwarding buffered tunnel bytes: {e}"))?;
    }

    tokio::io::copy_bidirectional(&mut client, &mut upstream)
        .await
        .map_err(|e| anyhow::anyhow!("proxy tunnel copy failed: {e}"))?;

    Ok(())
}

async fn read_http_request(stream: &mut TcpStream) -> Result<(Vec<u8>, Vec<u8>)> {
    const MAX_HEADER_BYTES: usize = 16 * 1024;

    let mut buf = Vec::new();
    let mut chunk = [0_u8; 1024];

    loop {
        let read = stream
            .read(&mut chunk)
            .await
            .map_err(|e| anyhow::anyhow!("reading CONNECT request: {e}"))?;
        if read == 0 {
            bail!("client closed before sending CONNECT request");
        }
        buf.extend_from_slice(&chunk[..read]);

        if let Some(end) = header_end(&buf) {
            let remainder = buf[end..].to_vec();
            buf.truncate(end);
            return Ok((buf, remainder));
        }

        if buf.len() > MAX_HEADER_BYTES {
            bail!("CONNECT request exceeded {MAX_HEADER_BYTES} bytes");
        }
    }
}

fn header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4)
        .position(|window| window == b"\r\n\r\n")
        .map(|idx| idx + 4)
}

fn parse_connect_request(request: &[u8]) -> Result<(String, u16)> {
    let request = std::str::from_utf8(request)
        .map_err(|e| anyhow::anyhow!("CONNECT request was not valid UTF-8: {e}"))?;
    let request_line = request
        .split("\r\n")
        .next()
        .context("CONNECT request missing request line")?;

    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or_default();
    let authority = parts.next().unwrap_or_default();

    if !method.eq_ignore_ascii_case("CONNECT") {
        bail!("local mpv proxy only supports CONNECT requests, got '{method}'")
    }
    if authority.is_empty() {
        bail!("CONNECT request missing authority")
    }

    if let Some((host, port)) = authority.rsplit_once(':') {
        let port = port
            .parse::<u16>()
            .map_err(|e| anyhow::anyhow!("invalid CONNECT port in '{authority}': {e}"))?;
        Ok((host.to_string(), port))
    } else {
        Ok((authority.to_string(), 443))
    }
}

async fn connect_via_socks(proxy: &SocksProxyConfig, host: &str, port: u16) -> Result<TcpStream> {
    let mut stream = TcpStream::connect((&*proxy.host, proxy.port))
        .await
        .map_err(|e| anyhow::anyhow!("connecting to SOCKS proxy {}:{}: {e}", proxy.host, proxy.port))?;

    let methods: Vec<u8> = if proxy.username.is_some() {
        vec![0x00, 0x02]
    } else {
        vec![0x00]
    };
    let mut greeting = vec![0x05, methods.len() as u8];
    greeting.extend_from_slice(&methods);
    stream
        .write_all(&greeting)
        .await
        .map_err(|e| anyhow::anyhow!("writing SOCKS greeting: {e}"))?;

    let mut greeting_reply = [0_u8; 2];
    stream
        .read_exact(&mut greeting_reply)
        .await
        .map_err(|e| anyhow::anyhow!("reading SOCKS greeting reply: {e}"))?;
    if greeting_reply[0] != 0x05 {
        bail!("unexpected SOCKS version {} in greeting reply", greeting_reply[0]);
    }

    match greeting_reply[1] {
        0x00 => {}
        0x02 => authenticate_socks_userpass(&mut stream, proxy).await?,
        0xff => bail!("SOCKS proxy rejected all authentication methods"),
        other => bail!("SOCKS proxy selected unsupported authentication method {other}"),
    }

    let target = if proxy.remote_dns {
        TargetAddr::Domain(host.to_string())
    } else if let Ok(ip) = IpAddr::from_str(host) {
        TargetAddr::Ip(ip)
    } else {
        let resolved = lookup_host((host, port))
            .await
            .map_err(|e| anyhow::anyhow!("resolving {host}:{port} for SOCKS proxy: {e}"))?
            .next()
            .context(format!("no addresses found for {host}:{port}"))?;
        TargetAddr::Ip(resolved.ip())
    };

    let connect_request = build_socks_connect_request(&target, port)?;
    stream
        .write_all(&connect_request)
        .await
        .map_err(|e| anyhow::anyhow!("writing SOCKS CONNECT request: {e}"))?;

    read_socks_connect_reply(&mut stream).await?;
    Ok(stream)
}

async fn authenticate_socks_userpass(stream: &mut TcpStream, proxy: &SocksProxyConfig) -> Result<()> {
    let username = proxy
        .username
        .as_deref()
        .context("SOCKS proxy requested username/password auth but no username was configured")?;
    let password = proxy.password.as_deref().unwrap_or("");

    if username.len() > u8::MAX as usize || password.len() > u8::MAX as usize {
        bail!("SOCKS proxy credentials are too long for username/password auth")
    }

    let mut auth_request = Vec::with_capacity(3 + username.len() + password.len());
    auth_request.push(0x01);
    auth_request.push(username.len() as u8);
    auth_request.extend_from_slice(username.as_bytes());
    auth_request.push(password.len() as u8);
    auth_request.extend_from_slice(password.as_bytes());
    stream
        .write_all(&auth_request)
        .await
        .map_err(|e| anyhow::anyhow!("writing SOCKS auth request: {e}"))?;

    let mut auth_reply = [0_u8; 2];
    stream
        .read_exact(&mut auth_reply)
        .await
        .map_err(|e| anyhow::anyhow!("reading SOCKS auth reply: {e}"))?;
    if auth_reply != [0x01, 0x00] {
        bail!("SOCKS username/password authentication failed")
    }

    Ok(())
}

fn build_socks_connect_request(target: &TargetAddr, port: u16) -> Result<Vec<u8>> {
    let mut request = vec![0x05, 0x01, 0x00];
    match target {
        TargetAddr::Ip(IpAddr::V4(ip)) => {
            request.push(0x01);
            request.extend_from_slice(&ip.octets());
        }
        TargetAddr::Ip(IpAddr::V6(ip)) => {
            request.push(0x04);
            request.extend_from_slice(&ip.octets());
        }
        TargetAddr::Domain(host) => {
            if host.len() > u8::MAX as usize {
                bail!("SOCKS target hostname is too long: {host}")
            }
            request.push(0x03);
            request.push(host.len() as u8);
            request.extend_from_slice(host.as_bytes());
        }
    }
    request.extend_from_slice(&port.to_be_bytes());
    Ok(request)
}

async fn read_socks_connect_reply(stream: &mut TcpStream) -> Result<()> {
    let mut header = [0_u8; 4];
    stream
        .read_exact(&mut header)
        .await
        .map_err(|e| anyhow::anyhow!("reading SOCKS CONNECT reply: {e}"))?;
    if header[0] != 0x05 {
        bail!("unexpected SOCKS version {} in CONNECT reply", header[0]);
    }
    if header[1] != 0x00 {
        bail!("SOCKS CONNECT failed: {}", socks_reply_message(header[1]));
    }

    match header[3] {
        0x01 => drain_reply_addr(stream, 4).await?,
        0x04 => drain_reply_addr(stream, 16).await?,
        0x03 => {
            let mut len = [0_u8; 1];
            stream
                .read_exact(&mut len)
                .await
                .map_err(|e| anyhow::anyhow!("reading SOCKS domain reply length: {e}"))?;
            drain_reply_addr(stream, len[0] as usize).await?;
        }
        atyp => bail!("SOCKS CONNECT reply used unknown address type {atyp}"),
    }

    let mut port = [0_u8; 2];
    stream
        .read_exact(&mut port)
        .await
        .map_err(|e| anyhow::anyhow!("reading SOCKS reply port: {e}"))?;
    Ok(())
}

async fn drain_reply_addr(stream: &mut TcpStream, bytes: usize) -> Result<()> {
    let mut addr = vec![0_u8; bytes];
    stream
        .read_exact(&mut addr)
        .await
        .map_err(|e| anyhow::anyhow!("reading SOCKS reply address: {e}"))?;
    Ok(())
}

fn socks_reply_message(code: u8) -> &'static str {
    match code {
        0x01 => "general SOCKS server failure",
        0x02 => "connection not allowed by ruleset",
        0x03 => "network unreachable",
        0x04 => "host unreachable",
        0x05 => "connection refused",
        0x06 => "TTL expired",
        0x07 => "command not supported",
        0x08 => "address type not supported",
        _ => "unknown SOCKS error",
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct SocksProxyConfig {
    host: String,
    port: u16,
    remote_dns: bool,
    username: Option<String>,
    password: Option<String>,
}

impl SocksProxyConfig {
    fn from_url(url: &Url) -> Result<Self> {
        let remote_dns = match url.scheme() {
            "socks5h" => true,
            "socks5" => false,
            other => bail!("unsupported SOCKS proxy scheme '{other}'"),
        };

        Ok(Self {
            host: url
                .host_str()
                .context("SOCKS proxy URL missing host")?
                .to_string(),
            port: url.port().unwrap_or(1080),
            remote_dns,
            username: (!url.username().is_empty()).then(|| url.username().to_string()),
            password: url.password().map(|p| p.to_string()),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct LiveDashStream {
    base_url: String,
    init_template: String,
    media_template: String,
    representation_id: String,
    start_number: u64,
    segment_duration_millis: u64,
    availability_start_unix_secs: i64,
}

impl LiveDashStream {
    fn init_url(&self) -> String {
        self.base_url
            .clone()
            + &self
                .init_template
                .replace("$RepresentationID$", &self.representation_id)
    }

    fn media_url(&self, number: u64) -> String {
        self.base_url.clone()
            + &self
                .media_template
                .replace("$RepresentationID$", &self.representation_id)
                .replace("$Number$", &number.to_string())
    }

    fn estimate_live_segment_number(&self) -> Result<u64> {
        if self.segment_duration_millis == 0 {
            bail!("segment duration must be non-zero for live DASH playback")
        }

        let now_millis = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|e| anyhow::anyhow!("reading system clock for live DASH playback: {e}"))?
            .as_millis() as i128;
        let availability_millis = i128::from(self.availability_start_unix_secs) * 1000;

        if now_millis <= availability_millis {
            return Ok(self.start_number);
        }

        let elapsed = (now_millis - availability_millis) as u128;
        Ok(self.start_number + (elapsed / u128::from(self.segment_duration_millis)) as u64)
    }
}

enum TargetAddr {
    Ip(IpAddr),
    Domain(String),
}

async fn head_direct_status(url: &str) -> Result<u16> {
    let client = reqwest::Client::builder()
        .build()
        .map_err(|e| anyhow::anyhow!("building reqwest client: {e}"))?;
    let resp = client
        .head(url)
        .send()
        .await
        .map_err(|e| anyhow::anyhow!("HEAD {url} failed: {e}"))?;
    Ok(resp.status().as_u16())
}

async fn ensure_mpv_available() -> Result<()> {
    static CHECKED: OnceLock<Result<(), String>> = OnceLock::new();
    if let Some(cached) = CHECKED.get() {
        return cached.clone().map_err(|m| anyhow::anyhow!(m));
    }

    let result = match tokio::process::Command::new("mpv")
        .arg("--version")
        .output()
        .await
    {
        Ok(out) if out.status.success() => Ok(()),
        Ok(out) => Err(format!(
            "`mpv --version` exited with status {} — install mpv (`brew install mpv` on macOS, `apt-get install mpv` on Debian)",
            out.status
        )),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            Err(mpv_missing_message().to_string())
        }
        Err(e) => Err(format!("checking mpv availability: {e}")),
    };

    let _ = CHECKED.set(result.clone());
    result.map_err(|m| anyhow::anyhow!(m))
}

fn mpv_missing_error() -> anyhow::Error {
    anyhow::anyhow!(mpv_missing_message())
}

fn mpv_missing_message() -> &'static str {
    "mpv not found on $PATH — install it: `brew install mpv` (macOS) or `apt-get install mpv` (Debian)"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dash_manifests_force_proxy_even_when_outer_head_is_public() {
        assert!(should_proxy_url(
            "https://a.files.bbci.co.uk/example/live/test.mpd",
            Some(200)
        ));
    }

    #[test]
    fn parse_connect_request_extracts_authority() {
        let (host, port) = parse_connect_request(
            b"CONNECT a.files.bbci.co.uk:443 HTTP/1.1\r\nHost: a.files.bbci.co.uk:443\r\n\r\n",
        )
        .unwrap();

        assert_eq!(host, "a.files.bbci.co.uk");
        assert_eq!(port, 443);
    }

    #[test]
    fn socks5h_proxy_uses_remote_dns() {
        let config = SocksProxyConfig::from_url(&Url::parse("socks5h://127.0.0.1:1080").unwrap())
            .unwrap();

        assert!(config.remote_dns);
        assert_eq!(config.host, "127.0.0.1");
        assert_eq!(config.port, 1080);
    }

    #[test]
    fn parse_rfc3339_z_handles_bbc_epoch_offset() {
        assert_eq!(parse_rfc3339_z("1969-12-31T23:59:44Z").unwrap(), -16);
    }

    #[test]
    fn parse_live_dash_manifest_selects_highest_bandwidth_audio_representation() {
                let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<MPD type="dynamic" availabilityStartTime="1969-12-31T23:59:44Z">
    <BaseURL>https://as-dash-uk-live.akamaized.net/pool_55057080/live/uk/bbc_radio_fourfm/bbc_radio_fourfm.isml/dash/</BaseURL>
    <Period>
        <AdaptationSet contentType="audio">
            <SegmentTemplate timescale="48000" initialization="bbc_radio_fourfm-$RepresentationID$.dash" media="bbc_radio_fourfm-$RepresentationID$-$Number$.m4s" startNumber="1" duration="307200"/>
            <Representation id="audio=128000" bandwidth="128000"/>
            <Representation id="audio=320000" bandwidth="320000"/>
        </AdaptationSet>
    </Period>
</MPD>"#;

        let stream = parse_live_dash_manifest(xml).unwrap();

        assert_eq!(stream.representation_id, "audio=320000");
        assert_eq!(stream.segment_duration_millis, 6400);
        assert_eq!(
            stream.init_url(),
            "https://as-dash-uk-live.akamaized.net/pool_55057080/live/uk/bbc_radio_fourfm/bbc_radio_fourfm.isml/dash/bbc_radio_fourfm-audio=320000.dash"
        );
        assert_eq!(
            stream.media_url(42),
            "https://as-dash-uk-live.akamaized.net/pool_55057080/live/uk/bbc_radio_fourfm/bbc_radio_fourfm.isml/dash/bbc_radio_fourfm-audio=320000-42.m4s"
        );
    }
}
