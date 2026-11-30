use serde_json::json;
use tracing::warn;

use crate::models::Monitor;

pub enum Alert<'a> {
    Down { monitor: &'a Monitor, reason: &'a str },
    Recovered { monitor: &'a Monitor, downtime_secs: i64 },
    Test,
}

pub async fn send(client: &reqwest::Client, webhook: Option<&str>, alert: Alert<'_>) -> Result<(), String> {
    let Some(url) = webhook else { return Err("PULSE_DISCORD_WEBHOOK is not set".into()) };

    let (title, description, color) = match alert {
        Alert::Down { monitor, reason } => (
            format!("{} is down", monitor.name),
            format!("`{}`\n{}", monitor.target, reason),
            0xE5484D,
        ),
        Alert::Recovered { monitor, downtime_secs } => (
            format!("{} is back up", monitor.name),
            format!("`{}`\nDown for {}", monitor.target, format_duration(downtime_secs)),
            0x30A46C,
        ),
        Alert::Test => (
            "Test message from Pulse".to_string(),
            "If you can read this, alerts are working.".to_string(),
            0x5B8DEF,
        ),
    };

    let body = json!({
        "username": "Pulse",
        "embeds": [{ "title": title, "description": description, "color": color }]
    });

    match client.post(url).json(&body).send().await {
        Ok(r) if r.status().is_success() => Ok(()),
        Ok(r) => {
            warn!(status = %r.status(), "discord webhook rejected the alert");
            Err(format!("discord answered with {}", r.status()))
        }
        Err(e) => {
            warn!(error = %e, "could not reach discord webhook");
            Err("could not reach discord".into())
        }
    }
}

pub fn format_duration(secs: i64) -> String {
    let secs = secs.max(0);
    let (d, h, m, s) = (secs / 86_400, secs % 86_400 / 3600, secs % 3600 / 60, secs % 60);
    match (d, h, m) {
        (0, 0, 0) => format!("{s}s"),
        (0, 0, _) => format!("{m}m {s}s"),
        (0, _, _) => format!("{h}h {m}m"),
        _ => format!("{d}d {h}h"),
    }
}

#[cfg(test)]
mod tests {
    use super::format_duration;

    #[test]
    fn formats_durations() {
        assert_eq!(format_duration(42), "42s");
        assert_eq!(format_duration(252), "4m 12s");
        assert_eq!(format_duration(3 * 3600 + 5 * 60 + 9), "3h 5m");
        assert_eq!(format_duration(2 * 86_400 + 3600), "2d 1h");
        assert_eq!(format_duration(-5), "0s");
    }
}
