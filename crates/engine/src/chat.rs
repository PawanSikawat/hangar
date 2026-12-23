//! The connections that let a draft be decided from a chat (#43). Both are
//! outbound only: Hangar still listens on loopback and needs no public
//! address.
//!
//! - [`ChatHttp`]: the Telegram Bot API and Slack Web API calls, as `curl`
//!   run by Hangar with every hardening alerts have (public address pinned,
//!   `https`, no redirects, the token in a private file never in arguments,
//!   only the two hosts below). [`DirectChat`] is the loopback stand-in used by
//!   tests and the demo, which refuses any address that is not loopback.
//! - [`Dialer`]: Slack's Socket Mode WebSocket. The address Slack hands out is
//!   accepted only as `wss://` on a `slack.com` host, resolved by Hangar,
//!   required to be public and connected by pinned address, then spoken to
//!   over TLS (rustls, the public web roots).

use std::future::Future;
use std::net::IpAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::http::Uri;

use crate::alerts::{CurlJob, CurlSender};
use crate::kremote::Resolver;

/// The only hosts chat calls go to.
pub const TELEGRAM_HOST: &str = "api.telegram.org";
pub const SLACK_HOST: &str = "slack.com";

/// One POST of a JSON body.
#[derive(Debug, Clone, PartialEq)]
pub struct ChatCall {
    pub url: String,
    /// An `Authorization: Bearer` token (Slack); Telegram's is in the URL.
    pub bearer: Option<String>,
    pub body: String,
    /// How long it may take at most, in seconds (a long poll is longer).
    pub max_time: u64,
}

/// What came back.
#[derive(Debug, Clone, PartialEq)]
pub struct ChatReply {
    pub status: u16,
    pub body: String,
}

type Answer<'a> = Pin<Box<dyn Future<Output = Result<ChatReply, String>> + Send + 'a>>;

/// What makes chat API calls: `curl` in Hangar, a loopback client in tests.
pub trait ChatHttp: Send + Sync + std::fmt::Debug {
    fn post(&self, call: ChatCall) -> Answer<'_>;
}

/// Hangar's own `curl`, to Telegram's and Slack's hosts only.
#[derive(Debug)]
pub struct CurlChat(pub CurlSender);

/// A URL's host when it is `https://<host>/…` on one of the two chat hosts.
fn chat_host(url: &str) -> Result<String, String> {
    let host = hangar_core::kindex::public_url(url)?;
    if host == TELEGRAM_HOST || host == SLACK_HOST { Ok(host) } else { Err(format!("{host} is not a chat service Hangar calls")) }
}

impl ChatHttp for CurlChat {
    fn post(&self, c: ChatCall) -> Answer<'_> {
        Box::pin(async move {
            let host = chat_host(&c.url)?;
            let job = CurlJob {
                host,
                url: c.url,
                body: c.body,
                header: c.bearer.map(|t| format!("Authorization: Bearer {t}")),
                max_time: c.max_time,
                keep_body: true,
            };
            let (status, body) = self.0.run(job).await?;
            Ok(ChatReply { status, body })
        })
    }
}

/// Plain HTTP to a loopback address, for tests and the demo's stand-ins of
/// Telegram and Slack. Anything that is not `127.0.0.1` or `localhost` is
/// refused, so it can never reach a real service.
#[derive(Debug, Default)]
pub struct DirectChat;

/// `(host:port, path)` of an `http://` URL on loopback.
fn loopback_target(url: &str) -> Result<(String, String), String> {
    let uri: Uri = url.parse().map_err(|_| "not a URL".to_string())?;
    let host = uri.host().unwrap_or_default();
    if uri.scheme_str() != Some("http") || !(host == "127.0.0.1" || host == "localhost") {
        return Err("the stand-in speaks plain http to loopback only".into());
    }
    let port = uri.port_u16().unwrap_or(80);
    let path = uri.path_and_query().map_or("/", |p| p.as_str());
    Ok((format!("{host}:{port}"), path.to_string()))
}

impl ChatHttp for DirectChat {
    fn post(&self, c: ChatCall) -> Answer<'_> {
        Box::pin(async move {
            let (addr, path) = loopback_target(&c.url)?;
            let work = async {
                let mut s = TcpStream::connect(&addr).await.map_err(|e| e.to_string())?;
                let auth = c.bearer.as_ref().map(|t| format!("Authorization: Bearer {t}\r\n")).unwrap_or_default();
                let req = format!(
                    "POST {path} HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\n{auth}Content-Length: {}\r\nConnection: close\r\n\r\n{}",
                    c.body.len(),
                    c.body
                );
                s.write_all(req.as_bytes()).await.map_err(|e| e.to_string())?;
                let mut raw = Vec::new();
                s.take(1 << 20).read_to_end(&mut raw).await.map_err(|e| e.to_string())?;
                let text = String::from_utf8_lossy(&raw).to_string();
                let (head, body) = text.split_once("\r\n\r\n").ok_or("no answer")?;
                let status = head.split_whitespace().nth(1).and_then(|s| s.parse::<u16>().ok()).ok_or("no status")?;
                Ok(ChatReply { status, body: body.to_string() })
            };
            tokio::time::timeout(Duration::from_secs(c.max_time.max(1)), work).await.map_err(|_| "nothing answered in time".to_string())?
        })
    }
}

/// The demo's Telegram and Slack: nothing leaves the machine. Every call is
/// recorded as a line of `chat-calls.jsonl` in its folder (the method and the
/// body; never the URL or the token), and button presses are read from
/// `chat-updates.json` there, the way Telegram's `getUpdates` would hand them
/// over, and a reply the same way (a `message` update). A recorded call carries the id the stand-in gave its message (`id`),
/// which a reply names. `hangar test` uses it, so the walkthrough can press a button and answer a message.
#[derive(Debug)]
pub struct RecordingChat {
    dir: std::path::PathBuf,
    next: std::sync::atomic::AtomicI64,
}

impl RecordingChat {
    pub fn in_dir(dir: &std::path::Path) -> RecordingChat {
        RecordingChat { dir: dir.to_path_buf(), next: std::sync::atomic::AtomicI64::new(1) }
    }

    fn record(&self, method: &str, body: &str, id: i64) {
        use std::io::Write;
        let line =
            serde_json::json!({ "method": method, "id": id, "body": serde_json::from_str::<serde_json::Value>(body).unwrap_or_default() });
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(self.dir.join("chat-calls.jsonl")) {
            let _ = writeln!(f, "{line}");
        }
    }
}

impl ChatHttp for RecordingChat {
    fn post(&self, c: ChatCall) -> Answer<'_> {
        Box::pin(async move {
            let method = c.url.rsplit('/').next().unwrap_or_default().split('?').next().unwrap_or_default().to_string();
            let n = self.next.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let answer = match method.as_str() {
                "getUpdates" => {
                    let file = self.dir.join("chat-updates.json");
                    match std::fs::read_to_string(&file) {
                        Ok(text) => {
                            let _ = std::fs::remove_file(&file);
                            serde_json::json!({ "ok": true, "result": serde_json::from_str::<serde_json::Value>(&text).unwrap_or_default() })
                        }
                        Err(_) => {
                            tokio::time::sleep(Duration::from_millis(200)).await;
                            serde_json::json!({ "ok": true, "result": [] })
                        }
                    }
                }
                "sendMessage" => serde_json::json!({ "ok": true, "result": { "message_id": n } }),
                "chat.postMessage" => serde_json::json!({ "ok": true, "ts": format!("1700000000.{n:06}") }),
                "apps.connections.open" => serde_json::json!({ "ok": false, "error": "not_available_in_the_demo" }),
                _ => serde_json::json!({ "ok": true }),
            };
            if method != "getUpdates" {
                self.record(&method, &c.body, n);
            }
            Ok(ChatReply { status: 200, body: answer.to_string() })
        })
    }
}

/// Something a WebSocket can run over (a TLS stream, or a plain one in tests).
pub trait Duplex: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Duplex for T {}

/// Slack's Socket Mode connection.
pub type Socket = WebSocketStream<Box<dyn Duplex>>;

/// Opens the Socket Mode WebSocket: to Slack over TLS, or (tests) to a
/// stand-in on loopback.
#[derive(Clone)]
pub struct Dialer {
    pub resolve: Resolver,
    /// Speak plain `ws://` to loopback only, instead of `wss://` to Slack.
    pub local: bool,
}

impl std::fmt::Debug for Dialer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Dialer").field("local", &self.local).finish()
    }
}

/// Slack's Socket Mode hosts are `wss-<name>.slack.com`; a workspace's own
/// subdomain (`team.slack.com`, which a member can influence) is not one.
fn is_socket_host(host: &str) -> bool {
    host.strip_suffix(".slack.com")
        .and_then(|label| label.strip_prefix("wss-"))
        .is_some_and(|rest| !rest.is_empty() && rest.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'))
}

/// How long dialling may take.
const DIAL_SECS: u64 = 15;

impl Dialer {
    pub async fn dial(&self, url: &str) -> Result<Socket, String> {
        let uri: Uri = url.parse().map_err(|_| "Slack gave an address that is not a URL".to_string())?;
        let host = uri.host().unwrap_or_default().to_string();
        let work = async {
            let stream: Box<dyn Duplex> = if self.local {
                if uri.scheme_str() != Some("ws") || !(host == "127.0.0.1" || host == "localhost") {
                    return Err("the stand-in speaks plain ws to loopback only".to_string());
                }
                let tcp = TcpStream::connect(format!("{host}:{}", uri.port_u16().unwrap_or(80))).await.map_err(|e| e.to_string())?;
                Box::new(tcp)
            } else {
                if uri.scheme_str() != Some("wss") || uri.port_u16().is_some_and(|p| p != 443) {
                    return Err("Slack's socket address must be wss:// on port 443".into());
                }
                if !is_socket_host(&host) {
                    return Err(format!("{host} is not one of Slack's socket hosts"));
                }
                let name = host.clone();
                let resolve = self.resolve.clone();
                let addrs: Vec<IpAddr> = tokio::task::spawn_blocking(move || (resolve.0)(&name))
                    .await
                    .map_err(|_| "the host could not be resolved".to_string())?
                    .map_err(|_| "the host does not resolve".to_string())?;
                if addrs.is_empty() || addrs.iter().any(|a| !hangar_core::kindex::public_ip(*a)) {
                    return Err("the host does not resolve to a public address".into());
                }
                let tcp = TcpStream::connect((addrs[0], 443)).await.map_err(|e| e.to_string())?;
                let tls = tls_connector()?;
                let server = rustls::pki_types::ServerName::try_from(host.clone()).map_err(|_| "not a host name".to_string())?;
                Box::new(tls.connect(server, tcp).await.map_err(|e| e.to_string())?)
            };
            let (ws, _) = tokio_tungstenite::client_async(url, stream).await.map_err(|e| e.to_string())?;
            Ok(ws)
        };
        tokio::time::timeout(Duration::from_secs(DIAL_SECS), work).await.map_err(|_| "the connection took too long".to_string())?
    }
}

/// TLS with the public web roots and the `ring` provider. rustls marks that
/// provider deprecated for lacking post-quantum key exchange, which only
/// matters for what Slack's socket carries after a handshake it already
/// protects with classical keys; the alternative, aws-lc, adds a C build.
#[allow(deprecated, reason = "the ring provider has no post-quantum key exchange; Slack's classical TLS is what is spoken")]
fn tls_connector() -> Result<tokio_rustls::TlsConnector, String> {
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let config = rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(tokio_rustls::TlsConnector::from(Arc::new(config)))
}

/// Everything the chat connections need, injectable.
#[derive(Clone)]
pub struct ChatKit {
    pub http: Arc<dyn ChatHttp>,
    /// `https://api.telegram.org` and `https://slack.com` (tests point these at stand-ins).
    pub telegram: String,
    pub slack: String,
    pub dialer: Dialer,
    /// Telegram's long-poll wait, in seconds.
    pub poll_secs: u64,
    /// Waits between reconnects: the first, and the most.
    pub backoff_first: Duration,
    pub backoff_max: Duration,
    /// A connection that stayed up this long counts as working: the wait is back to the first.
    pub stable_after: Duration,
}

impl std::fmt::Debug for ChatKit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ChatKit").field("telegram", &self.telegram).field("slack", &self.slack).finish_non_exhaustive()
    }
}

impl ChatKit {
    /// The real services, through `curl`.
    pub fn real(sender: CurlSender, resolve: Resolver) -> ChatKit {
        ChatKit {
            http: Arc::new(CurlChat(sender)),
            telegram: format!("https://{TELEGRAM_HOST}"),
            slack: format!("https://{SLACK_HOST}"),
            dialer: Dialer { resolve, local: false },
            poll_secs: 25,
            backoff_first: Duration::from_secs(2),
            backoff_max: Duration::from_secs(300),
            stable_after: Duration::from_secs(60),
        }
    }

    /// The demo's: calls are recorded in `dir` and nothing leaves the machine ([`RecordingChat`]).
    pub fn recording(dir: &std::path::Path, resolve: Resolver) -> ChatKit {
        ChatKit {
            http: Arc::new(RecordingChat::in_dir(dir)),
            telegram: "https://api.telegram.org".into(),
            slack: "https://slack.com".into(),
            dialer: Dialer { resolve, local: true },
            poll_secs: 1,
            backoff_first: Duration::from_secs(2),
            backoff_max: Duration::from_secs(30),
            stable_after: Duration::from_secs(60),
        }
    }

    /// Stand-ins on loopback at `telegram` and `slack` (`http://127.0.0.1:port`):
    /// nothing can reach a real service.
    pub fn local(telegram: &str, slack: &str, resolve: Resolver) -> ChatKit {
        ChatKit {
            http: Arc::new(DirectChat),
            telegram: telegram.trim_end_matches('/').to_string(),
            slack: slack.trim_end_matches('/').to_string(),
            dialer: Dialer { resolve, local: true },
            poll_secs: 1,
            backoff_first: Duration::from_millis(20),
            backoff_max: Duration::from_millis(200),
            stable_after: Duration::from_millis(300),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_two_chat_hosts_are_called() {
        assert_eq!(chat_host("https://api.telegram.org/bot1:x/getUpdates"), Ok(TELEGRAM_HOST.to_string()));
        assert_eq!(chat_host("https://slack.com/api/chat.update"), Ok(SLACK_HOST.to_string()));
        for bad in ["https://evil.example/x", "http://slack.com/x", "https://slack.com.evil.example/x", "https://127.0.0.1/x"] {
            assert!(chat_host(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_stand_in_reaches_loopback_only() {
        assert_eq!(loopback_target("http://127.0.0.1:9/a?b=1"), Ok(("127.0.0.1:9".to_string(), "/a?b=1".to_string())));
        assert_eq!(loopback_target("http://localhost/x"), Ok(("localhost:80".to_string(), "/x".to_string())));
        for bad in ["https://127.0.0.1/x", "http://example.org/x", "http://10.0.0.1/x", "nonsense"] {
            assert!(loopback_target(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn only_wss_hosts_are_slacks_socket() {
        for good in ["wss-primary.slack.com", "wss-backup.slack.com", "wss-primary-2.slack.com"] {
            assert!(is_socket_host(good), "{good}");
        }
        for bad in [
            "team.slack.com",
            "slack.com",
            "wss-.slack.com",
            "wss-a.b.slack.com",
            "wss-primary.slack.com.evil.example",
            "wss-a_b.slack.com",
        ] {
            assert!(!is_socket_host(bad), "{bad}");
        }
    }

    #[tokio::test]
    async fn the_demo_chat_records_calls_and_hands_over_presses_from_a_file() {
        let dir = tempfile::tempdir().expect("dir");
        let chat = RecordingChat::in_dir(dir.path());
        let call = |m: &str, body: &str| ChatCall {
            url: format!("https://api.telegram.org/bot1:x/{m}"),
            bearer: None,
            body: body.into(),
            max_time: 5,
        };
        let sent = chat.post(call("sendMessage", "{\"text\":\"hi\"}")).await.expect("sent");
        assert!(sent.body.contains("message_id"));
        assert!(chat.post(call("chat.postMessage", "{}")).await.expect("slack").body.contains("\"ts\""));
        assert!(chat.post(call("apps.connections.open", "{}")).await.expect("open").body.contains("not_available_in_the_demo"));
        assert!(chat.post(call("editMessageText", "{}")).await.expect("edit").body.contains("true"));
        // No press waiting: an empty answer; one written to the file: handed over once.
        assert_eq!(chat.post(call("getUpdates", "{}")).await.expect("poll").body, "{\"ok\":true,\"result\":[]}");
        std::fs::write(dir.path().join("chat-updates.json"), "[{\"update_id\":1}]").expect("press");
        assert!(chat.post(call("getUpdates", "{}")).await.expect("poll").body.contains("update_id"));
        assert!(!dir.path().join("chat-updates.json").exists());
        let log = std::fs::read_to_string(dir.path().join("chat-calls.jsonl")).expect("log");
        assert_eq!(log.lines().count(), 4, "getUpdates is not logged");
        assert!(log.contains("\"method\":\"sendMessage\"") && !log.contains("bot1:x"), "never the token");
        assert!(ChatKit::recording(dir.path(), Resolver(Arc::new(|_: &str| Ok(vec![])))).dialer.local);
        assert!(tls_connector().is_ok());
        let kit = ChatKit::recording(dir.path(), Resolver(Arc::new(|_: &str| Ok(vec![]))));
        assert!(format!("{kit:?} {:?} {:?}", kit.dialer, kit.dialer.resolve).contains("local: true"));
    }

    #[tokio::test]
    async fn a_dialer_refuses_what_is_not_slack_before_connecting() {
        let public = Resolver(Arc::new(|_: &str| Ok(vec!["1.1.1.1".parse().expect("ip")])));
        let private = Resolver(Arc::new(|_: &str| Ok(vec!["10.0.0.5".parse().expect("ip")])));
        let real = Dialer { resolve: public.clone(), local: false };
        for bad in [
            "ws://wss-primary.slack.com/link",
            "wss://evil.example/link",
            "wss://slack.com.evil.example/link",
            "wss://myteam.slack.com/link",
            "wss://slack.com/link",
            "wss://wss-.evil.slack.com/link",
            "wss://wss-Primary.slack.com/link",
            "wss://wss-primary.slack.com:8443/link",
            "not a url",
        ] {
            assert!(real.dial(bad).await.is_err(), "{bad}");
        }
        let hidden = Dialer { resolve: private, local: false };
        assert!(hidden.dial("wss://wss-primary.slack.com/link").await.is_err_and(|e| e.contains("public address")));
        let local = Dialer { resolve: public, local: true };
        assert!(local.dial("wss://127.0.0.1/x").await.is_err());
        assert!(local.dial("ws://example.org/x").await.is_err());
    }
}
