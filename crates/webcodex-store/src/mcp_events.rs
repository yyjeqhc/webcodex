//! Bounded, receipt-local outbox for Job terminal webhooks. Times are UTC microseconds.
use crate::{Database, StoreDomain};
use rusqlite::{params, Connection, OptionalExtension};
use std::sync::atomic::Ordering;

pub(crate) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS wc_event_subscriptions(
 id TEXT PRIMARY KEY, user_id TEXT NOT NULL, client TEXT, credential TEXT NOT NULL,
 job TEXT, project TEXT, pin TEXT, url TEXT NOT NULL, secret BLOB NOT NULL,
 previous BLOB, rotate_until INTEGER, verified INTEGER NOT NULL,
 since INTEGER NOT NULL, expires INTEGER NOT NULL, generation TEXT NOT NULL,
 CHECK ((job IS NULL) != (project IS NULL)));
CREATE INDEX IF NOT EXISTS wc_event_jobs ON wc_event_subscriptions(job);
CREATE INDEX IF NOT EXISTS wc_event_projects ON wc_event_subscriptions(project);
CREATE TABLE IF NOT EXISTS wc_event_deliveries(
 sub TEXT NOT NULL REFERENCES wc_event_subscriptions(id) ON DELETE CASCADE,
 job TEXT NOT NULL, project TEXT, occurred INTEGER NOT NULL, expires INTEGER NOT NULL,
 attempts INTEGER NOT NULL DEFAULT 0, due INTEGER, state TEXT NOT NULL DEFAULT 'pending',
 PRIMARY KEY(sub,job));
CREATE INDEX IF NOT EXISTS wc_event_due ON wc_event_deliveries(due);
CREATE INDEX IF NOT EXISTS wc_event_expiry ON wc_event_deliveries(expires);";

pub struct Subscription {
    pub id: String,
    pub user_id: String,
    pub client: Option<String>,
    pub credential: String,
    pub job: Option<String>,
    pub project: Option<String>,
    pub pin: Option<String>,
    pub url: String,
    pub secret: Vec<u8>,
    pub verified: i64,
    pub expires: i64,
    pub generation: String,
}
pub struct Delivery {
    pub subscription: Subscription,
    pub previous: Option<Vec<u8>>,
    pub job: String,
    pub project: Option<String>,
    pub occurred: i64,
    pub attempt: i64,
}

pub(crate) fn enqueue(
    conn: &Connection,
    job: &str,
    project: Option<&str>,
    us: i64,
    expires: i64,
) -> rusqlite::Result<()> {
    // Never evict a pending attempt to admit a burst. Retain completed identities
    // through the Job retention deadline to absorb duplicate lifecycle evidence.
    let inserted = conn.execute(
        "INSERT INTO wc_event_deliveries(sub,job,project,occurred,expires,due)
 SELECT id,?1,?2,?3,?4,?3 FROM wc_event_subscriptions
 WHERE (job=?1 OR project=?2) AND since < ?3 AND expires > ?3
 LIMIT max(0,8192-(SELECT count(*) FROM wc_event_deliveries))
 ON CONFLICT(sub,job) DO NOTHING",
        params![job, project, us, expires.saturating_mul(1_000_000)],
    )?;
    if inserted == 0
        && conn.query_row("SELECT count(*)>=8192 FROM wc_event_deliveries", [], |r| {
            r.get::<_, bool>(0)
        })?
    {
        tracing::warn!("MCP event outbox capacity reached");
    }
    Ok(())
}

impl Database {
    pub fn enable_events(&self) {
        self.events_enabled.store(true, Ordering::Release);
    }

    pub fn events_enabled(&self) -> bool {
        self.events_enabled.load(Ordering::Acquire)
    }

    pub fn enqueue_terminal_event(
        &self,
        job: &str,
        project: Option<&str>,
        us: i64,
        expires: i64,
    ) -> rusqlite::Result<()> {
        enqueue(
            &self.lock_connection(StoreDomain::JobReceipts),
            job,
            project,
            us,
            expires,
        )
    }

    pub fn event_verified_at(
        &self,
        user: &str,
        client: Option<&str>,
        url: &str,
        now: i64,
    ) -> rusqlite::Result<Option<i64>> {
        self.lock_connection(StoreDomain::JobReceipts).query_row(
            "SELECT max(verified) FROM wc_event_subscriptions
             WHERE user_id=?1 AND client IS ?2 AND url=?3 AND expires>?4",
            params![user, client, url, now],
            |r| r.get(0),
        )
    }

    pub fn subscribe_event(&self, s: &Subscription) -> rusqlite::Result<()> {
        let mut conn = self.lock_connection(StoreDomain::JobReceipts);
        let tx = conn.transaction()?;
        let now = chrono::Utc::now().timestamp_micros();
        tx.execute(
            "DELETE FROM wc_event_subscriptions WHERE expires<=?1",
            [now],
        )?;
        // Refresh preserves the original admission boundary and cannot follow a
        // replaced registration. A generation fences stale workers after rotation.
        let changed = tx.execute(
            "INSERT INTO wc_event_subscriptions(
                 id,user_id,client,credential,job,project,pin,url,secret,verified,since,expires,generation)
             SELECT ?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13
             WHERE ?12>?11 AND (
                 EXISTS(SELECT 1 FROM wc_event_subscriptions WHERE id=?1 AND pin IS ?7)
                 OR ((SELECT count(*) FROM wc_event_subscriptions)<512
                 AND (SELECT count(*) FROM wc_event_subscriptions WHERE user_id=?2)<32))
             ON CONFLICT(id) DO UPDATE SET
                 previous=CASE WHEN secret!=excluded.secret THEN secret ELSE previous END,
                 rotate_until=CASE WHEN secret!=excluded.secret THEN ?11+300000000 ELSE rotate_until END,
                 secret=excluded.secret, verified=excluded.verified, expires=excluded.expires,
                 credential=excluded.credential, generation=excluded.generation
             WHERE pin IS excluded.pin",
            params![
                s.id, s.user_id, s.client, s.credential, s.job, s.project, s.pin, s.url,
                s.secret, s.verified, now, s.expires, s.generation
            ],
        )?;
        if changed != 1 {
            return Err(rusqlite::Error::InvalidQuery);
        }
        tx.commit()
    }

    pub fn unsubscribe_event(
        &self,
        id: &str,
        user: &str,
        generation: Option<&str>,
    ) -> rusqlite::Result<()> {
        self.lock_connection(StoreDomain::JobReceipts).execute(
            "DELETE FROM wc_event_subscriptions
             WHERE id=?1 AND user_id=?2 AND (?3 IS NULL OR generation=?3)",
            params![id, user, generation],
        )?;
        Ok(())
    }

    pub fn prune_events(&self, now: i64) -> rusqlite::Result<()> {
        let conn = self.lock_connection(StoreDomain::JobReceipts);
        conn.execute(
            "DELETE FROM wc_event_subscriptions WHERE expires<=?1",
            [now],
        )?;
        conn.execute("UPDATE wc_event_subscriptions SET previous=NULL,rotate_until=NULL WHERE rotate_until<=?1",[now])?;
        conn.execute("DELETE FROM wc_event_deliveries WHERE expires<=?1", [now])?;
        conn.execute(
            "UPDATE wc_event_deliveries SET due=NULL,state='failed' WHERE attempts>=5 AND due<=?1",
            [now],
        )?;
        Ok(())
    }

    // Reserve before I/O. A crash consumes one attempt and the lease expires automatically.
    pub fn claim_event(&self, now: i64) -> rusqlite::Result<Option<Delivery>> {
        let mut conn = self.lock_connection(StoreDomain::JobReceipts);
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let delivery = tx
            .query_row(
                "SELECT s.id,s.user_id,s.client,s.credential,s.job,s.project,s.pin,s.url,
                    s.secret,s.verified,s.expires,s.generation,
                    CASE WHEN s.rotate_until>?1 THEN s.previous END,
                    d.job,d.project,d.occurred,d.attempts
             FROM wc_event_deliveries d JOIN wc_event_subscriptions s ON s.id=d.sub
             WHERE d.due<=?1 AND d.attempts<5 AND d.expires>?1 AND s.expires>?1
             ORDER BY d.due LIMIT 1",
                [now],
                |r| {
                    Ok(Delivery {
                        subscription: Subscription {
                            id: r.get(0)?,
                            user_id: r.get(1)?,
                            client: r.get(2)?,
                            credential: r.get(3)?,
                            job: r.get(4)?,
                            project: r.get(5)?,
                            pin: r.get(6)?,
                            url: r.get(7)?,
                            secret: r.get(8)?,
                            verified: r.get(9)?,
                            expires: r.get(10)?,
                            generation: r.get(11)?,
                        },
                        previous: r.get(12)?,
                        job: r.get(13)?,
                        project: r.get(14)?,
                        occurred: r.get(15)?,
                        attempt: r.get::<_, i64>(16)? + 1,
                    })
                },
            )
            .optional()?;
        if let Some(d) = &delivery {
            tx.execute(
                "UPDATE wc_event_deliveries SET attempts=attempts+1,due=?3 WHERE sub=?1 AND job=?2",
                params![d.subscription.id, d.job, now + 30_000_000],
            )?;
        }
        tx.commit()?;
        Ok(delivery)
    }

    pub fn event_current(&self, d: &Delivery, now: i64) -> rusqlite::Result<bool> {
        self.lock_connection(StoreDomain::JobReceipts).query_row(
            "SELECT EXISTS(SELECT 1 FROM wc_event_subscriptions s
             JOIN wc_event_deliveries d ON d.sub=s.id
             WHERE s.id=?1 AND s.generation=?2 AND d.job=?3 AND d.attempts=?4
             AND d.due>?5 AND d.expires>?5 AND s.expires>?5)",
            params![
                d.subscription.id,
                d.subscription.generation,
                d.job,
                d.attempt,
                now
            ],
            |r| r.get(0),
        )
    }

    pub fn finish_event(
        &self,
        d: &Delivery,
        accepted: bool,
        retry: bool,
        now: i64,
    ) -> rusqlite::Result<()> {
        let due = if retry {
            [2_i64, 8, 32, 128]
                .get((d.attempt - 1) as usize)
                .map(|seconds| now + seconds * 1_000_000)
        } else {
            None
        };
        let state = if accepted {
            "accepted"
        } else if due.is_some() {
            "pending"
        } else {
            "failed"
        };
        self.lock_connection(StoreDomain::JobReceipts).execute(
            "UPDATE wc_event_deliveries SET due=?4,state=?5
             WHERE sub=?1 AND job=?2 AND attempts=?3 AND occurred=?6",
            params![d.subscription.id, d.job, d.attempt, due, state, d.occurred],
        )?;
        Ok(())
    }
}
