//! Runs checks on schedule and turns their results into incidents.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use tokio::time::MissedTickBehavior;
use tracing::{error, info, warn};

use crate::alert::{self, Alert};
use crate::models::{CheckResult, Monitor};
use crate::{checker, now, AppState};

/// A monitor counts as down after this many failed checks in a row.
/// One failed request is usually just noise.
pub const FAILURE_THRESHOLD: u32 = 2;

#[derive(Debug, PartialEq, Eq)]
pub enum Transition {
    None,
    WentDown,
    Recovered,
}

/// Pure state machine: given the current failure streak, whether an incident
/// is open and the latest result, returns the new streak and what happened.
pub fn next_state(streak: u32, incident_open: bool, ok: bool) -> (u32, Transition) {
    if ok {
        let t = if incident_open { Transition::Recovered } else { Transition::None };
        (0, t)
    } else {
        let streak = streak.saturating_add(1);
        let t = if !incident_open && streak >= FAILURE_THRESHOLD { Transition::WentDown } else { Transition::None };
        (streak, t)
    }
}

pub async fn run(state: AppState) {
    let mut next_due: HashMap<i64, Instant> = HashMap::new();
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut last_prune = Instant::now() - Duration::from_secs(3600);

    loop {
        tick.tick().await;

        let monitors = match state.db.list_monitors() {
            Ok(m) => m,
            Err(e) => {
                error!(error = %e, "could not load monitors");
                continue;
            }
        };

        let ids: HashSet<i64> = monitors.iter().map(|m| m.id).collect();
        next_due.retain(|id, _| ids.contains(id));
        state.streaks.lock().unwrap_or_else(|e| e.into_inner()).retain(|id, _| ids.contains(id));

        let now_i = Instant::now();
        for m in monitors.into_iter().filter(|m| !m.paused) {
            if next_due.get(&m.id).is_some_and(|due| *due > now_i) {
                continue;
            }
            if !state.in_flight.lock().unwrap_or_else(|e| e.into_inner()).insert(m.id) {
                continue; // previous check still running
            }
            next_due.insert(m.id, now_i + Duration::from_secs(m.interval_secs.into()));
            let state = state.clone();
            tokio::spawn(async move {
                let result = checker::run(&state.http, &m).await;
                record(&state, &m, result).await;
                state.in_flight.lock().unwrap_or_else(|e| e.into_inner()).remove(&m.id);
            });
        }

        if last_prune.elapsed() >= Duration::from_secs(3600) {
            last_prune = Instant::now();
            let cutoff = now() - state.config.retention_days * 86_400;
            match state.db.prune_checks(cutoff) {
                Ok(0) => {}
                Ok(n) => info!(removed = n, "pruned old checks"),
                Err(e) => warn!(error = %e, "pruning failed"),
            }
        }
    }
}

async fn record(state: &AppState, m: &Monitor, result: CheckResult) {
    let ts = now();
    if let Err(e) = state.db.insert_check(m.id, ts, &result) {
        // The monitor may have been deleted while the check was running.
        warn!(monitor = m.id, error = %e, "could not store check");
        return;
    }

    let open = match state.db.open_incident(m.id) {
        Ok(i) => i,
        Err(e) => {
            error!(monitor = m.id, error = %e, "could not read incidents");
            return;
        }
    };

    let transition = {
        let mut streaks = state.streaks.lock().unwrap_or_else(|e| e.into_inner());
        let streak = streaks.entry(m.id).or_insert(0);
        let (new_streak, t) = next_state(*streak, open.is_some(), result.ok);
        *streak = new_streak;
        t
    };

    let webhook = state.config.discord_webhook.as_deref();
    match transition {
        Transition::None => {}
        Transition::WentDown => {
            let reason = result.error.as_deref().unwrap_or("check failed");
            info!(monitor = %m.name, reason, "monitor is down");
            if let Err(e) = state.db.start_incident(m.id, ts, reason) {
                error!(error = %e, "could not open incident");
            }
            alert::send(&state.http, webhook, Alert::Down { monitor: m, reason }).await;
        }
        Transition::Recovered => {
            let incident = open.expect("recovered implies an open incident");
            info!(monitor = %m.name, "monitor recovered");
            if let Err(e) = state.db.end_incident(incident.id, ts) {
                error!(error = %e, "could not close incident");
            }
            let downtime_secs = ts - incident.started_at;
            alert::send(&state.http, webhook, Alert::Recovered { monitor: m, downtime_secs }).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_failure_is_not_an_outage() {
        assert_eq!(next_state(0, false, false), (1, Transition::None));
    }

    #[test]
    fn repeated_failures_open_an_incident_once() {
        assert_eq!(next_state(1, false, false), (2, Transition::WentDown));
        assert_eq!(next_state(2, true, false), (3, Transition::None));
    }

    #[test]
    fn success_closes_an_open_incident() {
        assert_eq!(next_state(5, true, true), (0, Transition::Recovered));
        assert_eq!(next_state(1, false, true), (0, Transition::None));
    }

    #[test]
    fn restart_during_outage_still_recovers() {
        // After a restart the streak is 0 but the incident is still open in the DB.
        assert_eq!(next_state(0, true, false), (1, Transition::None));
        assert_eq!(next_state(0, true, true), (0, Transition::Recovered));
    }
}
