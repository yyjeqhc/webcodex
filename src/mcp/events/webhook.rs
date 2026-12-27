use super::*;
use hmac::{Hmac, Mac};
use reqwest::{Client, Request, Url};
use std::net::IpAddr;
use subtle::ConstantTimeEq;

pub(super) type Failure = &'static str;

pub(super) fn public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => !matches!(
            ip.octets(),
            [0 | 10 | 127, ..]
                | [100, 64..=127, ..]
                | [169, 254, ..]
                | [172, 16..=31, ..]
                | [192, 0, 0 | 2, _]
                | [192, 88, 99, _]
                | [192, 168, ..]
                | [198, 18 | 19, ..]
                | [198, 51, 100, _]
                | [203, 0, 113, _]
                | [224..=255, ..]
                | [168, 63, 129, 16]
        ),
        // Only global unicast. Exclude special-use, transition and documentation networks.
        IpAddr::V6(ip) => {
            matches!(ip.segments()[0], 0x2000..=0x3fff)
                && !matches!(
                    ip.segments(),
                    [0x2001, 0..=0x1ff | 0xdb8, ..] | [0x2002, ..] | [0x3fff, 0..=0xfff, ..]
                )
        }
    }
}

pub(super) fn callback(raw: &str) -> Result<Url, Failure> {
    if raw.len() > 2048 || raw.chars().any(char::is_control) {
        return Err("invalid_url");
    }
    let url = Url::parse(raw).map_err(|_| "invalid_url")?;
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || !url
            .domain()
            .is_some_and(|h| h.contains('.') && !h.ends_with('.') && !h.ends_with(".localhost"))
    {
        return Err("invalid_url");
    }
    Ok(url)
}

pub(super) async fn connect(url: &Url) -> Result<Client, Failure> {
    let host = url.domain().ok_or("invalid_url")?;
    let mut addresses =
        tokio::net::lookup_host((host, url.port_or_known_default().ok_or("invalid_url")?))
            .await
            .map_err(|_| "dns_failed")?;
    let addr = addresses.next().ok_or("dns_failed")?;
    if !public(addr.ip()) || addresses.any(|a| !public(a.ip())) {
        return Err("invalid_destination");
    }
    // A fresh client pins this connection only. Keep the DNS name for SNI and
    // certificate verification. Never delegate resolution to an environment proxy.
    Client::builder()
        .https_only(true)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .resolve(host, addr)
        .timeout(Duration::from_secs(10))
        .build()
        .map_err(|_| "connection_failed")
}

pub(super) fn signed(
    url: Url,
    sub: &Subscription,
    old: Option<&[u8]>,
    id: &str,
    body: Value,
) -> Request {
    let bytes = body.to_string().into_bytes();
    let ts = Utc::now().timestamp().to_string();
    let sign = |key: &[u8]| {
        let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("HMAC key");
        mac.update(format!("{id}.{ts}.").as_bytes());
        mac.update(&bytes);
        format!("v1,{}", STANDARD.encode(mac.finalize().into_bytes()))
    };
    let mut sig = sign(&sub.secret);
    if let Some(key) = old {
        sig.push(' ');
        sig.push_str(&sign(key));
    }
    let mut req = Request::new(reqwest::Method::POST, url);
    for (name, value) in [
        ("content-type", "application/json"),
        ("webhook-id", id),
        ("webhook-timestamp", &ts),
        ("webhook-signature", &sig),
        ("x-mcp-subscription-id", &sub.id),
    ] {
        let mut header =
            reqwest::header::HeaderValue::from_str(value).expect("server-generated webhook header");
        header.set_sensitive(name == "webhook-signature");
        req.headers_mut().insert(name, header);
    }
    *req.body_mut() = Some(bytes.into());
    req
}

pub(super) async fn verify(s: &Subscription) -> Result<(), Failure> {
    static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(8);
    let _permit = SLOTS.try_acquire().map_err(|_| "busy")?;
    let url = callback(&s.url)?;
    let client = connect(&url).await?;
    verify_using(s, url, client).await
}

pub(super) async fn verify_using(
    s: &Subscription,
    url: Url,
    client: Client,
) -> Result<(), Failure> {
    let challenge = Uuid::new_v4().to_string();
    let request = signed(
        url,
        s,
        None,
        &format!("msg_{}", Uuid::new_v4()),
        json!({"type":"verification","challenge":challenge}),
    );
    let mut response = client
        .execute(request)
        .await
        .map_err(|_| "challenge_failed")?;
    if !response.status().is_success() {
        return Err("challenge_failed");
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| "challenge_failed")? {
        if bytes.len() + chunk.len() > 4096 {
            return Err("challenge_failed");
        }
        bytes.extend_from_slice(&chunk);
    }
    check_echo(&challenge, &bytes)
}

pub(super) fn check_echo(challenge: &str, bytes: &[u8]) -> Result<(), Failure> {
    let body: Value = serde_json::from_slice(bytes).map_err(|_| "challenge_failed")?;
    let echo = body["challenge"].as_str().ok_or("challenge_failed")?;
    if bool::from(echo.as_bytes().ct_eq(challenge.as_bytes())) {
        Ok(())
    } else {
        Err("challenge_failed")
    }
}
