use std::time::{Duration, Instant};

use tokio::net::TcpStream;

use crate::models::{CheckResult, Kind, Monitor};

pub async fn run(client: &reqwest::Client, m: &Monitor) -> CheckResult {
    let timeout = Duration::from_millis(m.timeout_ms.into());
    match m.kind {
        Kind::Http => http(client, m, timeout).await,
        Kind::Tcp => tcp(&m.target, timeout).await,
    }
}

fn elapsed_ms(start: Instant) -> u32 {
    start.elapsed().as_millis().min(u32::MAX as u128) as u32
}

fn fail(latency_ms: Option<u32>, status_code: Option<u16>, error: impl Into<String>) -> CheckResult {
    let mut error = error.into();
    error.truncate(300);
    CheckResult { ok: false, latency_ms, status_code, error: Some(error) }
}

async fn http(client: &reqwest::Client, m: &Monitor, timeout: Duration) -> CheckResult {
    let start = Instant::now();
    let resp = match client.get(&m.target).timeout(timeout).send().await {
        Ok(r) => r,
        Err(e) => return fail(None, None, describe(&e)),
    };
    let latency = elapsed_ms(start);
    let status = resp.status();
    let code = status.as_u16();

    let status_ok = match m.expected_status {
        Some(expected) => code == expected,
        None => status.is_success() || status.is_redirection(),
    };
    if !status_ok {
        return fail(Some(latency), Some(code), format!("unexpected status {code}"));
    }

    if let Some(keyword) = &m.keyword {
        match resp.text().await {
            Ok(body) if body.contains(keyword.as_str()) => {}
            Ok(_) => return fail(Some(latency), Some(code), format!("keyword \"{keyword}\" not found")),
            Err(e) => return fail(Some(latency), Some(code), describe(&e)),
        }
    }

    CheckResult { ok: true, latency_ms: Some(latency), status_code: Some(code), error: None }
}

async fn tcp(target: &str, timeout: Duration) -> CheckResult {
    let start = Instant::now();
    match tokio::time::timeout(timeout, TcpStream::connect(target)).await {
        Ok(Ok(_)) => CheckResult { ok: true, latency_ms: Some(elapsed_ms(start)), status_code: None, error: None },
        Ok(Err(e)) => fail(None, None, describe_io(&e)),
        Err(_) => fail(None, None, "timeout"),
    }
}

fn describe_io(e: &std::io::Error) -> String {
    use std::io::ErrorKind::*;
    match e.kind() {
        ConnectionRefused => "connection refused".into(),
        ConnectionReset | ConnectionAborted => "connection reset".into(),
        TimedOut => "timeout".into(),
        NotFound => "host not found".into(),
        _ => format!("connection failed ({})", e.kind()),
    }
}

fn describe(e: &reqwest::Error) -> String {
    if e.is_timeout() {
        "timeout".into()
    } else if e.is_connect() {
        "connection failed".into()
    } else if e.is_redirect() {
        "too many redirects".into()
    } else {
        // The top-level message just repeats the URL ("error sending request for url (...)"),
        // the innermost cause is the part that actually says what went wrong.
        let mut cause: &dyn std::error::Error = e;
        while let Some(next) = cause.source() {
            cause = next;
        }
        if std::ptr::eq(cause as *const _ as *const u8, e as *const _ as *const u8) {
            "request failed".into()
        } else {
            format!("request failed: {cause}")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn tcp_check_detects_open_and_closed_ports() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let up = tcp(&addr.to_string(), Duration::from_secs(2)).await;
        assert!(up.ok);

        drop(listener);
        let down = tcp(&addr.to_string(), Duration::from_secs(2)).await;
        assert!(!down.ok);
        assert!(down.error.is_some());
    }
}
