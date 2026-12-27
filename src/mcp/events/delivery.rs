use super::*;
use crate::config::OAuth2Config;
use std::sync::Weak;

pub(crate) fn start(runtime: Weak<ToolRuntime>, oauth: OAuth2Config) {
    tokio::spawn(async move {
        let mut prune_at = 0;
        while let Some(rt) = runtime.upgrade() {
            let Some(db) = rt.job_terminal_db.as_ref() else {
                break;
            };
            let ts = now();
            if ts >= prune_at {
                if db.prune_events(ts).is_err() {
                    tracing::warn!("MCP event cleanup failed")
                }
                prune_at = ts + 60_000_000;
            }
            match db.claim_event(ts) {
                Ok(Some(d)) => {
                    let outcome =
                        tokio::time::timeout(Duration::from_secs(12), send(&rt, db, &d, &oauth))
                            .await
                            .unwrap_or(Outcome::Retry);
                    if finish(db, &d, outcome).is_err() {
                        tracing::warn!("MCP event acknowledgment persistence failed")
                    }
                }
                result => {
                    if result.is_err() {
                        tracing::warn!("MCP event claim failed")
                    }
                    drop(rt);
                    tokio::time::sleep(Duration::from_millis(300)).await;
                }
            }
        }
    });
}

pub(super) enum Outcome {
    Accepted,
    Retry,
    Stop,
    Gone,
}
pub(super) fn classify(code: u16) -> Outcome {
    match code {
        200..=299 => Outcome::Accepted,
        410 => Outcome::Gone,
        408 | 425 | 429 | 500..=599 => Outcome::Retry,
        _ => Outcome::Stop,
    }
}
pub(super) fn finish(db: &Database, d: &Delivery, outcome: Outcome) -> anyhow::Result<()> {
    let s = &d.subscription;
    if matches!(outcome, Outcome::Gone) {
        db.unsubscribe_event(&s.id, &s.user_id, Some(&s.generation))?;
    } else {
        db.finish_event(
            d,
            matches!(outcome, Outcome::Accepted),
            matches!(outcome, Outcome::Retry),
            now(),
        )?;
    }
    Ok(())
}

pub(super) async fn authorized_event(
    rt: &ToolRuntime,
    db: &Database,
    d: &Delivery,
    oauth: &OAuth2Config,
) -> Result<reqwest::Request, Outcome> {
    let s = &d.subscription;
    let (auth, _) = authority(db, s, Some(oauth)).ok_or(Outcome::Gone)?;
    if s.project.is_some() {
        let pin = scope_pin(rt, &auth, s).await.ok_or(Outcome::Retry)?;
        if s.project != d.project || Some(pin) != s.pin {
            return Err(Outcome::Gone);
        }
    }
    let access = crate::runner_http::runner_access_from_auth(Some(&auth));
    let snapshot = rt
        .runner_registry
        .job_terminal_registration_snapshot_for_auth(access.as_ref(), &d.job)
        .await
        .map_err(|_| Outcome::Retry)?;
    let event = snapshot.terminal_event.ok_or(Outcome::Retry)?;
    if event.project_id != d.project
        || s.job.as_ref().is_some_and(|id| {
            id != &d.job
                || s.pin
                    != Some(job_pin(
                        &event.client_id,
                        event.owner_at_admission.as_deref(),
                    ))
        })
        || event.observed_us.is_some_and(|us| us != d.occurred)
        || event.expires_at <= Utc::now().timestamp()
    {
        return Err(Outcome::Stop);
    }
    if !db.event_current(d, now()).unwrap_or(false) {
        return Err(Outcome::Retry);
    }
    let id = format!("evt_{}", digest(json!([NAME, s.id, d.job])));
    let body = json!({
        "eventId": id, "name": NAME, "timestamp": timestamp(d.occurred), "cursor": null,
        "data": {"job_id": d.job, "project_id": d.project, "terminal_status": event.status}
    });
    Ok(webhook::signed(
        webhook::callback(&s.url).map_err(|_| Outcome::Stop)?,
        s,
        d.previous.as_deref(),
        &id,
        body,
    ))
}
async fn send(rt: &ToolRuntime, db: &Database, d: &Delivery, oauth: &OAuth2Config) -> Outcome {
    let Ok(url) = webhook::callback(&d.subscription.url) else {
        return Outcome::Stop;
    };
    let client = match webhook::connect(&url).await {
        Ok(c) => c,
        Err("invalid_destination") => return Outcome::Stop,
        Err(_) => return Outcome::Retry,
    };
    // Recheck after DNS, immediately before transmitting application data.
    let request = match authorized_event(rt, db, d, oauth).await {
        Ok(r) => r,
        Err(o) => return o,
    };
    match client.execute(request).await {
        Ok(r) => classify(r.status().as_u16()),
        Err(_) => Outcome::Retry,
    }
}
