//! The native JCode /ws gateway speaks a different protocol from the Cloud SDK.
//! A ticket stays in memory and can only reconnect to its original HTTPS origin.
use futures::{SinkExt, StreamExt, channel::mpsc};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use tokio::time::timeout;
use tokio_tungstenite::{
    Connector, WebSocketStream, connect_async_tls_with_config,
    tungstenite::{Message, client::IntoClientRequest},
};
use url::Url;

type Result<T> = std::result::Result<T, &'static str>;
const WAIT: Duration = Duration::from_secs(20);
const LOST: &str = "Connection lost. Check history before sending again.";

// Intentionally no Debug or serialization for device tokens.
#[derive(Clone)]
pub struct Ticket {
    base: Url,
    token: String,
}

pub enum Event {
    Paired(Ticket),
    History(String, String),
    Delta(String),
    Tool(String),
    Complete,
    Failed(&'static str),
}

pub struct Link {
    pub send: tokio::sync::mpsc::Sender<String>,
    pub events: mpsc::Receiver<Event>,
}

fn base_url(raw: &str) -> Result<Url> {
    let raw = raw.trim();
    let mut url = Url::parse(raw).map_err(|_| "Enter a full HTTPS gateway URL.")?;
    if url.scheme() != "https" || url.host().is_none() || !url.username().is_empty()
        || url.password().is_some() || url.query().is_some() || url.fragment().is_some()
        || raw.contains('\\') || raw.chars().any(char::is_control)
    {
        return Err("Use HTTPS without credentials, a query or a fragment.");
    }
    if !url.path().ends_with('/') {
        url.path_segments_mut().map_err(|_| "Invalid gateway path.")?.push("");
    }
    Ok(url)
}

fn pair(base: Url, code: String) -> Result<Ticket> {
    let agent = ureq::Agent::new_with_config(ureq::Agent::config_builder()
        .max_redirects(0)
        .timeout_global(Some(WAIT))
        .build());
    let health = base.join("health").map_err(|_| "Invalid gateway URL.")?;
    let info: Value = agent.get(health.as_str()).call()
        .map_err(|_| "Cannot reach /health. Check the URL, TLS and network.")?
        .body_mut().read_json().map_err(|_| "Expected JCode health JSON.")?;
    if info["status"] != "ok" || info["gateway"] != true {
        return Err("This endpoint did not report an enabled JCode gateway.");
    }
    let endpoint = base.join("pair").map_err(|_| "Invalid gateway URL.")?;
    let mut response = agent.post(endpoint.as_str()).send_json(json!({
        "device_id": uuid::Uuid::new_v4().to_string(),
        "device_name": "JCode Android",
        "code": code
    })).map_err(|_| "Pairing failed. Check the code and gateway.")?;
    if response.status().as_u16() != 200 { return Err("Pairing refused by gateway."); }
    let data: Value = response.body_mut().read_json().map_err(|_| "Invalid pairing response.")?;
    let token = data["token"].as_str().filter(|s| !s.is_empty() && s.len() <= 1024)
        .ok_or("Missing gateway token.")?.to_owned();
    Ok(Ticket { base, token })
}

fn subscribe(session: &str, dir: &str) -> Value {
    let mut req = json!({"type":"subscribe", "id":1});
    if !session.is_empty() {
        req["target_session_id"] = json!(session);
    } else {
        req["working_dir"] = json!(dir);
    }
    req
}

fn history(event: &Value, wanted: &str) -> Result<(String, String)> {
    let id = event["session_id"].as_str().filter(|id| !id.is_empty()).ok_or("Missing session ID.")?;
    if !wanted.is_empty() && id != wanted {
        return Err("Server returned another session. Sending disabled.");
    }
    let rows = event["messages"].as_array().ok_or("Missing history.")?;
    let mut output = String::new();
    for row in rows.iter().skip(rows.len().saturating_sub(40)) {
        let speaker = match row["role"].as_str() {
            Some("user") => "You", Some("assistant") => "JCode", _ => continue,
        };
        if let Some(text) = row["content"].as_str().filter(|s| !s.is_empty()) {
            output.push_str(&format!("{speaker}\n{text}\n\n"));
        }
    }
    Ok((id.to_owned(), output))
}

async fn dial(ticket: Ticket, session: String, dir: String, tx: &mut mpsc::Sender<Event>,
              outgoing: tokio::sync::mpsc::Receiver<String>) -> Result<()> {
    let mut url = ticket.base.join("ws").map_err(|_| "Invalid WebSocket URL.")?;
    url.set_scheme("wss").map_err(|_| "Secure WebSocket required.")?;
    let mut request = url.as_str().into_client_request().map_err(|_| "Invalid WebSocket URL.")?;
    let mut bearer = tokio_tungstenite::tungstenite::http::HeaderValue::from_str(
        &format!("Bearer {}", ticket.token)).map_err(|_| "Invalid token.")?;
    bearer.set_sensitive(true);
    request.headers_mut().insert("Authorization", bearer);
    let roots = rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let config = rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions().map_err(|_| "TLS configuration failed.")?
        .with_root_certificates(roots).with_no_client_auth();
    let connect = connect_async_tls_with_config(request, None, true, Some(Connector::Rustls(Arc::new(config))));
    let (ws, _) = timeout(WAIT, connect).await.map_err(|_| "Gateway timed out.")?
        .map_err(|_| "Could not open /ws. Check TLS, device access and ingress upgrades.")?;
    exchange(ws, session, dir, tx, outgoing).await
}

async fn exchange<S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin>(
    mut ws: WebSocketStream<S>, wanted: String, dir: String, tx: &mut mpsc::Sender<Event>,
    mut outgoing: tokio::sync::mpsc::Receiver<String>,
) -> Result<()> {
    ws.send(Message::Text(subscribe(&wanted, &dir).to_string())).await.map_err(|_| LOST)?;
    let mut subscribed = false;
    let mut ready = false;
    let mut active = None;
    let mut next = 3u64;
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        tokio::select! {
            _ = tokio::time::sleep_until(deadline), if !ready => return Err("Session did not open in time."),
            prompt = outgoing.recv() => {
                let Some(text) = prompt else { return Ok(()) };
                if !ready || active.is_some() { return Err("Session not ready. Check history."); }
                let req = json!({"type":"message", "id":next, "content":text});
                ws.send(Message::Text(req.to_string())).await.map_err(|_| LOST)?;
                active = Some(next);
                next += 1;
            }
            frame = ws.next() => {
                let text = match frame {
                    Some(Ok(Message::Text(s))) => s,
                    Some(Ok(Message::Ping(_))) => { ws.flush().await.map_err(|_| LOST)?; continue; }
                    Some(Ok(Message::Pong(_))) => continue,
                    _ => return Err(LOST),
                };
                let event: Value = serde_json::from_str(&text).map_err(|_| "Invalid gateway frame.")?;
                let id = event["id"].as_u64();
                let update = match event["type"].as_str().unwrap_or("") {
                    "error" => return Err("Gateway rejected the request. Check session and server logs."),
                    "session" if !wanted.is_empty() && event["session_id"] != wanted.as_str() =>
                        return Err("Gateway changed session. Sending disabled."),
                    "done" if !subscribed && id == Some(1) => {
                        subscribed = true;
                        ws.send(Message::Text(json!({"type":"get_history","id":2}).to_string()))
                            .await.map_err(|_| LOST)?;
                        continue;
                    }
                    "history" if subscribed && !ready && id == Some(2) => {
                        let (sid, messages) = history(&event, &wanted)?;
                        ready = true;
                        Event::History(sid, messages)
                    }
                    "text_delta" if ready => Event::Delta(event["text"].as_str().unwrap_or("").to_owned()),
                    "tool_start" if ready => Event::Tool(event["name"].as_str().unwrap_or("tool").to_owned()),
                    "done" if active.is_some() && id == active => {
                        active = None;
                        Event::Complete
                    }
                    _ => continue,
                };
                tx.send(update).await.map_err(|_| LOST)?;
            }
        }
    }
}

/// Only an explicit UI action starts the worker. Dropping Link closes the command channel.
pub fn open(url: &str, code: String, previous: Option<Ticket>, session: String, dir: String) -> Result<Link> {
    let base = base_url(url)?;
    if session.is_empty() && !dir.starts_with('/') {
        return Err("Enter a session ID or an absolute server working directory.");
    }
    if previous.as_ref().is_some_and(|ticket| ticket.base != base) {
        return Err("Disconnect before changing the server.");
    }
    if previous.is_none() && code.is_empty() { return Err("Enter a pairing code from jcode pair."); }
    let (mut tx, events) = mpsc::channel(64);
    let (send, outgoing) = tokio::sync::mpsc::channel(1);
    std::thread::Builder::new().name("jcode-direct".into()).spawn(move || {
        let run = || -> Result<()> {
            let ticket = match previous { Some(t) => t, None => pair(base, code)? };
            if outgoing.is_closed() { return Ok(()); }
            let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()
                .map_err(|_| "Cannot start networking.")?;
            runtime.block_on(async {
                tx.send(Event::Paired(ticket.clone())).await.map_err(|_| LOST)?;
                dial(ticket, session, dir, &mut tx, outgoing).await
            })
        };
        if let Err(reason) = run() {
            let _ = futures::executor::block_on(tx.send(Event::Failed(reason)));
        }
    }).map_err(|_| "Unable to start the connection worker.")?;
    Ok(Link { send, events })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ingress_preserves_prefix_and_rejects_untrusted_url_forms() {
        let url = base_url("https://host.example:9443/team/jcode").unwrap();
        assert_eq!(url.join("pair").unwrap().as_str(), "https://host.example:9443/team/jcode/pair");
        for invalid in ["http://host", "wss://host", "https://user:pw@host", "https://host?q=t", "https://host/#test"] {
            assert!(base_url(invalid).is_err());
        }
    }

    #[test]
    fn no_silent_switch_or_takeover() {
        let req = subscribe("existing", "/work");
        assert_eq!(req["target_session_id"], "existing");
        assert!(req.get("working_dir").is_none() && req.get("allow_session_takeover").is_none());
        assert_eq!(subscribe("", "/work")["working_dir"], "/work");
        let h = json!({"session_id":"wrong","messages":[]});
        assert!(history(&h, "existing").is_err());
    }

    #[tokio::test]
    async fn subscribes_reads_history_and_streams_only_after_explicit_send() {
        use tokio_tungstenite::tungstenite::protocol::Role;
        let (client, server) = tokio::io::duplex(8192);
        let client = WebSocketStream::from_raw_socket(client, Role::Client, None).await;
        let mut peer = WebSocketStream::from_raw_socket(server, Role::Server, None).await;
        let (mut tx, mut rx) = mpsc::channel(8);
        let (send, commands) = tokio::sync::mpsc::channel(1);
        let handle = tokio::spawn(async move {
            exchange(client, "known".into(), String::new(), &mut tx, commands).await
        });
        timeout(Duration::from_secs(5), async {
            let first = peer.next().await.unwrap().unwrap();
            let req: Value = serde_json::from_str(first.to_text().unwrap()).unwrap();
            assert_eq!(req, subscribe("known", ""));
            peer.send(Message::Text(json!({"type":"done","id":1}).to_string())).await.unwrap();
            let next = peer.next().await.unwrap().unwrap();
            assert!(next.to_text().unwrap().contains("get_history"));
            peer.send(Message::Text(json!({"type":"history","id":2,"session_id":"known","messages":[
                {"role":"assistant","content":"previous"}]}).to_string())).await.unwrap();
            assert!(matches!(rx.next().await, Some(Event::History(id, text)) if id=="known" && text.contains("previous")));
            send.send("hello".into()).await.unwrap();
            let req = peer.next().await.unwrap().unwrap();
            let req: Value = serde_json::from_str(req.to_text().unwrap()).unwrap();
            assert_eq!(req, json!({"id":3,"type":"message","content":"hello"}));
            for ev in [json!({"type":"done","id":2}), json!({"type":"text_delta","text":"ok"}), json!({"type":"done","id":3})] {
                peer.send(Message::Text(ev.to_string())).await.unwrap();
            }
            assert!(matches!(rx.next().await, Some(Event::Delta(t)) if t=="ok"));
            assert!(matches!(rx.next().await, Some(Event::Complete)));
            drop(send);
            handle.await.unwrap().unwrap();
        }).await.unwrap();
    }
}
