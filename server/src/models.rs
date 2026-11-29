use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Http,
    Tcp,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Http => "http",
            Kind::Tcp => "tcp",
        }
    }

    pub fn parse(s: &str) -> Option<Kind> {
        match s {
            "http" => Some(Kind::Http),
            "tcp" => Some(Kind::Tcp),
            _ => None,
        }
    }
}

#[derive(Serialize, Clone, Debug)]
pub struct Monitor {
    pub id: i64,
    pub name: String,
    pub kind: Kind,
    pub target: String,
    pub interval_secs: u32,
    pub timeout_ms: u32,
    pub expected_status: Option<u16>,
    pub keyword: Option<String>,
    pub paused: bool,
    pub created_at: i64,
}

pub const DEFAULT_INTERVAL: u32 = 60;
pub const DEFAULT_TIMEOUT: u32 = 10_000;

#[derive(Deserialize, Debug)]
pub struct NewMonitor {
    pub name: String,
    pub kind: Kind,
    pub target: String,
    pub interval_secs: Option<u32>,
    pub timeout_ms: Option<u32>,
    pub expected_status: Option<u16>,
    pub keyword: Option<String>,
}

#[derive(Deserialize, Debug, Default)]
pub struct MonitorPatch {
    pub name: Option<String>,
    pub interval_secs: Option<u32>,
    pub timeout_ms: Option<u32>,
    pub paused: Option<bool>,
}

pub fn validate_name(name: &str) -> Result<(), String> {
    let len = name.trim().chars().count();
    if len == 0 || len > 80 {
        return Err("name must be 1-80 characters".into());
    }
    Ok(())
}

pub fn validate_interval(secs: u32) -> Result<(), String> {
    if !(10..=86_400).contains(&secs) {
        return Err("interval_secs must be between 10 and 86400".into());
    }
    Ok(())
}

pub fn validate_timeout(ms: u32) -> Result<(), String> {
    if !(500..=30_000).contains(&ms) {
        return Err("timeout_ms must be between 500 and 30000".into());
    }
    Ok(())
}

pub fn validate_target(kind: Kind, target: &str) -> Result<(), String> {
    match kind {
        Kind::Http => {
            if !(target.starts_with("http://") || target.starts_with("https://")) {
                return Err("http targets must start with http:// or https://".into());
            }
            if target.len() > 2048 {
                return Err("url is too long".into());
            }
        }
        Kind::Tcp => {
            let (host, port) = target
                .rsplit_once(':')
                .ok_or("tcp targets must look like host:port")?;
            if host.is_empty() || port.parse::<u16>().map(|p| p == 0).unwrap_or(true) {
                return Err("tcp targets must look like host:port".into());
            }
        }
    }
    Ok(())
}

impl NewMonitor {
    pub fn validate(&self) -> Result<(), String> {
        validate_name(&self.name)?;
        validate_target(self.kind, &self.target)?;
        validate_interval(self.interval_secs.unwrap_or(DEFAULT_INTERVAL))?;
        validate_timeout(self.timeout_ms.unwrap_or(DEFAULT_TIMEOUT))?;
        if let Some(code) = self.expected_status {
            if !(100..=599).contains(&code) {
                return Err("expected_status must be a valid HTTP status".into());
            }
        }
        if self.kind == Kind::Tcp && (self.expected_status.is_some() || self.keyword.is_some()) {
            return Err("expected_status and keyword only work with http monitors".into());
        }
        Ok(())
    }
}

impl MonitorPatch {
    pub fn validate(&self) -> Result<(), String> {
        if let Some(name) = &self.name {
            validate_name(name)?;
        }
        if let Some(secs) = self.interval_secs {
            validate_interval(secs)?;
        }
        if let Some(ms) = self.timeout_ms {
            validate_timeout(ms)?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct CheckResult {
    pub ok: bool,
    pub latency_ms: Option<u32>,
    pub status_code: Option<u16>,
    pub error: Option<String>,
}

#[derive(Serialize, Debug)]
pub struct Check {
    pub id: i64,
    pub monitor_id: i64,
    pub ts: i64,
    pub ok: bool,
    pub latency_ms: Option<u32>,
    pub status_code: Option<u16>,
    pub error: Option<String>,
}

#[derive(Serialize, Debug, Clone)]
pub struct Incident {
    pub id: i64,
    pub monitor_id: i64,
    pub monitor_name: String,
    pub started_at: i64,
    pub ended_at: Option<i64>,
    pub reason: String,
}

#[derive(Serialize, Debug)]
pub struct Bucket {
    pub start: i64,
    pub total: u32,
    pub ok: u32,
    pub avg_latency_ms: Option<f64>,
}

#[derive(Serialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Up,
    Down,
    Pending,
    Paused,
}

#[derive(Serialize, Debug)]
pub struct MonitorView {
    #[serde(flatten)]
    pub monitor: Monitor,
    pub status: Status,
    pub last_check_at: Option<i64>,
    pub last_latency_ms: Option<u32>,
    pub last_error: Option<String>,
    pub uptime_24h: Option<f64>,
    pub uptime_7d: Option<f64>,
}

#[derive(Serialize, Debug, Default)]
pub struct Summary {
    pub total: u32,
    pub up: u32,
    pub down: u32,
    pub pending: u32,
    pub paused: u32,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn http(target: &str) -> NewMonitor {
        NewMonitor {
            name: "site".into(),
            kind: Kind::Http,
            target: target.into(),
            interval_secs: None,
            timeout_ms: None,
            expected_status: None,
            keyword: None,
        }
    }

    #[test]
    fn accepts_valid_http_monitor() {
        assert!(http("https://example.com").validate().is_ok());
    }

    #[test]
    fn rejects_url_without_scheme() {
        assert!(http("example.com").validate().is_err());
    }

    #[test]
    fn validates_tcp_targets() {
        assert!(validate_target(Kind::Tcp, "db.local:5432").is_ok());
        assert!(validate_target(Kind::Tcp, "[::1]:22").is_ok());
        assert!(validate_target(Kind::Tcp, "db.local").is_err());
        assert!(validate_target(Kind::Tcp, "db.local:0").is_err());
        assert!(validate_target(Kind::Tcp, ":80").is_err());
    }

    #[test]
    fn rejects_out_of_range_interval() {
        let mut m = http("https://example.com");
        m.interval_secs = Some(5);
        assert!(m.validate().is_err());
    }

    #[test]
    fn keyword_is_http_only() {
        let m = NewMonitor {
            kind: Kind::Tcp,
            target: "localhost:80".into(),
            keyword: Some("ok".into()),
            ..http("x")
        };
        assert!(m.validate().is_err());
    }
}
