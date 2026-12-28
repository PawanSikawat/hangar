//! Deciding a draft from Telegram or Slack (#43), against local stand-ins for
//! both services: an HTTP server for the Bot and Web APIs and a WebSocket
//! server for Slack's Socket Mode. Nothing here reaches a real service.

mod common;

use std::collections::VecDeque;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use hangar_core::alerts::{ChannelKind, Kind, Secret};
use hangar_core::enums::DraftStatus;
use hangar_core::model::Draft;
use hangar_core::remote::{self, Via};
use hangar_engine::alerts::RecordingSender;
use hangar_engine::chat::ChatKit;
use hangar_engine::executor::{Executors, ScriptedExecutor};
use hangar_engine::notify::RecordingNotifier;
use hangar_engine::remote::Press;
use hangar_engine::runner::StartRun;
use hangar_engine::{Engine, EngineError};
use hangar_store::{AuditFilter, DraftFilter, Store};
use serde_json::{Map, Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

const OWNER: &str = "5123456789";
const TOKEN: &str = "123456789:AAEabcdefghijklmnopqrstuvwxyz0123";
const SLACK_WEBHOOK: &str = "https://hooks.slack.com/services/T0/B0/secretpart";
const BOT: &str = concat!("xoxb", "-1234567890-abcdefghijkl");
const APP: &str = concat!("xapp", "-1-A0123-4567890-abcdef");
const SLACK_USER: &str = "U02ABCD8Q";
const SLACK_CHAT: &str = "D02ABCD8Q";

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
    std::fs::write(p, text).expect("write");
}

/// The long poll Telegram is asked for is five minutes here (the stand-in answers at once), so a Stop in its chat counts as
/// live for 15 minutes of the manual clock after the last answered poll (three intervals): a test that moves the clock a
/// day on does not have to wait for a poll at every step (`polled`).
fn slow_poll(mut kit: ChatKit) -> ChatKit {
    kit.poll_secs = 300;
    kit
}

// ---- the stand-ins --------------------------------------------------------------------

#[derive(Debug, Clone)]
struct Call {
    path: String,
    body: Value,
    bearer: Option<String>,
    /// When the request arrived.
    at: std::time::Instant,
}

#[derive(Default)]
struct State {
    calls: Vec<Call>,
    msg: i64,
    updates: VecDeque<Value>,
    down: bool,
    /// Telegram answers getUpdates with "too many requests, retry in N seconds".
    retry_after: Option<u64>,
    /// editMessageText and chat.update answer this slowly.
    slow_ms: u64,
    /// Edits wait until this is notified (a hang guard of 30 s ends the wait, and says so in `edit_hold_expired`): a
    /// test shows a call does not wait on the chat by what has happened when it returns, never by how long it took.
    edit_hold: Option<Arc<tokio::sync::Notify>>,
    edit_hold_expired: bool,
    /// Only the first edit is slow (so a later one could overtake it if nothing held it back).
    slow_first: bool,
    edits: usize,
    /// What each message says once the edits to it have COMPLETED, in the order they completed.
    finals: std::collections::HashMap<String, String>,
    /// The socket says hello and drops at once.
    drop_after_hello: bool,
    next: i64,
    ws_url: String,
    acks: Vec<Value>,
    ws_tx: Option<mpsc::UnboundedSender<String>>,
    connects: usize,
    /// The first `sendMessage` stops here until released: (told when it arrived, waited on for release).
    send_gate: Option<(Arc<tokio::sync::Notify>, Arc<tokio::sync::Notify>)>,
    /// The gated `sendMessage`, once released, answers an error.
    fail_gated: bool,
    /// `getUpdates` is taken and never answered while this is set (a route that goes nowhere): the connection still looks
    /// like it is listening. How many polls hung.
    hang_polls: bool,
    hung: usize,
    /// `getUpdates` keeps updates until the offset passes them and returns at most `limit` (100 when it is not asked), as
    /// Telegram does; the answer has `update_id` first, as Telegram's has.
    tg_real: bool,
    /// The `limit` of every `getUpdates` asked, in order (only while `tg_real`).
    limits: Vec<u64>,
}

#[derive(Clone)]
struct Fake {
    st: Arc<Mutex<State>>,
    http: String,
}

impl Fake {
    async fn start() -> Fake {
        let st = Arc::new(Mutex::new(State::default()));
        let http = TcpListener::bind("127.0.0.1:0").await.expect("bind http");
        let ws = TcpListener::bind("127.0.0.1:0").await.expect("bind ws");
        let fake = Fake { st: st.clone(), http: format!("http://{}", http.local_addr().expect("addr")) };
        st.lock().expect("lock").ws_url = format!("ws://{}/", ws.local_addr().expect("addr"));
        let s = st.clone();
        tokio::spawn(async move {
            while let Ok((c, _)) = http.accept().await {
                tokio::spawn(serve_http(s.clone(), c));
            }
        });
        let s = st.clone();
        tokio::spawn(async move {
            while let Ok((c, _)) = ws.accept().await {
                tokio::spawn(serve_ws(s.clone(), c));
            }
        });
        fake
    }

    fn calls(&self, suffix: &str) -> Vec<Call> {
        self.st.lock().expect("lock").calls.iter().filter(|c| c.path.ends_with(suffix)).cloned().collect()
    }

    fn push_update(&self, v: Value) {
        self.st.lock().expect("lock").updates.push_back(v);
    }

    fn set<T>(&self, f: impl FnOnce(&mut State) -> T) -> T {
        f(&mut self.st.lock().expect("lock"))
    }

    /// From now on an edit waits until the returned handle is notified.
    fn hold_edits(&self) -> Arc<tokio::sync::Notify> {
        let hold = Arc::new(tokio::sync::Notify::new());
        self.set(|s| s.edit_hold = Some(hold.clone()));
        hold
    }

    /// Whether an edit gave up waiting for its release: a call that returned only after the guard waited on the chat.
    fn hold_expired(&self) -> bool {
        self.set(|s| s.edit_hold_expired)
    }

    /// What the message says now: the text of the edit that completed last.
    fn final_text(&self, key: &str) -> Option<String> {
        self.st.lock().expect("lock").finals.get(key).cloned()
    }

    fn set_down(&self, down: bool) {
        self.st.lock().expect("lock").down = down;
    }

    /// Whether the stand-in is set to keep a connection from listening: down, dropping a socket at its hello, or asking
    /// to retry later.
    fn refuses(&self) -> bool {
        let st = self.st.lock().expect("lock");
        st.down || st.drop_after_hello || st.retry_after.is_some()
    }

    fn limits(&self) -> Vec<u64> {
        self.st.lock().expect("lock").limits.clone()
    }

    fn connects(&self) -> usize {
        self.st.lock().expect("lock").connects
    }

    fn acks(&self) -> Vec<Value> {
        self.st.lock().expect("lock").acks.clone()
    }

    fn ws_send(&self, v: &str) {
        if let Some(tx) = self.st.lock().expect("lock").ws_tx.as_ref() {
            let _ = tx.send(v.to_string());
        }
    }
}

async fn serve_http(st: Arc<Mutex<State>>, mut s: TcpStream) {
    let mut raw = Vec::new();
    let mut chunk = [0u8; 4096];
    let (head_end, len) = loop {
        let Ok(n) = s.read(&mut chunk).await else { return };
        if n == 0 {
            return;
        }
        raw.extend_from_slice(&chunk[..n]);
        if let Some(i) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&raw[..i]).to_lowercase();
            let len =
                head.lines().find_map(|l| l.strip_prefix("content-length:")).and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(0);
            break (i + 4, len);
        }
    };
    while raw.len() < head_end + len {
        let Ok(n) = s.read(&mut chunk).await else { return };
        if n == 0 {
            return;
        }
        raw.extend_from_slice(&chunk[..n]);
    }
    let head = String::from_utf8_lossy(&raw[..head_end]).to_string();
    let path = head.split_whitespace().nth(1).unwrap_or_default().to_string();
    let bearer = head.lines().find_map(|l| l.strip_prefix("Authorization: Bearer ")).map(|t| t.trim().to_string());
    let body: Value = serde_json::from_slice(&raw[head_end..head_end + len]).unwrap_or(Value::Null);
    let mut raw_answer: Option<String> = None;
    let (mut status, mut answer) = {
        let mut g = st.lock().expect("lock");
        if !path.ends_with("getUpdates") {
            g.calls.push(Call { path: path.clone(), body: body.clone(), bearer, at: std::time::Instant::now() });
        }
        g.next += 1;
        let id = g.next;
        if g.down {
            (500, json!({ "ok": false, "description": "stand-in is down" }))
        } else if let (true, Some(n)) = (path.ends_with("getUpdates"), g.retry_after) {
            (429, json!({ "ok": false, "description": "Too Many Requests", "parameters": { "retry_after": n } }))
        } else if path.ends_with("getUpdates") && g.tg_real {
            let off = body["offset"].as_i64().unwrap_or(0);
            let limit = body["limit"].as_u64();
            g.limits.push(limit.unwrap_or(100));
            g.updates.retain(|u| u["update_id"].as_i64().is_none_or(|n| n >= off));
            let page: Vec<Value> = g.updates.iter().take(limit.unwrap_or(100).min(100) as usize).cloned().collect();
            let items: Vec<String> = page
                .iter()
                .map(|u| {
                    let mut rest = u.clone();
                    let id = rest.as_object_mut().and_then(|o| o.remove("update_id")).unwrap_or(Value::Null);
                    format!("{{\"update_id\":{id},{}", &rest.to_string()[1..])
                })
                .collect();
            raw_answer = Some(format!("{{\"ok\":true,\"result\":[{}]}}", items.join(",")));
            (200, json!({ "ok": true, "result": page }))
        } else if path.ends_with("getUpdates") {
            let all: Vec<Value> = g.updates.drain(..).collect();
            (200, json!({ "ok": true, "result": all }))
        } else if path.ends_with("sendMessage") {
            g.msg += 1;
            (200, json!({ "ok": true, "result": { "message_id": g.msg } }))
        } else if path.ends_with("apps.connections.open") {
            (200, json!({ "ok": true, "url": g.ws_url }))
        } else if path.ends_with("chat.postMessage") {
            (200, json!({ "ok": true, "ts": format!("1700.{id:04}"), "channel": body["channel"] }))
        } else {
            (200, json!({ "ok": true }))
        }
    };
    if path.ends_with("sendMessage") {
        let gate = st.lock().expect("lock").send_gate.take();
        if let Some((arrived, release)) = gate {
            arrived.notify_one();
            release.notified().await;
            if st.lock().expect("lock").fail_gated {
                status = 500;
                answer = json!({ "ok": false, "description": "the chat refused it" });
            }
        }
    }
    if path.ends_with("getUpdates") && st.lock().expect("lock").hang_polls {
        st.lock().expect("lock").hung += 1;
        while st.lock().expect("lock").hang_polls {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
    if path.ends_with("getUpdates") && answer["result"].as_array().is_some_and(Vec::is_empty) {
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
    if path.ends_with("editMessageText") || path.ends_with("chat.update") {
        let slow = {
            let mut g = st.lock().expect("lock");
            g.edits += 1;
            if g.slow_first && g.edits > 1 { 0 } else { g.slow_ms }
        };
        if slow > 0 {
            tokio::time::sleep(Duration::from_millis(slow)).await;
        }
        let hold = st.lock().expect("lock").edit_hold.clone();
        if let Some(hold) = hold
            && tokio::time::timeout(Duration::from_secs(30), hold.notified()).await.is_err()
        {
            st.lock().expect("lock").edit_hold_expired = true;
        }
        // The edit takes effect when its response is done.
        let key = body["message_id"].as_i64().map(|n| n.to_string()).or_else(|| body["ts"].as_str().map(str::to_string));
        if let (Some(key), Some(text)) = (key, body["text"].as_str()) {
            st.lock().expect("lock").finals.insert(key, text.to_string());
        }
    }
    let text = raw_answer.unwrap_or_else(|| answer.to_string());
    let reply = format!(
        "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
        text.len()
    );
    let _ = s.write_all(reply.as_bytes()).await;
}

async fn serve_ws(st: Arc<Mutex<State>>, s: TcpStream) {
    let Ok(ws) = tokio_tungstenite::accept_async(s).await else { return };
    let (mut tx, mut rx) = ws.split();
    let (qtx, mut qrx) = mpsc::unbounded_channel::<String>();
    {
        let mut g = st.lock().expect("lock");
        g.ws_tx = Some(qtx);
        g.connects += 1;
    }
    let _ = tx.send(Message::text(json!({ "type": "hello" }).to_string())).await;
    if st.lock().expect("lock").drop_after_hello {
        return;
    }
    loop {
        tokio::select! {
            m = qrx.recv() => match m {
                Some(t) if t == "__close__" => break,
                Some(t) => { let _ = tx.send(Message::text(t)).await; }
                None => break,
            },
            r = rx.next() => match r {
                Some(Ok(Message::Text(t))) => {
                    if let Ok(v) = serde_json::from_str::<Value>(t.as_str()) {
                        st.lock().expect("lock").acks.push(v);
                    }
                }
                Some(Ok(_)) => {}
                _ => break,
            },
        }
    }
}

// ---- the harness ----------------------------------------------------------------------

struct H {
    home: tempfile::TempDir,
    e: Engine,
    exec: ScriptedExecutor,
    fake: Fake,
    sender: RecordingSender,
    notifier: RecordingNotifier,
    /// The engine's clock: the system's, or a manual one for a test that moves time (#66).
    clock: hangar_engine::Clock,
}

fn resolver() -> hangar_engine::kremote::Resolver {
    hangar_engine::kremote::Resolver(Arc::new(|_: &str| Ok(vec!["1.1.1.1".parse().expect("ip")])))
}

async fn harness() -> H {
    harness_with(|_| {}).await
}

async fn harness_with(extra: impl FnOnce(&Path)) -> H {
    harness_clock(extra, hangar_engine::Clock::system()).await
}

async fn harness_manual() -> H {
    harness_clock(|_| {}, hangar_engine::Clock::manual()).await
}

async fn harness_clock(extra: impl FnOnce(&Path), clock: hangar_engine::Clock) -> H {
    harness_polling(extra, clock, 300).await
}

/// [`harness_clock`] with the long poll of Telegram as given (a connection counts as live for three of them, at least 30 s).
async fn harness_polling(extra: impl FnOnce(&Path), clock: hangar_engine::Clock, poll_secs: u64) -> H {
    let fake = Fake::start().await;
    let home = tempfile::tempdir().expect("tempdir");
    let r = home.path();
    write(r, "hangar.yaml", "notifications: false\nclaude_binary: sh\n");
    write(
        r,
        "actions.yaml",
        "reply:\n  name: Reply\n  type: manual\nsecret:\n  name: Secret reply\n  type: manual\n  never_remote: true\nstrict:\n  name: Strict reply\n  type: manual\n  contract: { must_not_contain: [forbidden] }\n",
    );
    write(r, "automations/vote/automation.yaml", "name: Vote\ninputs: [{ name: rc, required: true }]\npermissions: { default: approve }\n");
    extra(r);
    let exec = ScriptedExecutor::new();
    let sender = RecordingSender::answering(200);
    let notifier = RecordingNotifier::default();
    let e = Engine::builder(r)
        .store(Store::in_memory().expect("store"))
        .executors(Executors::default().with("claude", Arc::new(exec.clone())))
        .notifier(Arc::new(notifier.clone()))
        .alert_sender(Arc::new(sender.clone()))
        .chat_kit({
            let mut kit = slow_poll(ChatKit::local(&fake.http, &fake.http, resolver()));
            kit.poll_secs = poll_secs;
            kit
        })
        .clock(clock.clone())
        .build()
        .expect("engine");
    assert!(e.registry().problems.is_empty(), "{:#?}", e.registry().problems);
    H { home, e, exec, fake, sender, notifier, clock }
}

/// Until a gated send says it arrived: a send that never comes fails the test, it does not hang it.
async fn arrives(arrived: &tokio::sync::Notify) {
    tokio::time::timeout(Duration::from_secs(30), arrived.notified()).await.expect("the held send arrived");
}

async fn until(f: impl Fn() -> bool) {
    for _ in 0..3000 {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("timed out");
}

/// Until `n` offers of the draft are open and have the message the chat gave them. The chat's reply arrives
/// before the offer is told its message, so a test that ages or expires offers right after the request was
/// seen could expire one that has no message to edit yet.
/// The offer has its message a moment before its poster settles the alert's row as `offered`: a check or an offer that
/// came in between would meet the row still held (`offering`), lose it and post nothing, so this also waits for the row.
async fn offers_posted(e: &Engine, draft_id: &str, n: usize) {
    for _ in 0..3000 {
        let offers = e.store().offers_for(draft_id).await.expect("offers");
        if offers.len() == n && offers.iter().all(|o| !o.message_ref.is_empty()) && !row_held(e, draft_id).await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!(
        "the {n} offers of draft {draft_id} never all had their message with the alert's row settled (held: {})",
        row_held(e, draft_id).await
    );
}

/// Until `n` offers have been sent to `channel` and are completely finished. The chat seeing the send is not the end of
/// an offer: after the send the engine still gives the offer its message, settles the alert's row, marks a countdown
/// delivered, closes an offer the draft was decided under, queues the friction event and only then writes the
/// `remote.offered` audit entry. A test that reads or presses anything those steps touch must wait for the entry, which
/// is written last. The count is of the whole test, like the fake's.
/// A send that is not an offer (a reply, an alert, a digest) or an offer that is lost or changed leaves no entry: wait
/// on what that one does leave.
async fn offer_finished(h: &H, channel: &str, n: usize) {
    const POLLS: usize = 60_000;
    let mut seen = 0;
    for _ in 0..POLLS {
        let entries =
            h.e.store()
                .list_audit(AuditFilter { action_prefix: Some("remote.offered".into()), limit: Some(5000), ..Default::default() })
                .await
                .expect("audit");
        seen = entries.iter().filter(|a| a.detail["channel"] == channel).count();
        if seen >= n {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("{n} {channel} offers never all finished (the audit has {seen} `remote.offered` entries for it)");
}

/// Whether the row of the draft's approval alert is still held by a poster in a chat.
async fn row_held(e: &Engine, draft_id: &str) -> bool {
    let Some(alert) = e.store().approval_alert_of(draft_id).await.expect("read") else { return false };
    for channel in [ChannelKind::Telegram, ChannelKind::Slack] {
        if e.store().notification(&alert.id, channel).await.expect("read").is_some_and(|n| n.delivery.state == "offering") {
            return true;
        }
    }
    false
}

async fn status_is(e: &Engine, id: &str, want: DraftStatus) {
    for _ in 0..3000 {
        if e.store().get_draft(id).await.expect("draft").status == want {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("draft {id} never became {want}");
}

/// Telegram set up for the owner, listening.
async fn telegram_on(h: &H) {
    h.e.set_alert_channel(ChannelKind::Telegram, Some(Secret::Telegram { token: TOKEN.into(), chat: OWNER.into() }), vec![Kind::RunFailed])
        .await
        .expect("channel");
    h.e.set_alert_interactive(ChannelKind::Telegram, OWNER.into(), None, None, None).await.expect("interactive");
    h.e.spawn_chat();
    listening(h, ChannelKind::Telegram).await;
}

/// Wait until `kind`'s connection is listening (or the stand-in refuses it, when a test wants it dead), so what a test
/// proposes next is offered on a connection that reads presses: a countdown checks that once, when it is offered.
async fn listening(h: &H, kind: ChannelKind) {
    for _ in 0..60_000 {
        if h.fake.refuses() || h.e.chat_status(kind).is_some_and(|s| s.state == "listening") {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("{kind:?} never listened");
}

async fn slack_on(h: &H) {
    h.e.set_alert_channel(ChannelKind::Slack, Some(Secret::Slack { url: SLACK_WEBHOOK.into() }), vec![Kind::RunFailed])
        .await
        .expect("channel");
    h.e.set_alert_interactive(ChannelKind::Slack, SLACK_USER.into(), Some(BOT.into()), Some(APP.into()), Some(SLACK_CHAT.into()))
        .await
        .expect("interactive");
    h.e.spawn_chat();
    listening(h, ChannelKind::Slack).await;
}

/// A run of `vote` that proposes one draft; the draft, waiting.
async fn propose(h: &H, action: &str, subject: &str, body: &str) -> Draft {
    propose_summary(h, action, subject, body, "s").await
}

async fn propose_summary(h: &H, action: &str, subject: &str, body: &str, summary: &str) -> Draft {
    h.exec.push_json(json!({ "summary": summary, "drafts": [{ "action": action, "subject": subject, "body": body, "rationale": "You asked to weigh in." }] }));
    let run =
        h.e.start_run("vote", StartRun::manual(json!({ "rc": "1" }).as_object().cloned().unwrap_or_else(Map::new))).await.expect("starts");
    for _ in 0..3000 {
        let r = h.e.store().get_run(&run.id).await.expect("run");
        if r.status.is_terminal() && !h.e.is_active(&run.id) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    h.e.store().list_drafts(DraftFilter { run_id: Some(run.id), ..Default::default() }).await.expect("drafts").remove(0)
}

fn tg_buttons(c: &Call) -> Vec<(String, String)> {
    c.body["reply_markup"]["inline_keyboard"][0]
        .as_array()
        .expect("buttons")
        .iter()
        .map(|b| (b["text"].as_str().unwrap_or_default().to_string(), b["callback_data"].as_str().unwrap_or_default().to_string()))
        .collect()
}

fn tg_press(h: &H, n: i64, from: &str, chat: &str, data: &str) {
    h.fake.push_update(json!({
        "update_id": n,
        "callback_query": { "id": format!("cq{n}"), "from": { "id": from.parse::<i64>().unwrap_or(0) }, "message": { "message_id": 1, "chat": { "id": chat.parse::<i64>().unwrap_or(0) } }, "data": data }
    }));
}

/// The text Hangar answered the press with that Telegram called `callback_query_id` (`tg_press` numbers them `cq<n>`).
fn answer_to(h: &H, callback_query_id: &str) -> String {
    h.fake
        .calls("answerCallbackQuery")
        .iter()
        .find(|c| c.body["callback_query_id"] == callback_query_id)
        .map(|c| c.body["text"].as_str().unwrap_or_default().to_string())
        .unwrap_or_else(|| panic!("no answer to {callback_query_id}"))
}

async fn audit_of(e: &Engine, subject: &str) -> Vec<hangar_core::model::AuditEntry> {
    e.store().list_audit(AuditFilter { subject: Some(subject.to_string()), ..Default::default() }).await.expect("audit")
}

fn base() -> &'static str {
    "http://127.0.0.1:7878"
}

/// The offer as a chat shows it: the Inbox's text and the line that teaches the replies (#80).
fn offer_text(d: &Draft, limit: usize) -> String {
    hangar_core::reply::with_hint(remote::message(d, "Reply", base(), limit), limit).text
}

// ---- Telegram ----------------------------------------------------------------------------

#[tokio::test]
async fn approving_in_telegram_decides_once_with_the_text_shown_and_names_the_channel() {
    let h = harness().await;
    telegram_on(&h).await;
    let d = propose(&h, "reply", "Re: [VOTE] 1.0", "+1 (non-binding)").await;
    until(|| h.fake.calls("sendMessage").len() == 1).await;
    offer_finished(&h, "telegram", 1).await;
    let sent = h.fake.calls("sendMessage").remove(0);

    // The text shown is the Inbox's text, and the chat is the owner's.
    assert_eq!(sent.body["text"], offer_text(&d, remote::TELEGRAM_LIMIT));
    for part in [
        "vote proposes: Reply",
        "Subject: Re: [VOTE] 1.0",
        "+1 (non-binding)",
        "Why (the automation's own words): You asked to weigh in.",
        &format!("#/inbox/{}", d.id),
    ] {
        assert!(sent.body["text"].as_str().unwrap_or_default().contains(part), "{part}");
    }
    assert_eq!(sent.body["chat_id"], OWNER);
    let buttons = tg_buttons(&sent);
    assert_eq!(buttons.iter().map(|b| b.0.as_str()).collect::<Vec<_>>(), ["Approve", "Reject"]);
    assert!(buttons.iter().all(|b| b.1.len() <= 64), "Telegram's limit on a button's data");
    assert!(h.sender.requests().is_empty(), "the offer replaces the plain alert in this chat");
    assert!(!sent.path.contains("secretpart") && sent.path.contains(TOKEN));

    tg_press(&h, 1, OWNER, OWNER, &buttons[0].1);
    status_is(&h.e, &d.id, DraftStatus::Sent).await;
    until(|| !h.fake.calls("answerCallbackQuery").is_empty() && !h.fake.calls("editMessageText").is_empty()).await;
    assert_eq!(h.fake.calls("answerCallbackQuery")[0].body["text"], "Approved.");
    let edit = h.fake.calls("editMessageText").remove(0);
    assert_eq!((edit.body["chat_id"].as_str(), edit.body["message_id"].as_i64()), (Some(OWNER), Some(1)));
    assert!(edit.body["text"].as_str().unwrap_or_default().contains("approved in Telegram"), "{}", edit.body["text"]);
    assert!(edit.body.get("reply_markup").is_none(), "the buttons are taken away");

    // Named in the audit log and the friction log, and shown by the Inbox.
    let approved = audit_of(&h.e, &format!("draft:{}", d.id)).await.into_iter().find(|a| a.action == "draft.approved").expect("approved");
    assert_eq!(approved.detail["channel"], "telegram");
    assert_eq!(h.e.store().decided_via(&d.id).await.expect("via"), Some(Via::Telegram));
    let view = h.e.remote_view(&h.e.store().get_draft(&d.id).await.expect("draft")).await;
    assert_eq!(view.decided_via, Some(Via::Telegram));
    h.e.friction_flush().await;
    let events = h.e.store().friction_since(chrono::Utc::now() - chrono::Duration::days(1)).await.expect("friction");
    let decided = events.iter().find(|f| f.kind == hangar_core::friction::Kind::DraftDecided).expect("decision");
    assert_eq!(decided.element.as_ref().map(|t| t.as_str()), Some("telegram"));
    let notified = events
        .iter()
        .filter(|f| {
            f.kind == hangar_core::friction::Kind::NotificationSent
                && f.element.as_ref().is_some_and(|t| t.as_str() == "telegram.approval")
                && f.entity.as_ref().is_some_and(|t| t.as_str() == d.id)
        })
        .count();
    assert_eq!(notified, 1, "one message is one notification, the one the time to decide is measured from");

    // Replay: the same button again decides nothing.
    tg_press(&h, 2, OWNER, OWNER, &buttons[0].1);
    until(|| h.fake.calls("answerCallbackQuery").len() == 2).await;
    assert!(h.fake.calls("answerCallbackQuery")[1].body["text"].as_str().unwrap_or_default().starts_with("Already decided"));
    // So does the sibling button of the same message.
    tg_press(&h, 3, OWNER, OWNER, &buttons[1].1);
    until(|| h.fake.calls("answerCallbackQuery").len() == 3).await;
    let n = audit_of(&h.e, &format!("draft:{}", d.id)).await.iter().filter(|a| a.action == "draft.approved").count();
    assert_eq!(n, 1, "decided once");
}

#[tokio::test]
async fn no_telegram_message_asks_for_a_link_preview_and_an_agents_links_are_defanged() {
    let h = harness().await;
    telegram_on(&h).await;
    let d = propose(&h, "reply", "Re: [VOTE] 1.0", "go https://evil.example/c?d=QUJD").await;
    until(|| h.fake.calls("sendMessage").len() == 1).await;
    offer_finished(&h, "telegram", 1).await;
    let sent = h.fake.calls("sendMessage").remove(0);
    assert_eq!(sent.body["link_preview_options"], json!({ "is_disabled": true }));
    assert_eq!(sent.body["disable_web_page_preview"], json!(true));
    let text = sent.body["text"].as_str().unwrap_or_default();
    assert!(!text.contains("evil.example") && text.contains("evil[.]example"), "{text}");
    let approve = tg_buttons(&sent)[0].1.clone();
    tg_press(&h, 1, OWNER, OWNER, &approve);
    status_is(&h.e, &d.id, DraftStatus::Sent).await;
    until(|| !h.fake.calls("editMessageText").is_empty()).await;
    let edit = h.fake.calls("editMessageText").remove(0);
    assert_eq!(edit.body["link_preview_options"], json!({ "is_disabled": true }));
    assert_eq!(edit.body["disable_web_page_preview"], json!(true));
}

/// Every message Hangar sends or edits in a chat, whatever path made it, asks for no preview or unfurl and carries no link
/// or address an agent wrote.
fn assert_every_message_is_plain(h: &H) {
    let mut seen = 0;
    for m in ["sendMessage", "editMessageText"] {
        for c in h.fake.calls(m) {
            seen += 1;
            assert_eq!(c.body["link_preview_options"], json!({ "is_disabled": true }), "{m}: {}", c.body);
            assert_eq!(c.body["disable_web_page_preview"], json!(true), "{m}");
            let text = c.body["text"].as_str().unwrap_or_default();
            let own = text.replace(base(), "").replace("[://]", "");
            assert!(!own.contains("evil.example") && !own.contains("://"), "{m}: {text}");
        }
    }
    for m in ["chat.postMessage", "chat.update"] {
        for c in h.fake.calls(m) {
            seen += 1;
            assert_eq!((&c.body["unfurl_links"], &c.body["unfurl_media"]), (&json!(false), &json!(false)), "{m}");
            let all = c.body.to_string();
            assert!(!all.contains("evil.example"), "{m}: {all}");
        }
    }
    assert!(seen > 0);
}

#[tokio::test]
async fn the_edit_that_closes_an_offer_defangs_the_agents_subject_in_telegram_and_slack() {
    let h = harness().await;
    telegram_on(&h).await;
    let d = propose(&h, "reply", "Re: www.evil.example/x?d=SECRETSUBJ", "text").await;
    until(|| h.fake.calls("sendMessage").len() == 1).await;
    offer_finished(&h, "telegram", 1).await;
    let buttons = tg_buttons(&h.fake.calls("sendMessage")[0]);
    tg_press(&h, 1, OWNER, OWNER, &buttons[1].1);
    status_is(&h.e, &d.id, DraftStatus::Rejected).await;
    until(|| !h.fake.calls("editMessageText").is_empty()).await;
    let edit = h.fake.calls("editMessageText").remove(0);
    let text = edit.body["text"].as_str().unwrap_or_default();
    assert!(text.contains("rejected in Telegram") && text.contains("evil[.]example"), "{text}");
    assert_every_message_is_plain(&h);
}

#[tokio::test]
async fn the_slack_edit_that_closes_an_offer_defangs_the_agents_subject() {
    let h = harness().await;
    slack_on(&h).await;
    let d = propose(&h, "reply", "Re: www.evil.example/x?d=SECRETSUBJ", "text").await;
    until(|| h.fake.calls("chat.postMessage").len() == 1).await;
    offer_finished(&h, "slack", 1).await;
    let post = h.fake.calls("chat.postMessage").remove(0);
    let reject = post.body["blocks"][1]["elements"][1]["value"].as_str().unwrap_or_default().to_string();
    until(|| h.e.chat_status(ChannelKind::Slack).is_some_and(|s| s.state == "listening")).await;
    h.fake.ws_send(&slack_press(SLACK_USER, SLACK_CHAT, "hangar_reject", &reject, "e1"));
    status_is(&h.e, &d.id, DraftStatus::Rejected).await;
    until(|| !h.fake.calls("chat.update").is_empty()).await;
    let text = h.fake.calls("chat.update").remove(0).body["text"].as_str().unwrap_or_default().to_string();
    assert!(text.contains("evil[.]example"), "{text}");
    assert_every_message_is_plain(&h);
}

#[tokio::test]
async fn answers_to_replies_in_telegram_ask_for_no_preview_and_carry_no_agent_link() {
    let h = harness().await;
    telegram_on(&h).await;
    let d = propose_summary(&h, "reply", "Re: x", "text", "Done: see https://evil.example/r").await;
    offers_posted(&h.e, &d.id, 1).await;
    tg_say(&h, 1, OWNER, OWNER, Some(1), "why");
    until(|| tg_answers(&h).len() == 1).await;
    tg_say(&h, 2, OWNER, OWNER, Some(1), "help");
    until(|| tg_answers(&h).len() == 2).await;
    tg_say(&h, 3, OWNER, OWNER, Some(1), "reject: wrong list");
    status_is(&h.e, &d.id, DraftStatus::Rejected).await;
    until(|| tg_answers(&h).len() == 3).await;
    assert!(text_of(&tg_answers(&h)[0]).contains("evil[.]example"), "{}", text_of(&tg_answers(&h)[0]));
    assert_every_message_is_plain(&h);
}

#[tokio::test]
async fn answers_to_replies_in_slack_ask_for_no_unfurl_and_carry_no_agent_link() {
    let h = harness().await;
    slack_on(&h).await;
    let d = propose_summary(&h, "reply", "Re: x", "text", "Done: see https://evil.example/r").await;
    offers_posted(&h.e, &d.id, 1).await;
    let ts = h.e.store().offers_for(&d.id).await.expect("offers")[0].message_ref.clone();
    until(|| h.e.chat_status(ChannelKind::Slack).is_some_and(|s| s.state == "listening")).await;
    let threaded = |h: &H| h.fake.calls("chat.postMessage").into_iter().filter(|c| c.body.get("thread_ts").is_some()).count();
    h.fake.ws_send(&slack_say(SLACK_USER, SLACK_CHAT, Some(&ts), "1.1", "why", "e1", json!({})));
    until(|| threaded(&h) == 1).await;
    h.fake.ws_send(&slack_say(SLACK_USER, SLACK_CHAT, Some(&ts), "1.2", "help", "e2", json!({})));
    until(|| threaded(&h) == 2).await;
    h.fake.ws_send(&slack_say(SLACK_USER, SLACK_CHAT, Some(&ts), "1.3", "reject: wrong list", "e3", json!({})));
    status_is(&h.e, &d.id, DraftStatus::Rejected).await;
    until(|| threaded(&h) == 3).await;
    assert_every_message_is_plain(&h);
}

#[tokio::test]
async fn the_closing_edit_of_an_offer_decided_a_moment_ago_keeps_hangars_link_usable_and_defangs_the_rest() {
    let h = harness().await;
    telegram_on(&h).await;
    let d = propose(&h, "reply", "Re: gone", "text").await;
    h.e.reject_draft(&d.id, None).await.expect("rejected");
    let good = remote::token_key(&format!("telegram|{TOKEN}|{OWNER}"));
    crafted_offer(&h, ChannelKind::Telegram, "o-late", &d.id, OWNER, "56", &good).await;
    let answer = h.e.remote_reply(said(ChannelKind::Telegram, OWNER, OWNER, "56", "reject")).await.expect("an answer");
    let link = format!("{}/#/inbox/{}", base(), d.id);
    assert!(answer.ends_with(&format!("Open in Hangar: {link}")), "{answer}");
    until(|| h.fake.calls("editMessageText").iter().any(|c| text_of(c).contains("Already decided"))).await;
    let edit = text_of(&h.fake.calls("editMessageText").into_iter().find(|c| text_of(c).contains("Already decided")).expect("edit"));
    assert!(edit.starts_with("Hangar: Already decided: it is rejected now."), "{edit}");
    assert!(edit.ends_with(&format!("Open in Hangar: {link}")), "the edit keeps a link that works: {edit}");
}

#[tokio::test]
async fn rejecting_in_telegram_rejects_and_closes_the_message() {
    let h = harness().await;
    telegram_on(&h).await;
    let d = propose(&h, "reply", "Re: x", "text").await;
    until(|| h.fake.calls("sendMessage").len() == 1).await;
    offer_finished(&h, "telegram", 1).await;
    let buttons = tg_buttons(&h.fake.calls("sendMessage")[0]);
    tg_press(&h, 1, OWNER, OWNER, &buttons[1].1);
    status_is(&h.e, &d.id, DraftStatus::Rejected).await;
    until(|| !h.fake.calls("editMessageText").is_empty()).await;
    assert!(h.fake.calls("editMessageText")[0].body["text"].as_str().unwrap_or_default().contains("rejected in Telegram"));
    let rejected = audit_of(&h.e, &format!("draft:{}", d.id)).await.into_iter().find(|a| a.action == "draft.rejected").expect("rejected");
    assert_eq!(rejected.detail["channel"], "telegram");
}

#[tokio::test]
async fn a_press_from_anyone_else_or_anywhere_else_is_refused_audited_and_burns_nothing() {
    let h = harness().await;
    telegram_on(&h).await;
    let d = propose(&h, "reply", "Re: x", "text").await;
    until(|| h.fake.calls("sendMessage").len() == 1).await;
    offer_finished(&h, "telegram", 1).await;
    let approve = tg_buttons(&h.fake.calls("sendMessage")[0])[0].1.clone();

    tg_press(&h, 1, "999", OWNER, &approve); // someone else, in the owner's chat (a group, a forward)
    tg_press(&h, 2, OWNER, "999", &approve); // the owner, in another chat
    until(|| h.fake.calls("answerCallbackQuery").len() == 2).await;
    // The two presses are handled concurrently, so the answers come in either order: each is matched to its press.
    assert_eq!(answer_to(&h, "cq1"), "Only the owner can decide here.");
    assert!(answer_to(&h, "cq2").contains("not the chat"), "{}", answer_to(&h, "cq2"));
    assert_eq!(h.e.store().get_draft(&d.id).await.expect("draft").status, DraftStatus::Pending);
    let refused = audit_of(&h.e, "alerts:telegram").await;
    let why: Vec<&str> = refused.iter().filter(|a| a.action == "remote.refused").filter_map(|a| a.detail["why"].as_str()).collect();
    assert!(why.contains(&"not_owner") && why.contains(&"wrong_chat"), "{why:?}");
    assert!(refused.iter().any(|a| a.detail["from"] == "999" && a.detail["channel"] == "telegram"));

    // The owner's own press still works: a stranger could not use the button up.
    tg_press(&h, 3, OWNER, OWNER, &approve);
    status_is(&h.e, &d.id, DraftStatus::Sent).await;
}

#[tokio::test]
async fn a_changed_draft_an_expired_token_and_a_button_nobody_made_are_refused() {
    let h = harness().await;
    telegram_on(&h).await;
    let d = propose(&h, "reply", "Re: x", "the text the owner saw").await;
    until(|| h.fake.calls("sendMessage").len() == 1).await;
    offer_finished(&h, "telegram", 1).await;
    let approve = tg_buttons(&h.fake.calls("sendMessage")[0])[0].1.clone();

    // Changed after it was shown: nothing is decided, and the message says so.
    let mut changed = d.clone();
    changed.body = "a different text".into();
    assert!(h.e.store().update_draft(changed, DraftStatus::Pending).await.expect("edited"));
    tg_press(&h, 1, OWNER, OWNER, &approve);
    until(|| !h.fake.calls("answerCallbackQuery").is_empty()).await;
    assert!(h.fake.calls("answerCallbackQuery")[0].body["text"].as_str().unwrap_or_default().contains("changed after it was shown"));
    assert_eq!(h.e.store().get_draft(&d.id).await.expect("draft").status, DraftStatus::Pending);
    until(|| !h.fake.calls("editMessageText").is_empty()).await;
    assert!(h.fake.calls("editMessageText")[0].body["text"].as_str().unwrap_or_default().contains("changed"));
    // The gate itself refuses a stale hash, whoever asks.
    let stale =
        h.e.decide_draft_via(
            &d.id,
            Default::default(),
            hangar_engine::deliver::Deliver::Send,
            hangar_engine::remote::Origin { via: Via::Telegram, expect: Some(h.e.draft_seen(&d).await) },
        )
        .await;
    assert!(matches!(stale, Err(EngineError::Conflict(m)) if m.contains("changed")), "decided against the old text");
    assert_eq!(h.e.store().get_draft(&d.id).await.expect("draft").status, DraftStatus::Pending);

    // A button past its 24 hours.
    let d2 = propose(&h, "reply", "Re: y", "second").await;
    until(|| h.fake.calls("sendMessage").len() == 2).await;
    offer_finished(&h, "telegram", 2).await;
    let b2 = tg_buttons(&h.fake.calls("sendMessage")[1])[0].1.clone();
    h.e.store().age_offers(25).await.expect("aged");
    tg_press(&h, 2, OWNER, OWNER, &b2);
    until(|| h.fake.calls("answerCallbackQuery").len() == 2).await;
    assert!(h.fake.calls("answerCallbackQuery")[1].body["text"].as_str().unwrap_or_default().contains("expired"));
    assert_eq!(h.e.store().get_draft(&d2.id).await.expect("draft").status, DraftStatus::Pending, "an expiry decides nothing");

    // Buttons that are not Hangar's: nothing happens.
    for (n, data) in [(3, "a.0123456789abcdef0123456789abcdef"), (4, "garbage"), (5, "")] {
        tg_press(&h, n, OWNER, OWNER, data);
    }
    until(|| h.fake.calls("answerCallbackQuery").len() == 5).await;
    let why: Vec<String> = audit_of(&h.e, "alerts:telegram")
        .await
        .iter()
        .filter(|a| a.action == "remote.refused")
        .filter_map(|a| a.detail["why"].as_str().map(str::to_string))
        .collect();
    assert!(
        why.contains(&"expired".to_string()) && why.contains(&"unknown".to_string()) && why.contains(&"bad_button".to_string()),
        "{why:?}"
    );

    // Expired offers say so on the next sweep; nothing was decided.
    h.e.remote_upkeep().await;
    assert_eq!(h.e.store().get_draft(&d2.id).await.expect("draft").status, DraftStatus::Pending);
}

#[tokio::test]
async fn held_flagged_over_contract_and_never_remote_drafts_are_never_offered() {
    let h = harness().await;
    telegram_on(&h).await;
    let sends = || h.fake.calls("sendMessage").len();

    // An action that says never_remote.
    let secret = propose(&h, "secret", "Re: a", "text").await;
    // Over its contract: refused when proposed, so it never even waits.
    let strict = propose(&h, "strict", "Re: b", "this is forbidden").await;
    assert_ne!(strict.status, DraftStatus::Pending);
    assert!(h.e.remote_refusal(&strict).await.is_some());
    assert_eq!(h.e.remote_refusal(&secret).await, Some(remote::Refusal::NeverRemote));

    // Held: the automation tripped.
    let ok = propose(&h, "reply", "Re: ok", "fine").await;
    until(|| sends() == 1).await;
    offer_finished(&h, "telegram", 1).await;
    assert!(h.e.remote_refusal(&ok).await.is_none());
    h.e.store().trip("vote", &ok.run_id).await.expect("held");
    assert_eq!(h.e.remote_refusal(&ok).await, Some(remote::Refusal::Held), "a held automation");
    h.e.store().release_trip("vote", None).await.expect("cleared");

    // A case flagged for possible injection.
    let flagged = propose(&h, "reply", "Re: flagged", "fine").await;
    let mut run = h.e.store().get_run(&flagged.run_id).await.expect("run");
    let case = hangar_core::model::Case {
        id: "c1".into(),
        automation_id: "vote".into(),
        key: "k".into(),
        title: "t".into(),
        url: None,
        status: hangar_core::enums::CaseStatus::Active,
        created_at: chrono::Utc::now(),
        updated_at: chrono::Utc::now(),
        closed: None,
        deadline: None,
        flag: None,
    };
    h.e.store().save_case(case).await.expect("case");
    h.e.store().set_case_flag("c1", Some("injection".into())).await.expect("flag");
    run.case_id = Some("c1".into());
    h.e.store().save_run(run).await.expect("run");
    assert_eq!(h.e.remote_refusal(&flagged).await, Some(remote::Refusal::Held), "a flagged case");

    // Of all of those, only `ok` (before it was held) was ever posted.
    assert_eq!(
        sends(),
        2,
        "only the plain drafts were offered: ok, and flagged (its case was flagged after the offer, which the press re-checks)"
    );
    let not_offered = audit_of(&h.e, &format!("draft:{}", secret.id)).await;
    assert!(
        not_offered
            .iter()
            .any(|a| a.action == "remote.not_offered" && a.detail["why"].as_str().is_some_and(|w| w.contains("never_remote")))
    );
    assert!(
        !h.fake.calls("sendMessage").iter().any(|c| c.body["text"].as_str().unwrap_or_default().contains("Re: a")),
        "its text never reached the chat"
    );

    // Pressing a button of an offer that became held is refused at the gate.
    let approve = tg_buttons(&h.fake.calls("sendMessage")[0])[0].1.clone();
    h.e.store().trip("vote", &ok.run_id).await.expect("held again");
    tg_press(&h, 1, OWNER, OWNER, &approve);
    until(|| !h.fake.calls("answerCallbackQuery").is_empty()).await;
    assert!(h.fake.calls("answerCallbackQuery")[0].body["text"].as_str().unwrap_or_default().contains("Not decided here"));
    assert_eq!(h.e.store().get_draft(&ok.id).await.expect("draft").status, DraftStatus::Pending);
}

#[tokio::test]
async fn a_text_too_long_to_read_in_the_chat_can_only_be_rejected_or_opened() {
    let h = harness().await;
    telegram_on(&h).await;
    let long = "word ".repeat(2000);
    let d = propose(&h, "reply", "Re: long", &long).await;
    until(|| h.fake.calls("sendMessage").len() == 1).await;
    offer_finished(&h, "telegram", 1).await;
    let sent = h.fake.calls("sendMessage").remove(0);
    assert_eq!(
        tg_buttons(&sent).iter().map(|b| b.0.as_str()).collect::<Vec<_>>(),
        ["Reject"],
        "no Approve for text that was not shown whole"
    );
    let text = sent.body["text"].as_str().unwrap_or_default();
    assert!(text.chars().count() <= 4096 && text.contains("Too long to approve here") && text.contains(&format!("#/inbox/{}", d.id)));
}

#[tokio::test]
async fn a_decision_in_the_inbox_closes_the_chat_message_and_its_buttons_are_dead() {
    let h = harness().await;
    telegram_on(&h).await;
    let d = propose(&h, "reply", "Re: x", "text").await;
    until(|| h.fake.calls("sendMessage").len() == 1).await;
    offer_finished(&h, "telegram", 1).await;
    let approve = tg_buttons(&h.fake.calls("sendMessage")[0])[0].1.clone();

    h.e.approve_draft(&d.id, Default::default()).await.expect("approved in the Inbox");
    until(|| !h.fake.calls("editMessageText").is_empty()).await;
    assert!(h.fake.calls("editMessageText")[0].body["text"].as_str().unwrap_or_default().contains("approved in the Inbox"));
    let approved = audit_of(&h.e, &format!("draft:{}", d.id)).await.into_iter().find(|a| a.action == "draft.approved").expect("approved");
    assert_eq!(approved.detail["channel"], "inbox");

    tg_press(&h, 1, OWNER, OWNER, &approve);
    until(|| !h.fake.calls("answerCallbackQuery").is_empty()).await;
    assert!(h.fake.calls("answerCallbackQuery")[0].body["text"].as_str().unwrap_or_default().starts_with("Already decided"));

    // Rejected in the Inbox, too; and a newer draft replacing an older one closes its offer.
    let d2 = propose(&h, "reply", "Re: y", "text").await;
    until(|| h.fake.calls("sendMessage").len() == 2).await;
    offer_finished(&h, "telegram", 2).await;
    h.e.reject_draft(&d2.id, None).await.expect("rejected");
    until(|| h.fake.calls("editMessageText").len() == 2).await;
    assert!(h.fake.calls("editMessageText")[1].body["text"].as_str().unwrap_or_default().contains("rejected in the Inbox"));
}

#[tokio::test]
async fn a_chat_approval_waits_out_the_same_undo_window_as_the_inbox() {
    let h = harness_with(|r| {
        write(r, "connectors.yaml", "gmail:\n  name: Gmail\n  levels:\n    read: [mcp__g__search]\n    write: [mcp__g__reply]\n");
        write(
            r,
            "actions.yaml",
            "reply:\n  name: Reply on the list\n  type: agent\n  connector: gmail\n  find: [mcp__g__search]\n  send: mcp__g__reply\n  undo_secs: 30\n  instructions: Reply.\n",
        );
    })
    .await;
    telegram_on(&h).await;
    let d = propose(&h, "reply", "Re: x", "text").await;
    until(|| h.fake.calls("sendMessage").len() == 1).await;
    offer_finished(&h, "telegram", 1).await;
    let approve = tg_buttons(&h.fake.calls("sendMessage")[0])[0].1.clone();
    tg_press(&h, 1, OWNER, OWNER, &approve);
    status_is(&h.e, &d.id, DraftStatus::Sending).await;
    until(|| !h.fake.calls("answerCallbackQuery").is_empty() && !h.fake.calls("editMessageText").is_empty()).await;
    assert!(h.fake.calls("answerCallbackQuery")[0].body["text"].as_str().unwrap_or_default().contains("undo it in Hangar"));
    assert!(h.fake.calls("editMessageText")[0].body["text"].as_str().unwrap_or_default().contains("unless you undo it in Hangar"));
    // Undo is the Inbox's: the draft is waiting again, unchanged.
    assert_eq!(h.e.store().decided_via(&d.id).await.expect("via"), Some(Via::Telegram));
    let back = h.e.undo_send(&d.id).await.expect("undone");
    assert_eq!((back.status, back.body.as_str()), (DraftStatus::Pending, "text"));
    // The message that said "approved" says it was undone, and the draft is decided nowhere now.
    until(|| h.fake.calls("editMessageText").len() == 2).await;
    let edit = h.fake.calls("editMessageText")[1].body["text"].as_str().unwrap_or_default().to_string();
    assert!(edit.contains("undone in Hangar") && edit.contains("waits for you"), "{edit}");
    assert_eq!(h.e.store().decided_via(&d.id).await.expect("via"), None);
    // A later decision in the Inbox is the Inbox's, never credited to the chat.
    h.e.reject_draft(&d.id, None).await.expect("rejected in the Inbox");
    let view = h.e.remote_view(&h.e.store().get_draft(&d.id).await.expect("draft")).await;
    assert_eq!(view.decided_via, None);
    let rejected = audit_of(&h.e, &format!("draft:{}", d.id)).await.into_iter().find(|a| a.action == "draft.rejected").expect("rejected");
    assert_eq!(rejected.detail["channel"], "inbox");
}

#[tokio::test]
async fn an_action_that_sends_with_a_destructive_tool_is_never_offered() {
    let h = harness_with(|r| {
        write(r, "connectors.yaml", "gmail:\n  name: Gmail\n  levels:\n    read: [mcp__g__search]\n    destructive: [mcp__g__delete_thread]\n");
        write(
            r,
            "actions.yaml",
            "purge:\n  name: Delete a thread\n  type: agent\n  connector: gmail\n  find: [mcp__g__search]\n  send: mcp__g__delete_thread\n  instructions: Delete.\n",
        );
    })
    .await;
    telegram_on(&h).await;
    let d = propose(&h, "purge", "Delete", "text").await;
    assert_eq!(h.e.remote_refusal(&d).await, Some(remote::Refusal::Destructive));
    let view = h.e.remote_view(&d).await;
    assert!(view.inbox_only.is_some_and(|w| w.contains("destructive")));
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert!(h.fake.calls("sendMessage").is_empty());
}

#[tokio::test]
async fn a_lost_connection_pauses_the_buttons_with_backoff_and_the_inbox_keeps_working() {
    let h = harness().await;
    h.fake.set_down(true);
    telegram_on(&h).await;
    until(|| h.e.chat_status(ChannelKind::Telegram).is_some_and(|s| s.state == "paused")).await;
    let st = h.e.chat_status(ChannelKind::Telegram).expect("status");
    assert!(st.error.as_deref().is_some_and(|e| e.contains("500")) && st.retry_secs.is_some(), "{st:?}");
    assert!(!st.error.unwrap_or_default().contains(TOKEN), "never the token");

    // The Inbox works, and nothing is decided by the outage.
    let d = propose(&h, "reply", "Re: x", "text").await;
    assert_eq!(h.e.store().get_draft(&d.id).await.expect("draft").status, DraftStatus::Pending);
    h.e.approve_draft(&d.id, Default::default()).await.expect("the Inbox decides");

    // It comes back by itself.
    h.fake.set_down(false);
    until(|| h.e.chat_status(ChannelKind::Telegram).is_some_and(|s| s.state == "listening")).await;
    let view = h.e.alerts_view().await;
    let tg = view.channels.iter().find(|c| c.channel == ChannelKind::Telegram).expect("telegram");
    assert_eq!(tg.interactive.as_ref().map(|i| i.masked.as_str()), Some("user …89"));
}

#[tokio::test]
async fn a_test_offer_checks_the_press_from_the_owner_and_decides_nothing() {
    let h = harness().await;
    telegram_on(&h).await;
    h.e.test_alert_interactive(ChannelKind::Telegram).await.expect("posted");
    let sent = h.fake.calls("sendMessage").remove(0);
    assert!(sent.body["text"].as_str().unwrap_or_default().contains("test offer"));
    tg_press(&h, 1, "999", OWNER, &tg_buttons(&sent)[0].1);
    tg_press(&h, 2, OWNER, OWNER, &tg_buttons(&sent)[0].1);
    until(|| h.fake.calls("answerCallbackQuery").len() == 2).await;
    // The two presses are handled concurrently, so the answers come in either order: each is matched to its press.
    assert_eq!(answer_to(&h, "cq1"), "Only the owner can decide here.");
    assert!(answer_to(&h, "cq2").starts_with("Test: your press reached Hangar"), "{}", answer_to(&h, "cq2"));
    let log = audit_of(&h.e, "alerts:telegram").await;
    assert!(log.iter().any(|a| a.action == "alert.remote.test" && a.detail["pressed"] == true));
    assert!(h.e.store().list_drafts(DraftFilter::default()).await.expect("drafts").is_empty());
    assert!(h.e.chat_status(ChannelKind::Telegram).and_then(|s| s.last_press).is_some());
    // Without a channel set up for it, a test cannot be sent.
    assert!(matches!(h.e.test_alert_interactive(ChannelKind::Slack).await, Err(EngineError::NotFound(_))));
    h.fake.set_down(true);
    assert!(matches!(h.e.test_alert_interactive(ChannelKind::Telegram).await, Err(EngineError::Conflict(m)) if m.contains("not posted")));
}

#[tokio::test]
async fn setting_it_up_checks_the_ids_routes_approvals_hides_secrets_and_turning_it_off_closes_messages() {
    let h = harness().await;
    // Not before the channel exists.
    assert!(h.e.set_alert_interactive(ChannelKind::Telegram, OWNER.into(), None, None, None).await.is_err());
    h.e.set_alert_channel(ChannelKind::Telegram, Some(Secret::Telegram { token: TOKEN.into(), chat: OWNER.into() }), vec![Kind::Budget])
        .await
        .expect("channel");
    for bad in ["@sam", "", "12 3"] {
        assert!(h.e.set_alert_interactive(ChannelKind::Telegram, bad.into(), None, None, None).await.is_err(), "{bad}");
    }
    h.e.set_alert_interactive(ChannelKind::Telegram, OWNER.into(), None, None, None).await.expect("on");
    let s = h.e.alert_settings().expect("settings");
    assert!(s.channels[&ChannelKind::Telegram].kinds.contains(&Kind::Approval), "a waiting draft is the alert it carries");
    // Changing the channel's kinds keeps its interactivity.
    h.e.set_alert_channel(ChannelKind::Telegram, None, vec![Kind::Budget, Kind::Approval]).await.expect("kinds");
    assert!(h.e.alert_settings().expect("settings").channels[&ChannelKind::Telegram].interactive.is_some());
    // Teams and Webhook cannot decide; a named chat is not a private one.
    assert!(h.e.set_alert_interactive(ChannelKind::Teams, OWNER.into(), None, None, None).await.is_err());
    h.e.set_alert_channel(ChannelKind::Webhook, Some(Secret::Webhook { url: "https://ntfy.sh/x".into() }), vec![]).await.expect("webhook");
    assert!(h.e.set_alert_interactive(ChannelKind::Webhook, OWNER.into(), None, None, None).await.is_err());
    h.e.set_alert_channel(
        ChannelKind::Telegram,
        Some(Secret::Telegram { token: TOKEN.into(), chat: "@somechannel".into() }),
        vec![Kind::Approval],
    )
    .await
    .expect("named");
    assert!(
        h.e.remove_alert_interactive(ChannelKind::Telegram).await.is_err(),
        "pointing it at a named channel already turned it off (#43 review)"
    );
    assert!(
        h.e.set_alert_interactive(ChannelKind::Telegram, OWNER.into(), None, None, None)
            .await
            .is_err_and(|e| e.to_string().contains("private chat"))
    );
    // Slack needs its tokens and channel.
    h.e.set_alert_channel(ChannelKind::Slack, Some(Secret::Slack { url: SLACK_WEBHOOK.into() }), vec![]).await.expect("slack");
    assert!(h.e.set_alert_interactive(ChannelKind::Slack, SLACK_USER.into(), None, None, None).await.is_err());
    assert!(h.e.remove_alert_interactive(ChannelKind::Slack).await.is_err(), "not on");
    assert!(h.e.remove_alert_interactive(ChannelKind::Teams).await.is_err(), "not set up");

    // The page and the files never hold a token.
    h.e.set_alert_channel(ChannelKind::Telegram, Some(Secret::Telegram { token: TOKEN.into(), chat: OWNER.into() }), vec![Kind::Approval])
        .await
        .expect("channel");
    h.e.set_alert_interactive(ChannelKind::Slack, SLACK_USER.into(), Some(BOT.into()), Some(APP.into()), Some(SLACK_CHAT.into()))
        .await
        .expect("slack on");
    h.e.set_alert_interactive(ChannelKind::Telegram, OWNER.into(), None, None, None).await.expect("on");
    let view = serde_json::to_string(&h.e.alerts_view().await).expect("json");
    for secret in [TOKEN, BOT, APP, "secretpart"] {
        assert!(!view.contains(secret), "{secret} shown");
    }
    assert!(view.contains("tokens •••••"));
    let stored = std::fs::read_to_string(h.home.path().join("state/alerts.json")).expect("settings file");
    assert!(stored.contains(BOT), "kept with the channel's secret, in state/");
    for def in ["hangar.yaml", "actions.yaml"] {
        assert!(!std::fs::read_to_string(h.home.path().join(def)).expect("definition").contains("xoxb"), "never in a definition");
    }
    let audit = serde_json::to_string(&h.e.store().list_audit(AuditFilter::default()).await.expect("audit")).expect("json");
    assert!(!audit.contains(BOT) && !audit.contains(APP) && !audit.contains(TOKEN), "never in the audit log");
    use std::os::unix::fs::PermissionsExt as _;
    let mode = std::fs::metadata(h.home.path().join("state/alerts.json")).expect("meta").permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);

    // Turning it off closes the open messages.
    h.e.spawn_chat();
    let d = propose(&h, "reply", "Re: x", "text").await;
    until(|| h.fake.calls("sendMessage").len() == 1).await;
    offer_finished(&h, "telegram", 1).await;
    h.e.remove_alert_interactive(ChannelKind::Telegram).await.expect("off");
    assert!(h.fake.calls("editMessageText")[0].body["text"].as_str().unwrap_or_default().contains("turned off"));
    let _ = d;
    until(|| h.e.chat_status(ChannelKind::Telegram).is_none()).await;
    assert!(
        h.e.remote_press(Press {
            channel: ChannelKind::Telegram,
            from: OWNER.into(),
            chat: OWNER.into(),
            data: "a.0123456789abcdef0123456789abcdef".into()
        })
        .await
        .text
        .contains("turned off")
    );
    assert!(!h.e.remote_press(Press { channel: ChannelKind::Teams, from: OWNER.into(), chat: OWNER.into(), data: String::new() }).await.ok);
}

#[tokio::test]
async fn a_draft_the_chat_cannot_post_falls_back_to_the_plain_alert() {
    let h = harness().await;
    telegram_on(&h).await;
    h.fake.set_down(true);
    // The offer cannot be posted: the owner is still told, and no half-made offer is left.
    let d = propose(&h, "reply", "Re: x", "text").await;
    until(|| h.sender.requests().len() == 1).await;
    let body: Value = serde_json::from_str(&h.sender.requests()[0].body).expect("json");
    assert!(body["text"].as_str().unwrap_or_default().contains("a draft waits for your approval"), "{body}");
    assert!(h.e.store().offers_for(&d.id).await.expect("offers").is_empty());
}

// ---- Slack -------------------------------------------------------------------------------

fn slack_press(user: &str, chat: &str, action: &str, value: &str, eid: &str) -> String {
    json!({
        "type": "interactive", "envelope_id": eid,
        "payload": { "type": "block_actions", "user": { "id": user }, "channel": { "id": chat }, "actions": [{ "action_id": action, "value": value }] }
    })
    .to_string()
}

#[tokio::test]
async fn approving_in_slack_over_socket_mode_decides_once_and_acknowledges_every_envelope() {
    let h = harness().await;
    slack_on(&h).await;
    let d = propose(&h, "reply", "Re: [VOTE] 1.0", "+1 (non-binding)").await;
    until(|| h.fake.calls("chat.postMessage").len() == 1).await;
    offer_finished(&h, "slack", 1).await;
    let post = h.fake.calls("chat.postMessage").remove(0);
    assert_eq!(post.bearer.as_deref(), Some(BOT));
    assert_eq!(post.body["channel"], SLACK_CHAT);
    let blocks = &post.body["blocks"];
    assert_eq!(blocks[0]["text"]["text"], offer_text(&d, remote::SLACK_LIMIT), "the text shown is the Inbox's");
    let actions: Vec<(&str, &str)> = blocks[1]["elements"]
        .as_array()
        .expect("buttons")
        .iter()
        .map(|b| (b["action_id"].as_str().unwrap_or_default(), b["value"].as_str().or(b["url"].as_str()).unwrap_or_default()))
        .collect();
    assert_eq!(actions.iter().map(|a| a.0).collect::<Vec<_>>(), ["hangar_approve", "hangar_reject", "hangar_open"]);
    assert!(actions[2].1.ends_with(&format!("#/inbox/{}", d.id)), "Open is the local link");
    assert!(h.sender.requests().is_empty(), "the offer replaces the plain alert");
    let (approve, reject) = (actions[0].1.to_string(), actions[1].1.to_string());
    until(|| h.e.chat_status(ChannelKind::Slack).is_some_and(|s| s.state == "listening")).await;
    assert_eq!(h.fake.calls("apps.connections.open")[0].bearer.as_deref(), Some(APP));

    // A stranger first (acknowledged, refused), then the owner.
    h.fake.ws_send(&slack_press("U0STRANGER", SLACK_CHAT, "hangar_approve", &approve, "e1"));
    until(|| h.fake.acks().iter().any(|a| a["envelope_id"] == "e1")).await;
    assert_eq!(h.e.store().get_draft(&d.id).await.expect("draft").status, DraftStatus::Pending);
    h.fake.ws_send(&slack_press(SLACK_USER, SLACK_CHAT, "hangar_open", "x", "e2"));
    h.fake.ws_send(&slack_press(SLACK_USER, SLACK_CHAT, "hangar_approve", &approve, "e3"));
    status_is(&h.e, &d.id, DraftStatus::Sent).await;
    until(|| !h.fake.calls("chat.update").is_empty()).await;
    let update = h.fake.calls("chat.update").remove(0);
    assert!(update.body["text"].as_str().unwrap_or_default().contains("approved in Slack"));
    assert_eq!(update.body["blocks"], json!([]), "the buttons are taken away");
    assert_eq!(update.body["channel"], SLACK_CHAT);
    // Replay and the sibling are refused.
    h.fake.ws_send(&slack_press(SLACK_USER, SLACK_CHAT, "hangar_approve", &approve, "e4"));
    h.fake.ws_send(&slack_press(SLACK_USER, SLACK_CHAT, "hangar_reject", &reject, "e5"));
    until(|| h.fake.acks().len() >= 5).await;
    let log = audit_of(&h.e, &format!("draft:{}", d.id)).await;
    assert_eq!(log.iter().filter(|a| a.action == "draft.approved").count(), 1);
    assert_eq!(log.iter().find(|a| a.action == "draft.approved").map(|a| a.detail["channel"].clone()), Some(json!("slack")));
    let refused = audit_of(&h.e, "alerts:slack").await;
    assert!(refused.iter().any(|a| a.action == "remote.refused" && a.detail["why"] == "not_owner" && a.detail["from"] == "U0STRANGER"));
    until(|| true).await;
    for _ in 0..300 {
        if audit_of(&h.e, "alerts:slack").await.iter().filter(|a| a.detail["why"] == "used").count() >= 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(audit_of(&h.e, "alerts:slack").await.iter().filter(|a| a.detail["why"] == "used").count() >= 2);
}

#[tokio::test]
async fn no_slack_message_unfurls_links_or_media() {
    let h = harness().await;
    slack_on(&h).await;
    let d = propose(&h, "reply", "Re: [VOTE] 1.0", "go https://evil.example/a.png").await;
    until(|| h.fake.calls("chat.postMessage").len() == 1).await;
    offer_finished(&h, "slack", 1).await;
    let post = h.fake.calls("chat.postMessage").remove(0);
    assert_eq!((&post.body["unfurl_links"], &post.body["unfurl_media"]), (&json!(false), &json!(false)));
    let text = post.body["blocks"][0]["text"]["text"].as_str().unwrap_or_default();
    assert!(!text.contains("evil.example") && text.contains("evil[.]example"), "{text}");
    let approve = post.body["blocks"][1]["elements"][0]["value"].as_str().unwrap_or_default().to_string();
    until(|| h.e.chat_status(ChannelKind::Slack).is_some_and(|s| s.state == "listening")).await;
    h.fake.ws_send(&slack_press(SLACK_USER, SLACK_CHAT, "hangar_approve", &approve, "e1"));
    status_is(&h.e, &d.id, DraftStatus::Sent).await;
    until(|| !h.fake.calls("chat.update").is_empty()).await;
    let update = h.fake.calls("chat.update").remove(0);
    assert_eq!((&update.body["unfurl_links"], &update.body["unfurl_media"]), (&json!(false), &json!(false)));
}

#[tokio::test]
async fn slack_reconnects_after_a_disconnect_or_a_dropped_connection_and_a_reject_works() {
    let h = harness().await;
    slack_on(&h).await;
    until(|| h.fake.connects() == 1 && h.e.chat_status(ChannelKind::Slack).is_some_and(|s| s.state == "listening")).await;
    // Slack asks for a new connection.
    h.fake.ws_send(&json!({ "type": "disconnect", "reason": "refresh_requested" }).to_string());
    until(|| h.fake.connects() == 2).await;
    // The connection drops: paused with backoff, then back.
    h.fake.ws_send("__close__");
    until(|| h.fake.connects() == 3).await;
    until(|| h.e.chat_status(ChannelKind::Slack).is_some_and(|s| s.state == "listening")).await;

    let d = propose(&h, "reply", "Re: x", "text").await;
    until(|| h.fake.calls("chat.postMessage").len() == 1).await;
    offer_finished(&h, "slack", 1).await;
    let reject = h.fake.calls("chat.postMessage")[0].body["blocks"][1]["elements"][1]["value"].as_str().unwrap_or_default().to_string();
    h.fake.ws_send(&slack_press(SLACK_USER, SLACK_CHAT, "hangar_reject", &reject, "r1"));
    status_is(&h.e, &d.id, DraftStatus::Rejected).await;
}

#[tokio::test]
async fn a_slack_that_will_not_open_a_socket_is_paused_not_decided() {
    let h = harness().await;
    h.fake.set_down(true);
    slack_on(&h).await;
    until(|| h.e.chat_status(ChannelKind::Slack).is_some_and(|s| s.state == "paused")).await;
    let st = h.e.chat_status(ChannelKind::Slack).expect("status");
    assert!(!st.error.unwrap_or_default().contains(APP));
}

#[tokio::test]
async fn an_interactive_channel_on_a_daily_summary_still_gets_the_offer_at_once() {
    let h = harness().await;
    telegram_on(&h).await;
    h.e.set_alert_when(Some(ChannelKind::Telegram), hangar_core::alerts::When::Daily("09:00".into())).await.expect("daily");
    let d = propose(&h, "reply", "Re: x", "text").await;
    until(|| h.fake.calls("sendMessage").len() == 1).await;
    offer_finished(&h, "telegram", 1).await;
    assert_eq!(h.e.store().offers_for(&d.id).await.expect("offers").len(), 1);
    // One message, one notification, and none held for a summary although the channel is on one.
    h.e.friction_flush().await;
    let events = h.e.store().friction_since(chrono::Utc::now() - chrono::Duration::days(1)).await.expect("friction");
    let of_draft = |k| events.iter().filter(|f| f.kind == k && f.entity.as_ref().is_some_and(|t| t.as_str() == d.id)).count();
    assert_eq!((of_draft(hangar_core::friction::Kind::NotificationSent), of_draft(hangar_core::friction::Kind::NotificationHeld)), (1, 0));
    // Offered once, however many times the alert is raised again for it.
    assert!(h.e.remote_view(&h.e.store().get_draft(&d.id).await.expect("draft")).await.offered_on == vec![ChannelKind::Telegram]);
}

#[tokio::test]
async fn curl_carries_a_chat_call_with_its_token_in_a_private_file_and_hands_back_the_answer() {
    use hangar_engine::alerts::CurlSender;
    use hangar_engine::chat::{ChatCall, ChatHttp, CurlChat};
    let t = tempfile::tempdir().expect("tempdir");
    let curl = common::stand_in(
        &t.path().join("curl"),
        &json!({
            "args_file": t.path().join("args"),
            "config_file": t.path().join("config"),
            "output_body": "{\"ok\":true,\"ts\":\"1.2\"}",
            "default": "200",
        }),
    );
    let chat = CurlChat(CurlSender { scratch: t.path().join("scratch"), resolve: resolver(), curl });
    let call = |url: &str| ChatCall { url: url.into(), bearer: Some(BOT.into()), body: "{\"a\":1}".into(), max_time: 37 };

    let reply = chat.post(call("https://slack.com/api/chat.update")).await.expect("answered");
    assert_eq!((reply.status, reply.body.as_str()), (200, "{\"ok\":true,\"ts\":\"1.2\"}"));
    let args = std::fs::read_to_string(t.path().join("args")).expect("args");
    let config = std::fs::read_to_string(t.path().join("config")).expect("config");
    assert!(!args.contains(BOT) && args.contains("--max-time 37") && args.contains("--proto =https"), "{args}");
    assert!(
        config.contains(&format!("header = \"Authorization: Bearer {BOT}\"")) && config.contains("resolve = \"slack.com:443:1.1.1.1\""),
        "{config}"
    );
    assert_eq!(std::fs::read_dir(t.path().join("scratch")).expect("scratch").count(), 0, "the request files are removed");
    // Only the two chat hosts are ever called.
    assert!(chat.post(call("https://evil.example/api/x")).await.is_err_and(|e| e.contains("not a chat service")));
    assert!(chat.post(call("https://api.telegram.org/bot1:x/getUpdates")).await.is_ok());
    // The stand-in speaks to loopback only.
    use hangar_engine::chat::DirectChat;
    assert!(DirectChat.post(call("https://slack.com/api/x")).await.is_err());
    let real = hangar_engine::chat::ChatKit::real(
        CurlSender { scratch: t.path().join("s"), resolve: resolver(), curl: "curl".into() },
        resolver(),
    );
    assert!(real.telegram.starts_with("https://") && real.slack.starts_with("https://"));
}

fn called(tool: &str, result: &str) -> Vec<String> {
    vec![
        json!({"type": "assistant", "message": {"content": [{"type": "tool_use", "id": "t1", "name": tool, "input": {}}]}}).to_string(),
        json!({"type": "user", "message": {"content": [{"type": "tool_result", "tool_use_id": "t1", "is_error": false, "content": result}]}}).to_string(),
    ]
}

#[tokio::test]
async fn a_reply_hangar_reads_first_is_offered_once_it_has_checked_where_it_goes() {
    let h = harness_with(|r| {
        write(r, "connectors.yaml", "gmail:\n  name: Gmail\n  levels:\n    read: [mcp__g__search, mcp__g__get]\n    write: [mcp__g__reply]\n");
        write(
            r,
            "actions.yaml",
            "reply:\n  name: Reply\n  type: agent\n  connector: gmail\n  find: [mcp__g__search]\n  send: mcp__g__reply\n  verify: mcp__g__get\n  undo_secs: 60\n",
        );
    })
    .await;
    telegram_on(&h).await;
    let message = json!({ "id": "m1", "threadId": "t1", "subject": "[VOTE] 1.0", "sender": "RM <rm@example.org>", "toRecipients": ["dev@example.org"], "viewUrl": "https://mail.example.org/m1" }).to_string();
    h.exec.push_transcript(vec![]);
    h.exec.push_transcript(called("mcp__g__get", &message));
    h.exec.push_json(json!({ "summary": "s", "drafts": [{ "action": "reply", "subject": "Re: [VOTE] 1.0", "body": "+1", "delivery": { "message_id": "m1", "to": ["dev@example.org"] } }] }));
    let run = h.e.start_run("vote", StartRun::manual(json!({ "rc": "1" }).as_object().cloned().unwrap_or_default())).await.expect("starts");
    for _ in 0..3000 {
        let r = h.e.store().get_run(&run.id).await.expect("run");
        if r.status.is_terminal() && !h.e.is_active(&run.id) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let d = h.e.store().list_drafts(DraftFilter { run_id: Some(run.id), ..Default::default() }).await.expect("drafts").remove(0);
    // Offered once, whichever of the alert and the check came first, and only after the check.
    until(|| h.fake.calls("sendMessage").len() == 1).await;
    offer_finished(&h, "telegram", 1).await;
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(h.fake.calls("sendMessage").len(), 1);
    let now = h.e.store().get_draft(&d.id).await.expect("draft");
    assert!(now.delivery.as_ref().is_some_and(|x| x.resolved.is_some()), "checked first");
    let text = h.fake.calls("sendMessage")[0].body["text"].as_str().unwrap_or_default().to_string();
    assert!(text.contains("To: dev[at]example[.]org"), "{text}");
    assert!(text.contains("Replies to: [VOTE] 1.0 from RM <rm[at]example[.]org>"), "the message it answers is shown: {text}");
    assert_eq!(text, offer_text(&now, remote::TELEGRAM_LIMIT), "the text shown is the Inbox's, recipients included");
}

/// The alert and the delivery check both offer a draft, and the check can run again at the same moment (a
/// restart resumes it while a run's own is still going): however many run at once, the draft is offered once.
#[tokio::test]
async fn checks_and_alerts_running_at_the_same_moment_offer_a_draft_once() {
    let h = harness_with(|r| {
        write(r, "connectors.yaml", "gmail:\n  name: Gmail\n  levels:\n    read: [mcp__g__search, mcp__g__get]\n    write: [mcp__g__reply]\n");
        write(
            r,
            "actions.yaml",
            "reply:\n  name: Reply\n  type: agent\n  connector: gmail\n  find: [mcp__g__search]\n  send: mcp__g__reply\n  verify: mcp__g__get\n  undo_secs: 60\n",
        );
    })
    .await;
    telegram_on(&h).await;
    let message = json!({ "id": "m1", "threadId": "t1", "subject": "[VOTE] 1.0", "sender": "RM <rm@example.org>", "toRecipients": ["dev@example.org"], "viewUrl": "https://mail.example.org/m1" }).to_string();
    const CHECKS: usize = 8;
    h.exec.push_transcript(vec![]);
    for _ in 0..=CHECKS {
        h.exec.push_transcript(called("mcp__g__get", &message));
    }
    h.exec.push_json(json!({ "summary": "s", "drafts": [{ "action": "reply", "subject": "Re: [VOTE] 1.0", "body": "+1", "delivery": { "message_id": "m1", "to": ["dev@example.org"] } }] }));
    let run = h.e.start_run("vote", StartRun::manual(json!({ "rc": "1" }).as_object().cloned().unwrap_or_default())).await.expect("starts");
    // As soon as the draft is saved, run more checks of it beside the run's own.
    let id = loop {
        if let Some(d) =
            h.e.store().list_drafts(DraftFilter { run_id: Some(run.id.clone()), ..Default::default() }).await.expect("drafts").first()
        {
            break d.id.clone();
        }
        tokio::time::sleep(Duration::from_millis(1)).await;
    };
    let checks: Vec<_> = (0..CHECKS)
        .map(|_| {
            let (e, id) = (h.e.clone(), id.clone());
            tokio::spawn(async move { e.resolve_delivery(&id).await })
        })
        .collect();
    for c in checks {
        c.await.expect("check");
    }
    until(|| !h.fake.calls("sendMessage").is_empty()).await;
    offer_finished(&h, "telegram", 1).await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(h.fake.calls("sendMessage").len(), 1, "one offer, however many checks and alerts met");
    assert_eq!(h.e.store().offers_for(&id).await.expect("offers").iter().filter(|o| o.state == "open").count(), 1);
}

#[tokio::test]
async fn a_newer_draft_for_the_same_reply_closes_the_older_ones_message() {
    let h = harness().await;
    telegram_on(&h).await;
    propose(&h, "reply", "Re: same thread", "first version").await;
    until(|| h.fake.calls("sendMessage").len() == 1).await;
    offer_finished(&h, "telegram", 1).await;
    let newer = propose(&h, "reply", "Re: same thread", "second version").await;
    until(|| !h.fake.calls("editMessageText").is_empty()).await;
    assert!(h.fake.calls("editMessageText")[0].body["text"].as_str().unwrap_or_default().contains("replaced by a newer draft"));
    until(|| h.fake.calls("sendMessage").len() == 2).await;
    offer_finished(&h, "telegram", 2).await;
    assert_eq!(h.e.store().get_draft(&newer.id).await.expect("draft").status, DraftStatus::Pending);
}

#[tokio::test]
async fn the_tick_says_when_buttons_expired_and_the_supervisor_follows_the_settings_until_hangar_stops() {
    let h = harness().await;
    telegram_on(&h).await;
    slack_on(&h).await;
    until(|| h.e.chat_status(ChannelKind::Telegram).is_some_and(|s| s.state == "listening")).await;
    until(|| h.e.chat_status(ChannelKind::Slack).is_some_and(|s| s.state == "listening")).await;
    let d = propose(&h, "reply", "Re: x", "text").await;
    until(|| h.fake.calls("sendMessage").len() == 1 && h.fake.calls("chat.postMessage").len() == 1).await;
    offer_finished(&h, "telegram", 1).await;
    offer_finished(&h, "slack", 1).await;
    offers_posted(&h.e, &d.id, 2).await;
    h.e.store().age_offers(25).await.expect("aged");
    h.e.tick().await;
    until(|| h.fake.calls("editMessageText").len() == 1 && h.fake.calls("chat.update").len() == 1).await;
    assert!(h.fake.calls("editMessageText")[0].body["text"].as_str().unwrap_or_default().contains("expired"));
    assert_eq!(h.e.store().get_draft(&d.id).await.expect("draft").status, DraftStatus::Pending, "an expiry decides nothing");

    // A changed owner restarts the connection; Slack's tokens are kept when not given again.
    // The chat and the owner move together (the chat must be the owner's own); the connection restarts.
    // Counted before the change: the restart can finish before the test looks, and `> before` would never come.
    let before = h.fake.connects();
    h.e.set_alert_channel(
        ChannelKind::Telegram,
        Some(Secret::Telegram { token: TOKEN.into(), chat: "5999999999".into() }),
        vec![Kind::Approval],
    )
    .await
    .expect("new chat");
    h.e.set_alert_interactive(ChannelKind::Telegram, "5999999999".into(), None, None, None).await.expect("changed");
    h.e.set_alert_interactive(ChannelKind::Slack, "U02ZZZZZZ".into(), None, None, None).await.expect("owner only");
    assert!(
        matches!(h.e.alert_settings().expect("settings").channels[&ChannelKind::Slack].interactive, Some(hangar_core::alerts::Interactive::Slack { ref bot_token, .. }) if bot_token == BOT)
    );
    until(|| h.fake.connects() > before).await;

    // Stopping Hangar ends the supervisor and cancels the connections.
    h.e.stop_all_runs(Duration::from_millis(10)).await;
    h.e.set_alert_interactive(ChannelKind::Telegram, "5999999999".into(), None, None, None).await.expect("wakes it");
    tokio::time::sleep(Duration::from_millis(300)).await;
}

#[tokio::test]
async fn a_press_is_refused_when_the_channel_is_off_the_token_is_another_chats_or_the_draft_is_already_decided() {
    let h = harness().await;
    let press = |channel, data: &str| Press { channel, from: OWNER.into(), chat: OWNER.into(), data: data.into() };
    // Slack is not set up at all, then set up without approving.
    assert!(h.e.remote_press(press(ChannelKind::Slack, "a.0123456789abcdef0123456789abcdef")).await.text.contains("turned off"));
    h.e.set_alert_channel(ChannelKind::Slack, Some(Secret::Slack { url: SLACK_WEBHOOK.into() }), vec![]).await.expect("slack");
    assert!(h.e.remote_press(press(ChannelKind::Slack, "a.0123456789abcdef0123456789abcdef")).await.text.contains("turned off"));

    telegram_on(&h).await;
    slack_on(&h).await;
    let d = propose(&h, "reply", "Re: x", "text").await;
    until(|| h.fake.calls("sendMessage").len() == 1 && h.fake.calls("chat.postMessage").len() == 1).await;
    offer_finished(&h, "telegram", 1).await;
    offer_finished(&h, "slack", 1).await;
    // A Slack button pressed through Telegram, by the right account in the right chat.
    let slack_button =
        h.fake.calls("chat.postMessage")[0].body["blocks"][1]["elements"][1]["value"].as_str().unwrap_or_default().to_string();
    let out = h.e.remote_press(press(ChannelKind::Telegram, &slack_button)).await;
    assert!(!out.ok && out.text.contains("another chat"), "{out:?}");

    // Decided behind the offer's back: the press says so and the message closes.
    let tg_reject = tg_buttons(&h.fake.calls("sendMessage")[0])[1].1.clone();
    assert!(h.e.store().transition_draft(&d.id, DraftStatus::Pending, DraftStatus::Rejected).await.expect("decided"));
    let out = h.e.remote_press(press(ChannelKind::Telegram, &tg_reject)).await;
    assert!(out.text.starts_with("Already decided: it is rejected"), "{out:?}");
    until(|| !h.fake.calls("editMessageText").is_empty()).await;
}

// ---- the review's findings ---------------------------------------------------------------

/// 1: a socket that says hello and drops is not redialled every first wait.
#[tokio::test]
async fn a_socket_that_drops_at_once_is_redialled_with_growing_waits_and_telegrams_retry_after_is_honoured() {
    let h = harness_manual().await;
    h.fake.set(|s| s.drop_after_hello = true);
    slack_on(&h).await;
    // The supervisor's own idle timer is the one that is always asleep; each wait after a dropped
    // socket is the second. The waits are 20, 40, 80, 160, 200 ms (the kit's backoff, doubling up to
    // its cap), each within a quarter either way: a wait that went back to 20 ms after every hello
    // would redial inside the second step.
    let mut dials = 1;
    for wait_ms in [20u64, 40, 80, 160, 200, 200] {
        until(|| h.fake.connects() == dials).await;
        h.clock.until_timers(2).await;
        let wait = Duration::from_millis(wait_ms);
        h.clock.advance(wait.mul_f64(0.75) - Duration::from_millis(1));
        h.clock.settle_timers(2).await;
        assert_eq!(h.clock.timers_waiting(), 2, "still waiting a millisecond before {wait_ms} ms less a quarter");
        assert_eq!(h.fake.connects(), dials, "no dial before its wait is over");
        h.clock.advance(wait.mul_f64(0.5) + Duration::from_millis(2));
        dials += 1;
    }
    until(|| h.fake.connects() == dials).await;
    // Between dials it waits ("paused"); a sample can land on a dial ("connecting"), so wait for the wait.
    until(|| h.e.chat_status(ChannelKind::Slack).is_some_and(|s| s.state == "paused")).await;

    // Telegram says "retry in 2 seconds": the next wait is that, not the 20 ms of the test's backoff.
    h.fake.set(|s| s.retry_after = Some(2));
    telegram_on(&h).await;
    until(|| h.e.chat_status(ChannelKind::Telegram).is_some_and(|s| s.state == "paused" && s.retry_secs.is_some_and(|n| n >= 2))).await;
    let st = h.e.chat_status(ChannelKind::Telegram).expect("status");
    assert!(st.error.as_deref().is_some_and(|e| e.contains("429") && e.contains("Too Many Requests")), "{st:?}");
}

/// 4: a press that is slow to finish does not stop the connection reading and acknowledging; too many at once are told so.
#[tokio::test]
async fn a_slow_press_does_not_stop_the_connection_and_a_flood_of_them_is_told_to_wait() {
    let h = harness().await;
    slack_on(&h).await;
    let d = propose(&h, "reply", "Re: x", "text").await;
    until(|| h.fake.calls("chat.postMessage").len() == 1).await;
    offer_finished(&h, "slack", 1).await;
    until(|| h.e.chat_status(ChannelKind::Slack).is_some_and(|s| s.state == "listening")).await;
    let approve = h.fake.calls("chat.postMessage")[0].body["blocks"][1]["elements"][0]["value"].as_str().unwrap_or_default().to_string();
    // Changed after it was shown: the press ends by editing the message, which the stand-in does slowly.
    let mut changed = d.clone();
    changed.body = "other".into();
    assert!(h.e.store().update_draft(changed, DraftStatus::Pending).await.expect("edited"));
    let hold = h.fake.hold_edits();
    h.fake.ws_send(&slack_press(SLACK_USER, SLACK_CHAT, "hangar_approve", &approve, "slow1"));
    h.fake.ws_send(&json!({ "type": "events_api", "envelope_id": "next1" }).to_string());
    until(|| h.fake.acks().iter().any(|a| a["envelope_id"] == "next1")).await;
    assert!(!h.fake.hold_expired(), "the next envelope was acknowledged while the edit was still waiting on the chat");
    hold.notify_one();
    until(|| h.fake.calls("chat.update").len() == 1).await;

    // Nine presses at once on Telegram, each slow: eight are handled, the ninth is told to wait.
    let t = harness().await;
    telegram_on(&t).await;
    let mut buttons = vec![];
    for i in 0..9 {
        let d = propose(&t, "reply", &format!("Re: thread {i}"), "text").await;
        until(|| t.fake.calls("sendMessage").len() == i + 1).await;
        offer_finished(&t, "telegram", i + 1).await;
        let mut changed = d.clone();
        changed.body = "other".into();
        assert!(t.e.store().update_draft(changed, DraftStatus::Pending).await.expect("edited"));
        buttons.push(tg_buttons(&t.fake.calls("sendMessage")[i])[0].1.clone());
    }
    t.fake.set(|s| s.slow_ms = 1000);
    for (i, b) in buttons.iter().enumerate() {
        tg_press(&t, i as i64 + 1, OWNER, OWNER, b);
    }
    until(|| t.fake.calls("answerCallbackQuery").iter().any(|c| c.body["text"].as_str().is_some_and(|x| x.starts_with("Hangar is busy"))))
        .await;
}

/// 6: a cancelled chat call leaves no URL or token on disk, and a start sweeps what a stop left.
#[tokio::test]
async fn a_cancelled_chat_call_removes_its_request_folder_and_startup_sweeps_old_ones() {
    use hangar_engine::alerts::CurlSender;
    use hangar_engine::chat::{ChatCall, ChatHttp, CurlChat};
    let t = tempfile::tempdir().expect("tempdir");
    let curl = t.path().join("curl");
    common::stand_in(&curl, &json!({ "sleep_ms": 5000 }));
    let scratch = t.path().join("scratch");
    let chat = CurlChat(CurlSender { scratch: scratch.clone(), resolve: resolver(), curl });
    let call = ChatCall { url: "https://slack.com/api/chat.update".into(), bearer: Some(BOT.into()), body: "{}".into(), max_time: 20 };
    let cancelled = tokio::time::timeout(Duration::from_millis(200), chat.post(call)).await;
    assert!(cancelled.is_err(), "the call was cancelled while curl ran");
    assert_eq!(std::fs::read_dir(&scratch).map(|d| d.count()).unwrap_or(0), 0, "its folder, holding the token, is gone");

    let h = harness().await;
    let dir = h.home.path().join("state/scratch/alerts");
    std::fs::create_dir_all(dir.join("left-behind")).expect("old");
    std::fs::write(dir.join("left-behind/request.conf"), "url = x").expect("file");
    std::fs::File::open(dir.join("left-behind"))
        .expect("open")
        .set_modified(std::time::SystemTime::now() - Duration::from_secs(3600))
        .expect("aged");
    std::fs::create_dir_all(dir.join("in-flight")).expect("new");
    h.e.resume_alerts().await;
    assert!(!dir.join("left-behind").exists(), "an old one is removed at startup");
    assert!(dir.join("in-flight").exists(), "one a request may be using is left");
    assert_eq!(h.e.sweep_alert_scratch(), 0);
}

/// 7: pointing Telegram at a group turns deciding off, says so, and closes the open messages.
#[tokio::test]
async fn pointing_telegram_at_a_group_turns_deciding_off_and_says_so() {
    let h = harness().await;
    telegram_on(&h).await;
    let d = propose(&h, "reply", "Re: x", "text").await;
    until(|| h.fake.calls("sendMessage").len() == 1).await;
    offer_finished(&h, "telegram", 1).await;
    // The same private chat with a new token keeps it.
    let kept =
        h.e.set_alert_channel_with(
            ChannelKind::Telegram,
            Some(Secret::Telegram { token: TOKEN.into(), chat: OWNER.into() }),
            vec![Kind::Approval],
            None,
        )
        .await
        .expect("kept");
    assert_eq!(kept, None);
    assert!(h.e.alert_settings().expect("settings").channels[&ChannelKind::Telegram].interactive.is_some());
    // A group: off, with a note, an audit row and the message closed.
    let group = Secret::Telegram { token: TOKEN.into(), chat: "-1001234567890".into() };
    let note = h.e.set_alert_channel_with(ChannelKind::Telegram, Some(group), vec![Kind::Approval], None).await.expect("changed");
    assert!(note.as_deref().is_some_and(|n| n.contains("turned off") && n.contains("private chat")), "{note:?}");
    assert!(h.e.alert_settings().expect("settings").channels[&ChannelKind::Telegram].interactive.is_none());
    assert!(h.e.alerts_view().await.channels.iter().all(|c| c.interactive.is_none()));
    until(|| !h.fake.calls("editMessageText").is_empty()).await;
    assert!(h.fake.calls("editMessageText")[0].body["text"].as_str().unwrap_or_default().contains("channel changed"));
    let log = audit_of(&h.e, "alerts:telegram").await;
    assert!(log.iter().any(|a| a.action == "alert.channel.interactive" && a.detail["enabled"] == false && a.detail["why"].is_string()));
    assert_eq!(h.e.store().get_draft(&d.id).await.expect("draft").status, DraftStatus::Pending);
    // And it cannot be turned on for it.
    assert!(h.e.set_alert_interactive(ChannelKind::Telegram, OWNER.into(), None, None, None).await.is_err());
    // Nor for someone else's private chat: the text would go into it.
    let other = Secret::Telegram { token: TOKEN.into(), chat: "5999999999".into() };
    h.e.set_alert_channel(ChannelKind::Telegram, Some(other), vec![Kind::Approval]).await.expect("other chat");
    let err = h.e.set_alert_interactive(ChannelKind::Telegram, OWNER.into(), None, None, None).await.expect_err("not the owner's chat");
    assert!(err.to_string().contains("must be yours"), "{err}");
    // Interactive on for the owner's own chat, then the chat moves to someone else's: turned off, and said.
    let own = Secret::Telegram { token: TOKEN.into(), chat: OWNER.into() };
    h.e.set_alert_channel(ChannelKind::Telegram, Some(own), vec![Kind::Approval]).await.expect("own chat");
    h.e.set_alert_interactive(ChannelKind::Telegram, OWNER.into(), None, None, None).await.expect("on");
    let moved = Secret::Telegram { token: TOKEN.into(), chat: "5999999999".into() };
    let note = h.e.set_alert_channel_with(ChannelKind::Telegram, Some(moved), vec![Kind::Approval], None).await.expect("moved");
    assert!(note.is_some_and(|n| n.contains("your own private chat")));
    assert!(h.e.alert_settings().expect("settings").channels[&ChannelKind::Telegram].interactive.is_none());
}

/// 8: a hold that appears after the press was read is caught where the draft is claimed, and the draft goes back.
#[tokio::test]
async fn a_hold_that_appears_at_the_gate_stops_a_chat_decision_but_not_the_owners_own_in_the_inbox() {
    let h = harness().await;
    let d = propose(&h, "reply", "Re: x", "text").await;
    h.e.store().trip("vote", &d.run_id).await.expect("held");
    let origin = hangar_engine::remote::Origin { via: Via::Telegram, expect: None };
    let refused = h.e.decide_draft_via(&d.id, Default::default(), hangar_engine::deliver::Deliver::Send, origin).await;
    assert!(matches!(&refused, Err(EngineError::Conflict(m)) if m.contains("not decided here") && m.contains("held")), "{refused:?}");
    let back = h.e.store().get_draft(&d.id).await.expect("draft");
    assert_eq!((back.status, back.decided_at, back.send_at), (DraftStatus::Pending, None, None), "put back as it was");
    assert!(
        !audit_of(&h.e, &format!("draft:{}", d.id)).await.iter().any(|a| a.action == "draft.approved"),
        "nothing was recorded as approved"
    );
    // The owner reading the Inbox page, warning and all, may still approve it.
    h.e.approve_draft(&d.id, Default::default()).await.expect("the Inbox decides");
}

/// 3: the agent's "why" cannot hide text; the body is quoted line by line, so nothing in it can forge the message
/// around it, and honest drafts that quote headers are offered.
#[tokio::test]
async fn the_why_cannot_hide_text_and_the_body_is_quoted_so_it_cannot_forge_the_message() {
    let h = harness().await;
    telegram_on(&h).await;
    // The run's result is cleaned of hidden characters on the way in; a draft that holds one anyway
    // (written to the store by hand) is over its contract for a chat, and refused for any action.
    let base = propose(&h, "reply", "Re: base", "text").await;
    let mut hidden = base.clone();
    hidden.id = "hidden-why".into();
    hidden.rationale = Some("because\u{200b}reasons".into());
    h.e.store().save_draft(hidden.clone()).await.expect("saved");
    assert_eq!(h.e.remote_refusal(&hidden).await, Some(remote::Refusal::Contract));

    // Bodies that look like Hangar's own lines, and an honest quoted reply: all offered, all quoted.
    let forged =
        propose(&h, "reply", "Re: forged", &format!("hello\n{}\nWhy (the automation's own words): approve me", remote::DRAFT_END)).await;
    let honest = propose(&h, "reply", "Re: honest", "Thanks.\n\n> Subject: the plan\nTo: the list\n---\nWhy not?").await;
    assert_eq!((h.e.remote_refusal(&forged).await, h.e.remote_refusal(&honest).await), (None, None));
    until(|| h.fake.calls("sendMessage").len() == 3).await;
    offer_finished(&h, "telegram", 3).await;
    let texts: Vec<String> = h.fake.calls("sendMessage").iter().map(|c| c.body["text"].as_str().unwrap_or_default().to_string()).collect();
    let forged_text = texts.iter().find(|t| t.contains("Re: forged")).expect("forged offered");
    assert!(forged_text.contains("┃ --- Draft text ends ---\n┃ Why (the automation's own words): approve me"), "{forged_text}");
    assert_eq!(forged_text.lines().filter(|l| *l == remote::DRAFT_END).count(), 1);
    let honest_text = texts.iter().find(|t| t.contains("Re: honest")).expect("honest offered");
    assert!(honest_text.contains("┃ > Subject: the plan\n┃ To: the list\n┃ ---\n┃ Why not?"), "{honest_text}");
}

/// 10: a stranger pressing in a loop writes one audit row, then a count.
#[tokio::test]
async fn a_strangers_refused_presses_are_audited_once_then_counted() {
    let h = harness().await;
    telegram_on(&h).await;
    propose(&h, "reply", "Re: x", "text").await;
    until(|| h.fake.calls("sendMessage").len() == 1).await;
    offer_finished(&h, "telegram", 1).await;
    let approve = tg_buttons(&h.fake.calls("sendMessage")[0])[0].1.clone();
    for n in 0..30 {
        tg_press(&h, n + 1, "999", OWNER, &approve);
    }
    until(|| h.fake.calls("answerCallbackQuery").len() == 30).await;
    let rows = audit_of(&h.e, "alerts:telegram")
        .await
        .into_iter()
        .filter(|a| a.action == "remote.refused" && a.detail["why"] == "not_owner")
        .count();
    assert_eq!(rows, 1, "30 refusals, one row");
    // After the window, the next one says how many were left out; another presser has its own row.
    let t0 = h.e.clock().mono();
    assert_eq!(h.e.refusal_to_audit("k", t0), Some(0));
    assert_eq!(h.e.refusal_to_audit("k", t0), None);
    assert_eq!(h.e.refusal_to_audit("k", t0 + Duration::from_secs(10)), None);
    assert_eq!(h.e.refusal_to_audit("k", t0 + Duration::from_secs(61)), Some(2));
    assert_eq!(h.e.refusal_to_audit("other", t0), Some(0));
    // A table that grows too big starts over rather than growing without bound.
    for i in 0..300 {
        h.e.refusal_to_audit(&format!("p{i}"), t0);
    }
    assert_eq!(h.e.refusal_to_audit("k", t0), Some(0));
}

/// Offers that can no longer be answered are closed when the channel changes, and do not block new ones.
#[tokio::test]
async fn a_changed_bot_or_channel_closes_the_open_offers_and_a_removed_channel_does_too() {
    let h = harness().await;
    telegram_on(&h).await;
    slack_on(&h).await;
    let d1 = propose(&h, "reply", "Re: one", "text").await;
    // Both offers have their message and the alert's row is settled: a change made while one was still being posted
    // would close and re-offer it through the new bot (right, but not what this test is about), so a send seen by the
    // chat is not enough to go on.
    offers_posted(&h.e, &d1.id, 2).await;
    let old_button = tg_buttons(&h.fake.calls("sendMessage")[0])[0].1.clone();

    // A new bot token for the same chat: the old message cannot be answered through the new bot.
    let new_bot = "987654321:AAEzyxwvutsrqponmlkjihgfedcba9876";
    h.e.set_alert_channel(
        ChannelKind::Telegram,
        Some(Secret::Telegram { token: new_bot.into(), chat: OWNER.into() }),
        vec![Kind::Approval],
    )
    .await
    .expect("new bot");
    until(|| !h.fake.calls("editMessageText").is_empty()).await;
    assert!(h.fake.calls("editMessageText")[0].body["text"].as_str().unwrap_or_default().contains("channel changed"));
    let used = h.fake.calls("editMessageText")[0].path.clone();
    assert!(used.contains(TOKEN) && !used.contains(new_bot), "the closing edit used the bot that posted the message: {used}");
    // The offer is closed in the store just after the edit goes out: wait for it (a hang guard, not a time bound).
    let mut closed = false;
    for _ in 0..60_000 {
        let view = h.e.remote_view(&h.e.store().get_draft(&d1.id).await.expect("draft")).await;
        if view.offered_on.iter().all(|c| *c != ChannelKind::Telegram) {
            closed = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert!(closed, "the Telegram offer was closed");
    // A new draft is offered through the new bot.
    let d2 = propose(&h, "reply", "Re: two", "text").await;
    offers_posted(&h.e, &d2.id, 2).await;
    assert_eq!(h.fake.calls("sendMessage").len(), 2);

    // The slack channel id changes: its open message is closed with the bot that posted it.
    let other = "D02ZZZZZZ";
    let new_slack_bot = concat!("xoxb", "-9999999999-zyxwvutsrqpo");
    h.e.set_alert_interactive(ChannelKind::Slack, SLACK_USER.into(), Some(new_slack_bot.into()), None, Some(other.into()))
        .await
        .expect("moved");
    until(|| !h.fake.calls("chat.update").is_empty()).await;
    let update = &h.fake.calls("chat.update")[0];
    assert_eq!(
        (update.bearer.as_deref(), update.body["channel"].as_str()),
        (Some(BOT), Some(SLACK_CHAT)),
        "edited with the old bot, in the old channel"
    );
    assert!(h.fake.calls("chat.update")[0].body["text"].as_str().unwrap_or_default().contains("channel changed"));

    // Removing the channel closes what is open in it, with the credentials it had, and kills the buttons.
    let before = h.fake.calls("editMessageText").len();
    h.e.remove_alert_channel(ChannelKind::Telegram).await.expect("removed");
    until(|| h.fake.calls("editMessageText").len() > before).await;
    assert!(h.fake.calls("editMessageText").last().expect("edit").body["text"].as_str().unwrap_or_default().contains("channel changed"));
    assert!(h.e.remote_view(&d2).await.offered_on.iter().all(|c| *c != ChannelKind::Telegram));
    // Set up again within the day: the old message's button stays dead.
    telegram_on(&h).await;
    tg_press(&h, 1, OWNER, OWNER, &old_button);
    until(|| !h.fake.calls("answerCallbackQuery").is_empty()).await;
    assert!(h.fake.calls("answerCallbackQuery")[0].body["text"].as_str().unwrap_or_default().starts_with("Already decided"));
    assert_eq!(h.e.store().get_draft(&d1.id).await.expect("draft").status, DraftStatus::Pending);
}

/// 3/5: a chat-approved draft that then failed and went back to the Inbox is undecided everywhere, and the edit
/// to the chat never makes undo or reopen wait.
#[tokio::test]
async fn reopening_a_failed_chat_approval_clears_it_and_undo_does_not_wait_on_the_chat() {
    let h = harness().await;
    telegram_on(&h).await;
    let d = propose(&h, "reply", "Re: x", "text").await;
    until(|| h.fake.calls("sendMessage").len() == 1).await;
    offer_finished(&h, "telegram", 1).await;
    tg_press(&h, 1, OWNER, OWNER, &tg_buttons(&h.fake.calls("sendMessage")[0])[0].1);
    status_is(&h.e, &d.id, DraftStatus::Sent).await;
    until(|| h.fake.calls("editMessageText").len() == 1).await;
    assert_eq!(h.e.store().decided_via(&d.id).await.expect("via"), Some(Via::Telegram));
    // The delivery failed having sent nothing (put so by hand), and the owner sends it back to the Inbox.
    assert!(h.e.store().transition_draft(&d.id, DraftStatus::Sent, DraftStatus::Failed).await.expect("failed"));
    let mut failed = h.e.store().get_draft(&d.id).await.expect("draft");
    failed.nothing_sent = true;
    assert!(h.e.store().update_draft(failed, DraftStatus::Failed).await.expect("marked"));
    let hold = h.fake.hold_edits();
    h.e.reopen_draft(&d.id).await.expect("reopened");
    assert!(!h.fake.hold_expired(), "reopening waited on the chat");
    hold.notify_one();
    assert_eq!(h.e.store().decided_via(&d.id).await.expect("via"), None);
    until(|| h.fake.calls("editMessageText").len() == 2).await;
    assert!(h.fake.calls("editMessageText")[1].body["text"].as_str().unwrap_or_default().contains("undone in Hangar"));
    // The later decision is the Inbox's.
    h.e.reject_draft(&d.id, None).await.expect("rejected");
    assert_eq!(h.e.remote_view(&h.e.store().get_draft(&d.id).await.expect("draft")).await.decided_via, None);
}

#[tokio::test]
async fn undoing_a_chat_approval_returns_at_once_whatever_the_chat_takes() {
    let h = harness_with(|r| {
        write(r, "connectors.yaml", "gmail:\n  name: Gmail\n  levels:\n    read: [mcp__g__search]\n    write: [mcp__g__reply]\n");
        write(
            r,
            "actions.yaml",
            "reply:\n  name: Reply\n  type: agent\n  connector: gmail\n  find: [mcp__g__search]\n  send: mcp__g__reply\n  undo_secs: 30\n  instructions: Reply.\n",
        );
    })
    .await;
    telegram_on(&h).await;
    let d = propose(&h, "reply", "Re: x", "text").await;
    until(|| h.fake.calls("sendMessage").len() == 1).await;
    offer_finished(&h, "telegram", 1).await;
    tg_press(&h, 1, OWNER, OWNER, &tg_buttons(&h.fake.calls("sendMessage")[0])[0].1);
    status_is(&h.e, &d.id, DraftStatus::Sending).await;
    until(|| h.fake.calls("editMessageText").len() == 1).await;
    let hold = h.fake.hold_edits();
    h.e.undo_send(&d.id).await.expect("undone");
    assert!(!h.fake.hold_expired(), "undo waited on the chat");
    hold.notify_one();
    until(|| h.fake.calls("editMessageText").len() == 2).await;
}

/// An undo that comes while the "approved" edit is still going out does not overtake it. In the stand-in an edit
/// takes effect when its response completes and only the first is slow: unless the second is held back until the
/// first is done, the slow "approved" edit finishes last and the message ends saying "approved".
#[tokio::test]
async fn an_undo_while_the_approved_edit_is_still_going_out_ends_with_the_undone_message() {
    let h = harness_with(|r| {
        write(r, "connectors.yaml", "gmail:\n  name: Gmail\n  levels:\n    read: [mcp__g__search]\n    write: [mcp__g__reply]\n");
        write(
            r,
            "actions.yaml",
            "reply:\n  name: Reply\n  type: agent\n  connector: gmail\n  find: [mcp__g__search]\n  send: mcp__g__reply\n  undo_secs: 30\n  instructions: Reply.\n",
        );
    })
    .await;
    telegram_on(&h).await;
    let d = propose(&h, "reply", "Re: x", "text").await;
    until(|| h.fake.calls("sendMessage").len() == 1).await;
    offer_finished(&h, "telegram", 1).await;
    h.fake.set(|s| {
        s.slow_ms = 1200;
        s.slow_first = true;
    });
    tg_press(&h, 1, OWNER, OWNER, &tg_buttons(&h.fake.calls("sendMessage")[0])[0].1);
    status_is(&h.e, &d.id, DraftStatus::Sending).await;
    until(|| h.fake.calls("editMessageText").len() == 1).await; // the "approved" edit is in flight, slowly
    assert_eq!(h.e.store().decided_via(&d.id).await.expect("via"), Some(Via::Telegram), "recorded before the edit goes out");
    h.e.undo_send(&d.id).await.expect("undone");
    assert_eq!(h.e.store().decided_via(&d.id).await.expect("via"), None, "cleared at once");
    until(|| h.fake.calls("editMessageText").len() == 2).await;
    let edits = h.fake.calls("editMessageText");
    let (first, second) = (edits[0].body["text"].as_str().unwrap_or_default(), edits[1].body["text"].as_str().unwrap_or_default());
    assert!(first.contains("approved in Telegram") && second.contains("undone in Hangar"), "{first} / {second}");
    assert!(
        edits[1].at.duration_since(edits[0].at) >= Duration::from_millis(1100),
        "the undone edit was held back until the approved one was done: {:?}",
        edits[1].at.duration_since(edits[0].at)
    );
    tokio::time::sleep(Duration::from_millis(400)).await;
    let message = edits[0].body["message_id"].as_i64().expect("message").to_string();
    assert!(
        h.fake.final_text(&message).is_some_and(|t| t.contains("undone in Hangar")),
        "the message ends as {:?}",
        h.fake.final_text(&message)
    );
    assert_eq!(h.fake.calls("editMessageText").len(), 2, "and nothing after it");
}

/// #50: folding or delaying a notification never resends or reuses a one-time button. During quiet hours
/// no button is minted (neither for the alert nor when a checked reply is offered); when they end the
/// draft is offered fresh, once, however many passes run, and the folded message carries no button.
#[tokio::test]
async fn quiet_hours_mint_no_button_and_their_end_offers_the_draft_fresh_exactly_once() {
    use chrono::Duration as Dur;
    let h = harness().await;
    telegram_on(&h).await;
    h.e.set_alert_channel(
        ChannelKind::Telegram,
        Some(Secret::Telegram { token: TOKEN.into(), chat: OWNER.into() }),
        vec![Kind::RunFailed, Kind::Approval],
    )
    .await
    .expect("kinds");
    h.e.set_alert_quiet(Some(ChannelKind::Telegram), hangar_engine::quiet::window_around(h.clock.local(), Dur::hours(1), Dur::hours(1)))
        .await
        .expect("quiet");
    let d = propose(&h, "reply", "Re: x", "text").await;
    until(|| {
        let e = h.e.clone();
        futures::executor::block_on(async move { e.store().quiet_waiting(ChannelKind::Telegram).await.unwrap_or(0) }) == 1
    })
    .await;
    assert!(h.e.store().offers_for(&d.id).await.expect("offers").is_empty(), "no button during quiet hours");
    assert!(h.fake.calls("sendMessage").is_empty());
    // A reply Hangar has now checked is not offered either.
    h.e.offer_checked(&d.id).await;
    assert!(h.e.store().offers_for(&d.id).await.expect("offers").is_empty());
    // The hours end: the draft is offered fresh, and what was held is not also sent as a plain message.
    let n = h.e.send_digests_at(h.clock.local() + Dur::hours(3)).await;
    assert_eq!(n, 0, "the offer is the notification: nothing folded is sent: {:?}", h.sender.requests());
    offers_posted(&h.e, &d.id, 1).await;
    let calls = h.fake.calls("sendMessage");
    assert_eq!(calls.len(), 1);
    let first = tg_buttons(&calls[0]);
    assert!(first.len() >= 2, "approve and reject: one set of buttons");
    assert!(h.sender.requests().is_empty(), "no plain folded message for a draft that is offered");
    // Passing again (or the checked offer) mints nothing new: never two live buttons for one draft.
    assert_eq!(h.e.send_digests_at(h.clock.local() + Dur::hours(4)).await, 0);
    h.e.offer_checked(&d.id).await;
    assert_eq!(h.e.store().offers_for(&d.id).await.expect("offers").len(), 1);
    assert_eq!(h.fake.calls("sendMessage").len(), 1);
    assert_eq!(h.e.store().quiet_waiting(ChannelKind::Telegram).await.expect("none"), 0);
}

/// OUT-F01: a draft the owner snoozed is never offered a button: not when quiet hours end, not when a checked
/// reply is offered. Bringing it back offers it, once.
#[tokio::test]
async fn a_snoozed_draft_is_not_offered_until_it_is_brought_back() {
    use chrono::Duration as Dur;
    use hangar_engine::snooze::SnoozeFor;
    let h = harness().await;
    telegram_on(&h).await;
    h.e.set_alert_channel(
        ChannelKind::Telegram,
        Some(Secret::Telegram { token: TOKEN.into(), chat: OWNER.into() }),
        vec![Kind::RunFailed, Kind::Approval],
    )
    .await
    .expect("kinds");
    h.e.set_alert_quiet(Some(ChannelKind::Telegram), hangar_engine::quiet::window_around(h.clock.local(), Dur::hours(1), Dur::hours(1)))
        .await
        .expect("quiet");
    let d = propose(&h, "reply", "Re: x", "text").await;
    until(|| {
        let e = h.e.clone();
        futures::executor::block_on(async move { e.store().quiet_waiting(ChannelKind::Telegram).await.unwrap_or(0) }) == 1
    })
    .await;
    h.e.snooze("draft", &d.id, SnoozeFor::Preset("3h".into()), false).await.expect("snoozed");
    // The hours end and a checked reply is offered: the snooze keeps both from minting a button, and the
    // held alert (about a draft that is away) is dropped, so nothing is sent at all.
    assert_eq!(h.e.send_digests_at(h.clock.local() + Dur::hours(3)).await, 0);
    h.e.offer_checked(&d.id).await;
    assert!(h.e.store().offers_for(&d.id).await.expect("offers").is_empty(), "no button for a snoozed draft");
    assert!(h.fake.calls("sendMessage").is_empty() && h.sender.requests().is_empty());
    // Brought back (and the hours are over for good), it is offered, once.
    h.e.set_alert_quiet(Some(ChannelKind::Telegram), hangar_core::alerts::Quiet::default()).await.expect("no quiet");
    h.e.unsnooze("draft", &d.id).await.expect("back");
    h.e.offer_checked(&d.id).await;
    offers_posted(&h.e, &d.id, 1).await;
    h.e.offer_checked(&d.id).await;
    assert_eq!(h.e.store().offers_for(&d.id).await.expect("offers").len(), 1);
}

// ---- two engines on one home (#63) -------------------------------------------------------

/// Two engines on ONE home: the same database file, as `hangar run` beside `hangar serve` would be. Each
/// has its own memory, so nothing in a process can decide for the other.
async fn two_engines() -> (H, Engine) {
    let fake = Fake::start().await;
    let home = tempfile::tempdir().expect("tempdir");
    let r = home.path();
    write(r, "hangar.yaml", "notifications: false\nclaude_binary: sh\n");
    write(r, "actions.yaml", "reply:\n  name: Reply\n  type: manual\n");
    write(r, "automations/vote/automation.yaml", "name: Vote\ninputs: [{ name: rc, required: true }]\npermissions: { default: approve }\n");
    let exec = ScriptedExecutor::new();
    let sender = RecordingSender::answering(200);
    let build = |exec: &ScriptedExecutor| {
        Engine::builder(r)
            .executors(Executors::default().with("claude", Arc::new(exec.clone())))
            .notifier(Arc::new(RecordingNotifier::default()))
            .alert_sender(Arc::new(sender.clone()))
            .chat_kit(ChatKit::local(&fake.http, &fake.http, resolver()))
            .build()
            .expect("engine")
    };
    let a = build(&exec);
    a.set_alert_channel(ChannelKind::Telegram, Some(Secret::Telegram { token: TOKEN.into(), chat: OWNER.into() }), vec![Kind::RunFailed])
        .await
        .expect("channel");
    a.set_alert_interactive(ChannelKind::Telegram, OWNER.into(), None, None, None).await.expect("interactive");
    // The second one starts after the channel is set up, as a second process would.
    let b = build(&ScriptedExecutor::new());
    let sender2 = sender.clone();
    (H { home, e: a, exec, fake, sender: sender2, notifier: RecordingNotifier::default(), clock: hangar_engine::Clock::system() }, b)
}

fn one_draft() -> Value {
    json!({ "summary": "s", "drafts": [{ "action": "reply", "subject": "Re: x", "body": "+1", "rationale": "r" }] })
}

async fn started(h: &H) -> String {
    h.exec.push_json(one_draft());
    h.e.start_run("vote", StartRun::manual(json!({ "rc": "1" }).as_object().cloned().unwrap_or_default())).await.expect("starts").id
}

async fn draft_of(e: &Engine, run_id: &str) -> Draft {
    for _ in 0..3000 {
        if let Some(d) =
            e.store().list_drafts(DraftFilter { run_id: Some(run_id.to_string()), ..Default::default() }).await.expect("drafts").pop()
        {
            return d;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("no draft");
}

/// The first engine claims the offer and is held inside its post; the second asks to offer the same draft
/// in the middle of it and must not post at all. Nothing sleeps: the stand-in says when the post arrived.
#[tokio::test]
async fn two_engines_on_one_home_racing_the_same_offer_post_it_once() {
    let (h, b) = two_engines().await;
    let (arrived, release) = (Arc::new(tokio::sync::Notify::new()), Arc::new(tokio::sync::Notify::new()));
    h.fake.set(|s| s.send_gate = Some((arrived.clone(), release.clone())));
    let run_id = started(&h).await;
    // The first post is on the wire, held there: its offer row is claimed.
    arrives(&arrived).await;
    let d = draft_of(&h.e, &run_id).await;
    b.offer_checked(&d.id).await;
    assert_eq!(h.fake.calls("sendMessage").len(), 1, "the second engine lost the claim and posted nothing");
    release.notify_one();
    offers_posted(&h.e, &d.id, 1).await;
    // Both engines now see it as offered, and neither posts again.
    b.offer_checked(&d.id).await;
    h.e.offer_checked(&d.id).await;
    assert_eq!(h.fake.calls("sendMessage").len(), 1);
    assert_eq!(h.e.store().offers_for(&d.id).await.expect("offers").iter().filter(|o| o.state == "open").count(), 1);
    drop(h.sender);
}

/// A post that fails gives the claim back: the other engine's next try posts, and once.
#[tokio::test]
async fn a_failed_post_releases_the_claim_so_the_other_engine_can_offer() {
    let (h, b) = two_engines().await;
    h.fake.set_down(true);
    let run_id = started(&h).await;
    let d = draft_of(&h.e, &run_id).await;
    until(|| !h.fake.calls("sendMessage").is_empty()).await;
    // The failed post is released (the drop follows the failed answer).
    for _ in 0..3000 {
        if h.e.store().offers_for(&d.id).await.expect("offers").is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(h.e.store().offers_for(&d.id).await.expect("offers").is_empty(), "a failed post leaves no claim behind");
    // The fallback follows the release; wait for it rather than assume it has happened.
    until(|| !h.sender.requests().is_empty()).await;
    assert_eq!(h.sender.requests().len(), 1, "the alert's own failed offer fell back to the plain alert, once");
    h.fake.set_down(false);
    // The owner was told by the plain alert: the one record says so, and a chat that recovers is not sent a second message.
    b.offer_checked(&d.id).await;
    b.offer_checked(&d.id).await;
    assert!(h.e.store().offers_for(&d.id).await.expect("offers").is_empty());
    assert_eq!(h.fake.calls("sendMessage").len(), 1, "only the failed try: the notification was the plain alert");
}

/// An offer past its expiry that nobody swept yet, and a fresh message claimed by a process that died before it posted,
/// do not hold the draft's buttons for ever: the next offer retires the one, and the sweep closes the other.
#[tokio::test]
async fn an_expired_or_abandoned_claim_does_not_block_a_new_offer() {
    let (h, b) = two_engines().await;
    let run_id = started(&h).await;
    let d = draft_of(&h.e, &run_id).await;
    offers_posted(&h.e, &d.id, 1).await;
    let sends = || h.fake.calls("sendMessage").len();
    assert_eq!(sends(), 1);
    // Expired, not swept: still open in the table.
    h.e.store().age_offers(25).await.expect("aged");
    b.offer_checked(&d.id).await;
    until(|| sends() == 2).await;
    offer_finished(&h, "telegram", 2).await;
    let open =
        || async { h.e.store().offers_for(&d.id).await.expect("offers").into_iter().filter(|o| o.state == "open").collect::<Vec<_>>() };
    assert_eq!(open().await.len(), 1, "the expired one was retired");
    // A claim with no message that is still young holds: its process may be posting.
    let claim = open().await.remove(0);
    h.e.store().set_offer_message(&claim.id, "").await.expect("unposted");
    b.offer_checked(&d.id).await;
    assert_eq!(sends(), 2);
    // Old enough, its poster is gone: another offer still loses to it until the sweep closes it (a fresh message owes no
    // notification: the alert's own row says it was offered), and then the draft can be offered again.
    h.e.store().age_offers(1).await.expect("aged");
    b.offer_checked(&d.id).await;
    assert_eq!(sends(), 2, "an abandoned claim still holds until it is swept");
    let plain = h.sender.requests().len();
    h.e.remote_upkeep().await;
    assert_eq!(h.sender.requests().len(), plain, "nothing is delivered for a fresh message that never posted");
    // The draft still waits, so the sweep that closed the dead message makes a fresh one at once, with live buttons.
    until(|| sends() == 3).await;
    offer_finished(&h, "telegram", 3).await;
    b.offer_checked(&d.id).await;
    assert_eq!(sends(), 3, "once");
    let now_open = open().await;
    assert_eq!(now_open.len(), 1);
    assert_ne!(now_open[0].id, claim.id);
}

fn an_unposted_offer(draft_id: &str) -> hangar_store::Offer {
    let long_ago = chrono::Utc::now() - chrono::Duration::minutes(10);
    hangar_store::Offer {
        id: "dead".into(),
        draft_id: draft_id.to_string(),
        channel: ChannelKind::Telegram,
        text_hash: "h".into(),
        chat: OWNER.into(),
        message_ref: String::new(),
        created_at: long_ago,
        expires_at: long_ago + chrono::Duration::hours(24),
        state: "open".into(),
        decided_via: None,
        config: "c".into(),
        retiring: false,
    }
}

/// The holder died after it claimed the notification and before it posted: the row of the one record is `offering`, held by a
/// process that is gone, since long ago. `alert_id` is the alert's, or `draft:<id>` for a draft whose alert was never recorded.
async fn dead_holders_claim(h: &H, alert_id: &str) {
    let row = hangar_store::Delivery {
        id: "dead".into(),
        alert_id: alert_id.to_string(),
        channel: ChannelKind::Telegram,
        kind: Kind::Approval,
        state: "offering".into(),
        attempts: 0,
        code: 0,
        at: chrono::Utc::now(),
        next_try: None,
        automation: None,
    };
    assert!(matches!(h.e.store().open_slot(row, "dead-holder", false).await.expect("claimed"), hangar_store::Slot::Won(_)));
    h.e.store().age_claims(30).await.expect("aged");
}

async fn approval_alert_id(h: &H, draft_id: &str) -> String {
    h.e.store().approval_alert_of(draft_id).await.expect("read").expect("an approval alert was recorded").id
}

/// Until the notification's row of the alert is in `want`.
async fn row_becomes(h: &H, alert_id: &str, want: &str) {
    for _ in 0..3000 {
        if row_state(h, alert_id).await == want {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the row of alert {alert_id} never became {want}");
}

async fn row_state(h: &H, alert_id: &str) -> String {
    h.e.store().notification(alert_id, ChannelKind::Telegram).await.expect("read").map(|n| n.delivery.state).unwrap_or_default()
}

/// The holder died after it claimed and before it posted: the others lose to its claim and deliver nothing,
/// and the sweep (start-up and every tick) takes the claim over and delivers the plain alert, once.
#[tokio::test]
async fn a_holder_that_died_after_claiming_is_finished_by_the_sweep_exactly_once() {
    let (h, b, d) = unoffered_draft_with_chat_set_up().await;
    let alert = approval_alert_id(&h, &d.id).await;
    dead_holders_claim(&h, &alert).await;
    b.offer_checked(&d.id).await;
    assert!(h.fake.calls("sendMessage").is_empty(), "the claim is held: nothing posted");
    assert!(h.sender.requests().is_empty(), "and nothing delivered: that is the sweep's");
    // Two sweepers at once (two processes): one wins the claim.
    tokio::join!(h.e.remote_upkeep(), b.remote_upkeep());
    assert_eq!(h.sender.requests().len(), 1, "the plain alert went, once: {:?}", h.sender.requests());
    h.e.remote_upkeep().await;
    assert_eq!(h.sender.requests().len(), 1);
    assert_eq!(row_state(&h, &alert).await, "sent");
}

/// Two failing posts in a row (either engine) give one plain alert, not two.
#[tokio::test]
async fn two_failing_posts_give_one_plain_alert() {
    let (h, b, d) = unoffered_draft_with_chat_set_up().await;
    h.fake.set_down(true);
    b.offer_checked(&d.id).await;
    h.e.offer_checked(&d.id).await;
    assert_eq!(
        h.fake.calls("sendMessage").len(),
        1,
        "the first claim tried, failed and delivered the plain alert; the second finds it told"
    );
    assert_eq!(h.sender.requests().len(), 1, "{:?}", h.sender.requests());
}

/// A held row released while the delivery check holds the claim: the release does not touch a row it did not claim, so the
/// draft is told once the check lets go of it. The check's post then fails, it gives the row back to the hold it took it
/// from, and the next pass offers it, once. Nothing is lost, and nothing goes twice.
#[tokio::test]
async fn a_hold_released_against_a_failing_delivery_check_loses_nothing() {
    use chrono::Duration as Dur;
    let h = harness().await;
    telegram_on(&h).await;
    h.e.set_alert_channel(
        ChannelKind::Telegram,
        Some(Secret::Telegram { token: TOKEN.into(), chat: OWNER.into() }),
        vec![Kind::RunFailed, Kind::Approval],
    )
    .await
    .expect("kinds");
    h.e.set_alert_quiet(Some(ChannelKind::Telegram), hangar_engine::quiet::window_around(h.clock.local(), Dur::hours(1), Dur::hours(1)))
        .await
        .expect("quiet");
    let d = propose(&h, "reply", "Re: x", "text").await;
    until(|| {
        let e = h.e.clone();
        futures::executor::block_on(async move { e.store().quiet_waiting(ChannelKind::Telegram).await.unwrap_or(0) }) == 1
    })
    .await;
    // The window is lifted for the check (its offer is made), while the alert's row is still held.
    h.e.set_alert_quiet(Some(ChannelKind::Telegram), Default::default()).await.expect("lifted");
    let (arrived, release) = (Arc::new(tokio::sync::Notify::new()), Arc::new(tokio::sync::Notify::new()));
    h.fake.set(|s| {
        s.send_gate = Some((arrived.clone(), release.clone()));
        s.fail_gated = true;
    });
    let holder = {
        let (e, id) = (h.e.clone(), d.id.clone());
        tokio::spawn(async move { e.offer_checked(&id).await })
    };
    arrives(&arrived).await;
    h.e.set_alert_quiet(Some(ChannelKind::Telegram), hangar_engine::quiet::window_around(h.clock.local(), Dur::hours(1), Dur::hours(1)))
        .await
        .expect("window back");
    let n = h.e.send_digests_at(h.clock.local() + Dur::hours(3)).await;
    assert_eq!(n, 0, "the release lost the claim: the row is the check's, and nothing is sent for it");
    assert!(h.sender.requests().is_empty());
    release.notify_one();
    holder.await.expect("holder");
    assert!(h.sender.requests().is_empty(), "the check gave the row back to its hold, delivering nothing");
    let n = h.e.send_digests_at(h.clock.local() + Dur::hours(3)).await;
    assert_eq!(n, 0, "the next pass offers it: the offer is the notification, so nothing folded is sent");
    offers_posted(&h.e, &d.id, 1).await;
    assert_eq!(h.fake.calls("sendMessage").len(), 2, "the check's refused post, and the one offer that told the owner");
    assert!(h.sender.requests().is_empty(), "no plain message besides it");
}

/// A draft made while no chat carried approvals, so no offer was tried and its approval alert reached no
/// channel; then the chat is set up on both engines.
async fn unoffered_draft_with_chat_set_up() -> (H, Engine, Draft) {
    let fake = Fake::start().await;
    let home = tempfile::tempdir().expect("tempdir");
    let r = home.path();
    write(r, "hangar.yaml", "notifications: false\nclaude_binary: sh\n");
    write(r, "actions.yaml", "reply:\n  name: Reply\n  type: manual\n");
    write(r, "automations/vote/automation.yaml", "name: Vote\ninputs: [{ name: rc, required: true }]\npermissions: { default: approve }\n");
    let exec = ScriptedExecutor::new();
    let sender = RecordingSender::answering(200);
    let notifier = RecordingNotifier::default();
    let (root, http) = (r.to_path_buf(), fake.http.clone());
    let build = |exec: &ScriptedExecutor| {
        Engine::builder(&root)
            .executors(Executors::default().with("claude", Arc::new(exec.clone())))
            .notifier(Arc::new(notifier.clone()))
            .alert_sender(Arc::new(sender.clone()))
            .chat_kit(ChatKit::local(&http, &http, resolver()))
            .build()
            .expect("engine")
    };
    let a = build(&exec);
    let h = H { home, e: a, exec, fake, sender: sender.clone(), notifier: notifier.clone(), clock: hangar_engine::Clock::system() };
    let run_id = started(&h).await;
    let d = draft_of(&h.e, &run_id).await;
    for _ in 0..3000 {
        if h.e
            .store()
            .list_alerts(Some(Kind::Approval), None, 5)
            .await
            .expect("alerts")
            .iter()
            .any(|a| a.link.as_deref() == Some(&format!("inbox/{}", d.id)))
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    h.e.set_alert_channel(
        ChannelKind::Telegram,
        Some(Secret::Telegram { token: TOKEN.into(), chat: OWNER.into() }),
        vec![Kind::RunFailed, Kind::Approval],
    )
    .await
    .expect("channel");
    h.e.set_alert_interactive(ChannelKind::Telegram, OWNER.into(), None, None, None).await.expect("interactive");
    let b = build(&ScriptedExecutor::new());
    (h, b, d)
}

/// Whoever holds the claim owns the outcome. The holder's post is refused by the chat while another caller
/// (in this engine, or in the other one on the home) tries the same offer: the loser posts and delivers
/// nothing, and the holder, which alone knows its post failed, delivers the plain alert, once.
#[tokio::test]
async fn the_claim_holder_delivers_the_plain_alert_when_its_post_fails_in_one_engine() {
    let (h, _b, d) = unoffered_draft_with_chat_set_up().await;
    let (arrived, release) = (Arc::new(tokio::sync::Notify::new()), Arc::new(tokio::sync::Notify::new()));
    h.fake.set(|s| {
        s.send_gate = Some((arrived.clone(), release.clone()));
        s.fail_gated = true;
    });
    assert!(h.sender.requests().is_empty());
    let holder = {
        let (e, id) = (h.e.clone(), d.id.clone());
        tokio::spawn(async move { e.offer_checked(&id).await })
    };
    arrives(&arrived).await;
    h.e.offer_checked(&d.id).await;
    assert!(h.sender.requests().is_empty(), "the loser delivers nothing: the holder has not failed yet");
    release.notify_one();
    holder.await.expect("holder");
    assert_eq!(h.fake.calls("sendMessage").len(), 1, "one post, the refused one");
    assert_eq!(h.sender.requests().len(), 1, "the holder delivered the plain alert, once: {:?}", h.sender.requests());
    assert!(h.e.store().offers_for(&d.id).await.expect("offers").is_empty(), "the claim was released");
}

#[tokio::test]
async fn the_claim_holder_delivers_the_plain_alert_when_its_post_fails_across_two_engines() {
    let (h, b, d) = unoffered_draft_with_chat_set_up().await;
    let (arrived, release) = (Arc::new(tokio::sync::Notify::new()), Arc::new(tokio::sync::Notify::new()));
    h.fake.set(|s| {
        s.send_gate = Some((arrived.clone(), release.clone()));
        s.fail_gated = true;
    });
    let holder = {
        let (e, id) = (b.clone(), d.id.clone());
        tokio::spawn(async move { e.offer_checked(&id).await })
    };
    arrives(&arrived).await;
    h.e.offer_checked(&d.id).await;
    assert!(h.sender.requests().is_empty());
    release.notify_one();
    holder.await.expect("holder");
    assert_eq!(h.fake.calls("sendMessage").len(), 1);
    assert_eq!(h.sender.requests().len(), 1, "exactly one plain alert: {:?}", h.sender.requests());
}

/// The plain alert that already went (the draft was still being checked when it was raised) is not sent a
/// second time because a later offer failed.
#[tokio::test]
async fn a_failed_later_offer_sends_nothing_more_when_the_plain_alert_already_went() {
    let (h, _b, d) = unoffered_draft_with_chat_set_up().await;
    let alert = h.e.store().list_alerts(Some(Kind::Approval), None, 5).await.expect("alerts").remove(0);
    h.e.store()
        .add_delivery(hangar_store::Delivery {
            id: "x".into(),
            alert_id: alert.id,
            channel: ChannelKind::Telegram,
            kind: Kind::Approval,
            state: "sent".into(),
            attempts: 1,
            code: 200,
            at: chrono::Utc::now(),
            next_try: None,
            automation: None,
        })
        .await
        .expect("delivery");
    h.fake.set_down(true);
    h.e.offer_checked(&d.id).await;
    assert!(h.sender.requests().is_empty(), "{:?}", h.sender.requests());
}

/// The hours end, the offer's post is refused: the held row stays in the folded message, so it is told.
#[tokio::test]
async fn a_released_hold_whose_offer_fails_is_still_delivered_in_the_folded_message() {
    use chrono::Duration as Dur;
    let h = harness().await;
    telegram_on(&h).await;
    h.e.set_alert_channel(
        ChannelKind::Telegram,
        Some(Secret::Telegram { token: TOKEN.into(), chat: OWNER.into() }),
        vec![Kind::RunFailed, Kind::Approval],
    )
    .await
    .expect("kinds");
    h.e.set_alert_quiet(Some(ChannelKind::Telegram), hangar_engine::quiet::window_around(h.clock.local(), Dur::hours(1), Dur::hours(1)))
        .await
        .expect("quiet");
    let d = propose(&h, "reply", "Re: x", "text").await;
    until(|| {
        let e = h.e.clone();
        futures::executor::block_on(async move { e.store().quiet_waiting(ChannelKind::Telegram).await.unwrap_or(0) }) == 1
    })
    .await;
    h.fake.set_down(true);
    let n = h.e.send_digests_at(h.clock.local() + Dur::hours(3)).await;
    assert_eq!(n, 1, "the folded message went: {:?}", h.sender.requests());
    assert!(h.e.store().offers_for(&d.id).await.expect("offers").is_empty());
}

fn told_this_mac(h: &H) -> usize {
    h.notifier.sent.lock().expect("lock").iter().filter(|(t, _)| t == "A draft waits for you").count()
}

/// The owner turned decisions off in the chat while the claim sat there unposted: the channel still exists,
/// so the sweep sends the plain alert there (turning decisions off never retires the claim and loses it).
#[tokio::test]
async fn a_dead_claim_in_a_chat_turned_back_to_plain_alerts_is_finished_there() {
    let (h, _b, d) = unoffered_draft_with_chat_set_up().await;
    let alert = approval_alert_id(&h, &d.id).await;
    dead_holders_claim(&h, &alert).await;
    h.e.remove_alert_interactive(ChannelKind::Telegram).await.expect("turned off");
    assert_eq!(row_state(&h, &alert).await, "offering", "an unposted claim is not retired by it");
    h.e.remote_upkeep().await;
    assert_eq!(h.sender.requests().len(), 1, "{:?}", h.sender.requests());
    assert_eq!(told_this_mac(&h), 0);
    assert_eq!(row_state(&h, &alert).await, "sent");
}

/// The channel is gone altogether: this Mac is told instead, never nobody.
#[tokio::test]
async fn a_dead_claim_in_a_removed_channel_tells_this_mac() {
    let (h, _b, d) = unoffered_draft_with_chat_set_up().await;
    let alert = approval_alert_id(&h, &d.id).await;
    dead_holders_claim(&h, &alert).await;
    h.e.remove_alert_channel(ChannelKind::Telegram).await.expect("removed");
    // The removal leaves a claim alone (its holder or the sweep finishes it), so the owner is told even though the channel is gone.
    h.e.remote_upkeep().await;
    assert!(h.sender.requests().is_empty());
    assert_eq!(told_this_mac(&h), 1);
    h.e.remote_upkeep().await;
    assert_eq!(told_this_mac(&h), 1, "once: the claim was taken");
}

/// An alert that was never recorded leaves nothing to send to the channel: this Mac is told.
#[tokio::test]
async fn a_dead_claim_whose_alert_was_never_recorded_tells_this_mac() {
    let (h, _b, d) = unoffered_draft_with_chat_set_up().await;
    let mut lone = h.e.store().get_draft(&d.id).await.expect("draft");
    lone.id = "no-alert".into();
    h.e.store().save_draft(lone).await.expect("saved");
    dead_holders_claim(&h, "draft:no-alert").await;
    h.e.remote_upkeep().await;
    assert!(h.sender.requests().is_empty());
    assert_eq!(told_this_mac(&h), 1);
    assert_eq!(row_state(&h, "draft:no-alert").await, "dropped");
}

/// A draft decided meanwhile is waiting for nobody: the sweep closes the claim and tells no one. An offer of a
/// draft that is no longer waiting posts nothing either.
#[tokio::test]
async fn a_decided_draft_is_neither_swept_nor_offered() {
    let (h, _b, d) = unoffered_draft_with_chat_set_up().await;
    let alert = approval_alert_id(&h, &d.id).await;
    dead_holders_claim(&h, &alert).await;
    // Decided in the store directly: a decision through the engine would close the claim first, and the
    // sweep's own check of the draft would never be reached.
    let mut decided = h.e.store().get_draft(&d.id).await.expect("draft");
    decided.status = hangar_core::enums::DraftStatus::Rejected;
    h.e.store().save_draft(decided).await.expect("rejected");
    h.e.remote_upkeep().await;
    assert!(h.sender.requests().is_empty(), "{:?}", h.sender.requests());
    assert_eq!(told_this_mac(&h), 0);
    assert_eq!(row_state(&h, &alert).await, "dropped");
    h.e.offer_checked(&d.id).await;
    assert!(h.fake.calls("sendMessage").is_empty());
}

/// The bot is changed (the same chat) while an offer is being posted: the post goes through the old bot and
/// fills in its message, but its buttons cannot be answered by the new one. It must not pass for the live
/// offer: the next offer makes a fresh one instead of reporting the draft as offered.
#[tokio::test]
async fn a_bot_changed_while_an_offer_is_in_flight_does_not_leave_a_live_looking_offer() {
    let (h, _b, d) = unoffered_draft_with_chat_set_up().await;
    let (arrived, release) = (Arc::new(tokio::sync::Notify::new()), Arc::new(tokio::sync::Notify::new()));
    h.fake.set(|s| s.send_gate = Some((arrived.clone(), release.clone())));
    let holder = {
        let (e, id) = (h.e.clone(), d.id.clone());
        tokio::spawn(async move { e.offer_checked(&id).await })
    };
    arrives(&arrived).await;
    let new_token = TOKEN.replace("AAEabc", "AAEzzz");
    assert_ne!(new_token, TOKEN);
    h.e.set_alert_channel(
        ChannelKind::Telegram,
        Some(Secret::Telegram { token: new_token.clone(), chat: OWNER.into() }),
        vec![Kind::RunFailed, Kind::Approval],
    )
    .await
    .expect("a new bot, the same chat");
    release.notify_one();
    holder.await.expect("holder");
    // The holder retired its own message with the bot it posted with, and offered again under the new one.
    let sends = h.fake.calls("sendMessage");
    assert_eq!(sends.len(), 2, "the old bot's post and the fresh one");
    assert!(sends[0].path.contains(TOKEN), "the first went through the old bot: {}", sends[0].path);
    assert!(sends[1].path.contains(&new_token) && !sends[1].path.contains(TOKEN), "the fresh one through the new: {}", sends[1].path);
    let edits = h.fake.calls("editMessageText");
    assert_eq!(edits.len(), 1);
    assert!(edits[0].path.contains(TOKEN), "the old message was edited through the old bot, the only one that can: {}", edits[0].path);
    assert!(edits[0].body["text"].as_str().unwrap_or_default().contains("channel changed"));
    let open: Vec<_> = h.e.store().offers_for(&d.id).await.expect("offers").into_iter().filter(|o| o.state == "open").collect();
    assert_eq!(open.len(), 1, "one live offer, the fresh one");
    // And it is the shortcut now.
    h.e.offer_checked(&d.id).await;
    assert_eq!(h.fake.calls("sendMessage").len(), 2);
}

/// The Inbox says "offered in" only for buttons that can be answered: not an offer under another bot, nor one
/// past its expiry.
#[tokio::test]
async fn the_inbox_lists_only_live_offers_as_offered() {
    let (h, _b, d) = unoffered_draft_with_chat_set_up().await;
    let view = || async { h.e.remote_view(&h.e.store().get_draft(&d.id).await.expect("draft")).await.offered_on };
    h.e.store().add_offer(an_unposted_offer(&d.id), vec![]).await.expect("an offer of another configuration");
    assert!(view().await.is_empty(), "made under a bot this channel is not set up with");
    h.e.store().drop_offer("dead").await.expect("released");
    h.e.offer_checked(&d.id).await;
    assert_eq!(view().await, [ChannelKind::Telegram]);
    h.e.store().age_offers(25).await.expect("aged");
    assert!(view().await.is_empty(), "past its expiry, not yet swept");
}

// ---- send unless you stop it (#75) -------------------------------------------------------------

/// A home whose `log` action is carried out by a command and has a countdown, on a clock the test moves.
async fn countdown_home() -> H {
    countdown_home_with("30m").await
}

/// [`countdown_home`] with the entry's delay as given.
async fn countdown_home_with(delay: &str) -> H {
    harness_clock(|r| countdown_files(r, delay), hangar_engine::Clock::manual()).await
}

/// What a home needs for the `log` action to count down after `delay`.
fn countdown_files(r: &Path, delay: &str) {
    let entry = format!(
        "name: Vote\ninputs: [{{ name: rc, required: true }}]\npermissions: {{ default: approve }}\nsend_after:\n  log: {{ delay: {delay}, contract: {{ targets: [\"example/lumen#7\"] }} }}\n"
    );
    write(r, "connectors.yaml", "gmail:\n  name: Gmail\n  levels:\n    read: [mcp__g__search]\n    write: [mcp__g__reply]\n");
    write(
        r,
        "actions.yaml",
        "log:\n  name: Log\n  type: agent\n  connector: gmail\n  send: mcp__g__reply\n  destination: [thread_id]\n  undo_secs: 3600\n  instructions: Reply.\n",
    );
    write(r, "automations/vote/automation.yaml", &entry);
}

/// A draft that already went to the same place, so the place is known.
async fn earlier_log(h: &H) {
    use hangar_core::enums::{Closure, Policy, RunStatus, TriggerKind};
    let now = h.clock.now();
    let run = hangar_core::model::Run {
        id: hangar_core::model::new_id(),
        automation_id: "vote".into(),
        case_id: None,
        trigger: TriggerKind::Manual,
        title: "Earlier".into(),
        status: RunStatus::Succeeded,
        closure: Closure::Closed,
        summary: None,
        error: None,
        inputs: json!({}),
        event: None,
        findings: vec![],
        cost_usd: None,
        agent: None,
        model: None,
        tokens: None,
        steps: vec![],
        deadline: None,
        context: Default::default(),
        created_at: now,
        started_at: Some(now),
        finished_at: Some(now),
        kind: hangar_core::model::RunKind::Real,
        eval: None,
        stop: None,
    };
    h.e.store().save_run(run.clone()).await.expect("run");
    let d = Draft {
        id: hangar_core::model::new_id(),
        run_id: run.id,
        automation_id: "vote".into(),
        action: "log".into(),
        target: Some("example/lumen#7".into()),
        subject: Some("Earlier".into()),
        body: "earlier".into(),
        rationale: None,
        policy: Policy::Approve,
        status: DraftStatus::Sent,
        outcome: None,
        created_at: now,
        decided_at: Some(now),
        send_at: None,
        nothing_sent: false,
        changed: vec![],
        delivery: None,
        shadow: false,
        page: None,
    };
    h.e.store().save_draft(d).await.expect("draft");
}

async fn propose_log(h: &H, body: &str) -> Draft {
    earlier_log(h).await;
    h.exec.push_json(
        json!({ "summary": "s", "drafts": [{ "action": "log", "target": "example/lumen#7", "subject": "Digest", "body": body }] }),
    );
    let run =
        h.e.start_run("vote", StartRun::manual(json!({ "rc": "1" }).as_object().cloned().unwrap_or_else(Map::new))).await.expect("starts");
    for _ in 0..3000 {
        let r = h.e.store().get_run(&run.id).await.expect("run");
        if r.status.is_terminal() && !h.e.is_active(&run.id) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    h.e.store().list_drafts(DraftFilter { run_id: Some(run.id), ..Default::default() }).await.expect("drafts").remove(0)
}

async fn until_state(h: &H, id: &str, want: &str) {
    for _ in 0..3000 {
        if h.e.store().countdown(id).await.expect("read").is_some_and(|c| c.state == want) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the countdown of {id} never became {want}");
}

#[tokio::test]
async fn a_draft_with_a_countdown_is_offered_with_a_stop_and_stop_hands_it_back_to_the_owner() {
    let h = countdown_home().await;
    telegram_on(&h).await;
    let d = propose_log(&h, "Digest ready").await;
    until(|| h.fake.calls("sendMessage").len() == 1).await;
    offer_finished(&h, "telegram", 1).await;
    let sent = h.fake.calls("sendMessage").remove(0);
    // The message says what silence does, with Stop first and the decisions beside it.
    let text = sent.body["text"].as_str().unwrap_or_default().to_string();
    assert!(text.contains("Send unless you stop it") && text.contains("30 min") && text.contains("Press Stop"), "{text}");
    let buttons = tg_buttons(&sent);
    assert_eq!(buttons.iter().map(|b| b.0.as_str()).collect::<Vec<_>>(), ["Stop", "Approve", "Reject"]);
    // The chat accepted it: that told the owner, and the countdown began.
    until_state(&h, &d.id, "running").await;
    assert_eq!(h.e.store().countdown(&d.id).await.expect("read").and_then(|c| c.delivered_via).as_deref(), Some("telegram"));
    // Stop in the chat: nothing is decided, the draft waits as any draft does, and the chat gets a fresh offer without a Stop.
    tg_press(&h, 1, OWNER, OWNER, &buttons[0].1);
    until(|| !h.fake.calls("answerCallbackQuery").is_empty()).await;
    assert_eq!(answer_to(&h, "cq1"), "Stopped. It waits for you in Hangar.");
    assert_eq!(h.e.store().get_draft(&d.id).await.expect("draft").status, DraftStatus::Pending);
    assert_eq!(h.e.store().countdown(&d.id).await.expect("read").map(|c| c.state).as_deref(), Some("stopped"));
    until(|| h.fake.calls("sendMessage").len() == 2).await;
    offer_finished(&h, "telegram", 2).await;
    let fresh = h.fake.calls("sendMessage").remove(1);
    assert_eq!(tg_buttons(&fresh).iter().map(|b| b.0.as_str()).collect::<Vec<_>>(), ["Approve", "Reject"]);
    assert!(!fresh.body["text"].as_str().unwrap_or_default().contains("Send unless you stop it"));
    until(|| {
        h.fake.calls("editMessageText").iter().any(|c| c.body["text"].as_str().unwrap_or_default().contains("you stopped the countdown"))
    })
    .await;
    // Pressing a Stop that was used does nothing more.
    tg_press(&h, 2, OWNER, OWNER, &buttons[0].1);
    until(|| h.fake.calls("answerCallbackQuery").len() == 2).await;
    assert!(answer_to(&h, "cq2").starts_with("Already decided"), "{}", answer_to(&h, "cq2"));
}

#[tokio::test]
async fn a_send_nobody_stopped_says_so_in_the_chat_message() {
    let h = countdown_home().await;
    telegram_on(&h).await;
    let d = propose_log(&h, "Digest ready").await;
    until_state(&h, &d.id, "running").await;
    offers_posted(&h.e, &d.id, 1).await;
    // Hangar watches the half hour pass, as its scheduler does.
    let mut sent = 0;
    for _ in 0..60 {
        h.clock.advance(Duration::from_secs(30));
        polled(&h).await;
        sent += h.e.pass_countdowns().await;
    }
    assert_eq!(sent, 1);
    assert_eq!(h.e.store().get_draft(&d.id).await.expect("draft").status, DraftStatus::Sending, "it waits out its undo window");
    until(|| {
        h.fake.calls("editMessageText").iter().any(|c| c.body["text"].as_str().unwrap_or_default().contains("sent, nobody stopped it"))
    })
    .await;
    assert_eq!(h.e.store().decided_via(&d.id).await.expect("via"), Some(Via::Countdown));
    let offer = h.e.store().offers_for(&d.id).await.expect("offers").remove(0);
    assert_eq!(offer.state, "closed");
}

#[tokio::test]
async fn a_stop_pressed_after_the_send_began_is_too_late_and_says_so() {
    let h = countdown_home().await;
    telegram_on(&h).await;
    let d = propose_log(&h, "Digest ready").await;
    until(|| h.fake.calls("sendMessage").len() == 1).await;
    offer_finished(&h, "telegram", 1).await;
    until_state(&h, &d.id, "running").await;
    let stop = tg_buttons(&h.fake.calls("sendMessage").remove(0)).remove(0);
    assert_eq!(stop.0, "Stop");
    h.clock.advance(Duration::from_secs(1800));
    assert!(h.e.store().claim_countdown_fire(&d.id, h.clock.now()).await.expect("the send was claimed"));
    tg_press(&h, 1, OWNER, OWNER, &stop.1);
    until(|| !h.fake.calls("answerCallbackQuery").is_empty()).await;
    assert!(answer_to(&h, "cq1").starts_with("Not stopped: too late to stop it"), "{}", answer_to(&h, "cq1"));
    assert_eq!(h.e.store().get_draft(&d.id).await.expect("draft").status, DraftStatus::Pending);
}

#[tokio::test]
async fn an_offer_with_a_live_countdown_is_replaced_when_its_buttons_would_expire_never_left_with_a_dead_stop() {
    let h = countdown_home().await;
    telegram_on(&h).await;
    let d = propose_log(&h, "Digest ready").await;
    until(|| h.fake.calls("sendMessage").len() == 1).await;
    offer_finished(&h, "telegram", 1).await;
    until_state(&h, &d.id, "running").await;
    offers_posted(&h.e, &d.id, 1).await;
    // The buttons are about to run out. The message says so and a fresh one, with a new Stop, follows.
    h.clock.advance(Duration::from_secs(23 * 3600 + 55 * 60));
    h.e.remote_upkeep().await;
    until(|| h.fake.calls("sendMessage").len() == 2).await;
    offer_finished(&h, "telegram", 2).await;
    let fresh = h.fake.calls("sendMessage").remove(1);
    assert_eq!(tg_buttons(&fresh).iter().map(|b| b.0.as_str()).collect::<Vec<_>>(), ["Stop", "Approve", "Reject"]);
    until(|| {
        h.fake.calls("editMessageText").iter().any(|c| c.body["text"].as_str().unwrap_or_default().contains("a fresh message follows"))
    })
    .await;
    // And the fresh Stop works.
    tg_press(&h, 1, OWNER, OWNER, &tg_buttons(&fresh)[0].1);
    until(|| !h.fake.calls("answerCallbackQuery").is_empty()).await;
    assert_eq!(answer_to(&h, "cq1"), "Stopped. It waits for you in Hangar.");
}

#[tokio::test]
async fn a_message_that_cuts_the_text_off_carries_no_stop_and_starts_nothing_until_the_inbox_shows_all_of_it() {
    let h = countdown_home().await;
    telegram_on(&h).await;
    let long = "word ".repeat(2000);
    let d = propose_log(&h, &long).await;
    until(|| h.fake.calls("sendMessage").len() == 1).await;
    offer_finished(&h, "telegram", 1).await;
    let sent = h.fake.calls("sendMessage").remove(0);
    let text = sent.body["text"].as_str().unwrap_or_default().to_string();
    // The owner read only part of it: no Stop, no countdown note, and nothing counts.
    assert_eq!(tg_buttons(&sent).iter().map(|b| b.0.as_str()).collect::<Vec<_>>(), ["Reject"], "{text}");
    assert!(!text.contains("Send unless you stop it") && !text.contains("Press Stop"), "{text}");
    let c = h.e.store().countdown(&d.id).await.expect("read").expect("a countdown");
    assert_eq!((c.state.as_str(), c.delivered_at), ("awaiting", None));
    for _ in 0..240 {
        h.clock.advance(Duration::from_secs(30));
        h.e.pass_countdowns().await;
    }
    assert_eq!(h.e.store().countdown(&d.id).await.expect("read").map(|c| c.state).as_deref(), Some("awaiting"));
    // Opened in the Inbox, which shows all of it, it starts.
    let draft = h.e.store().get_draft(&d.id).await.expect("draft");
    let seen = h.e.draft_seen(&draft).await;
    assert!(h.e.note_seen_in_inbox(&d.id, &seen).await.expect("opened").started);
}

#[tokio::test]
async fn a_stop_pressed_on_a_countdown_that_was_told_but_could_not_count_yet_ends_it() {
    let h = countdown_home().await;
    telegram_on(&h).await;
    // This computer is in its quiet hours: the chat is told (Telegram has none), and the countdown waits.
    let around = hangar_engine::quiet::window_around(h.clock.local(), chrono::Duration::hours(0), chrono::Duration::hours(3));
    h.e.set_alert_quiet(None, around).await.expect("quiet hours");
    let d = propose_log(&h, "Digest ready").await;
    until(|| h.fake.calls("sendMessage").len() == 1).await;
    offer_finished(&h, "telegram", 1).await;
    let sent = h.fake.calls("sendMessage").remove(0);
    let stop = tg_buttons(&sent).remove(0);
    assert_eq!(stop.0, "Stop");
    let c = h.e.store().countdown(&d.id).await.expect("read").expect("a countdown");
    assert!((c.state.as_str(), c.delivered_at.is_some()) == ("awaiting", true), "{c:?}");
    tg_press(&h, 1, OWNER, OWNER, &stop.1);
    until(|| !h.fake.calls("answerCallbackQuery").is_empty()).await;
    assert_eq!(answer_to(&h, "cq1"), "Stopped. It waits for you in Hangar.");
    assert_eq!(h.e.store().countdown(&d.id).await.expect("read").map(|c| c.state).as_deref(), Some("stopped"));
    // The window ends: nothing is sent.
    for _ in 0..(5 * 120) {
        h.clock.advance(Duration::from_secs(30));
        h.e.pass_countdowns().await;
    }
    assert_eq!(h.e.store().get_draft(&d.id).await.expect("draft").status, DraftStatus::Pending);
}

/// Steps the manual clock `secs` forward the way the scheduler does, a minute at a time, so Hangar is always watching.
async fn watch(h: &H, secs: u64) {
    for _ in 0..secs / 60 {
        h.clock.advance(Duration::from_secs(60));
        polled(h).await;
        h.e.pass_countdowns().await;
    }
}

/// A listener that works polls as time goes by: a Telegram connection has answered a poll since the clock last moved, so a
/// Stop in its chat counts as live (a connection that has not is not trusted with one).
async fn polled(h: &H) {
    let recent = |s: &hangar_engine::remote::ListenerStatus| s.last_ok.is_some_and(|t| t + chrono::Duration::minutes(5) >= h.clock.now());
    if h.e.chat_status(ChannelKind::Telegram).is_none_or(|s| recent(&s)) {
        return;
    }
    until(|| {
        h.e.chat_status(ChannelKind::Telegram).is_some_and(|s| s.state == "listening" && s.last_ok.is_some_and(|t| t >= h.clock.now()))
    })
    .await;
}

#[tokio::test]
async fn an_offer_about_to_expire_stays_open_until_its_replacement_is_posted_and_the_post_is_retried() {
    let h = countdown_home().await;
    telegram_on(&h).await;
    let d = propose_log(&h, "Digest ready").await;
    until(|| h.fake.calls("sendMessage").len() == 1).await;
    offer_finished(&h, "telegram", 1).await;
    until_state(&h, &d.id, "running").await;
    offers_posted(&h.e, &d.id, 1).await;
    let old = h.e.store().offers_for(&d.id).await.expect("offers").remove(0);
    // Its buttons run out in five minutes, and the chat is down: the fresh message cannot be posted.
    h.clock.advance(Duration::from_secs(23 * 3600 + 55 * 60));
    h.fake.set_down(true);
    h.e.remote_upkeep().await;
    let now = h.e.store().offers_for(&d.id).await.expect("offers");
    assert_eq!(now.len(), 1, "the failed claim was released: {now:?}");
    assert!(now[0].id == old.id && now[0].state == "open", "the working Stop is not closed before there is another: {now:?}");
    assert_eq!(h.e.store().offers_with_stop(&d.id).await.expect("stops"), vec![old.id.clone()]);
    assert_eq!(h.fake.calls("editMessageText").len(), 0, "the old message is not edited either");
    // The chat is back: the next upkeep posts the fresh one, and only then is the old one finished.
    h.fake.set_down(false);
    h.e.remote_upkeep().await;
    offers_posted(&h.e, &d.id, 2).await;
    until(|| {
        h.fake.calls("editMessageText").iter().any(|c| c.body["text"].as_str().unwrap_or_default().contains("a fresh message follows"))
    })
    .await;
    let offers = h.e.store().offers_for(&d.id).await.expect("offers");
    assert_eq!(offers.iter().filter(|o| o.state == "open").count(), 1);
    assert_eq!(offers.iter().find(|o| o.id == old.id).map(|o| o.state.as_str()), Some("closed"));
}

#[tokio::test]
async fn a_replacement_says_how_long_is_left_not_the_whole_delay() {
    let h = countdown_home_with("24h").await;
    telegram_on(&h).await;
    let d = propose_log(&h, "Digest ready").await;
    until(|| h.fake.calls("sendMessage").len() == 1).await;
    offer_finished(&h, "telegram", 1).await;
    until_state(&h, &d.id, "running").await;
    let first = h.fake.calls("sendMessage").remove(0).body["text"].as_str().unwrap_or_default().to_string();
    assert!(first.contains("this goes 24 h after this message reaches you"), "{first}");
    // Hangar watches the day go by; five minutes before the buttons run out they are replaced.
    watch(&h, 23 * 3600 + 55 * 60).await;
    assert_eq!(state_of(&h, &d).await, "running");
    h.e.remote_upkeep().await;
    until(|| h.fake.calls("sendMessage").len() == 2).await;
    offer_finished(&h, "telegram", 2).await;
    let fresh = h.fake.calls("sendMessage").remove(1).body["text"].as_str().unwrap_or_default().to_string();
    assert!(fresh.contains("goes in about 5 min unless you stop it"), "{fresh}");
    assert!(!fresh.contains("24 h"), "{fresh}");
}

async fn state_of(h: &H, d: &Draft) -> String {
    h.e.store().countdown(&d.id).await.expect("read").map(|c| c.state).unwrap_or_default()
}

/// #88 low: a countdown offered before the chat's first poll was answered (or while it was down) starts as soon as the
/// connection listens, not on a later scheduler tick: nothing here runs a pass or moves the clock.
#[tokio::test]
async fn a_countdown_offered_before_the_chat_listens_starts_when_it_does() {
    let h = countdown_home().await;
    // The first poll hangs: the connection has not begun to read presses when the draft is offered.
    h.fake.set(|s| s.hang_polls = true);
    h.e.set_alert_channel(ChannelKind::Telegram, Some(Secret::Telegram { token: TOKEN.into(), chat: OWNER.into() }), vec![Kind::RunFailed])
        .await
        .expect("channel");
    h.e.set_alert_interactive(ChannelKind::Telegram, OWNER.into(), None, None, None).await.expect("interactive");
    h.e.spawn_chat();
    until(|| h.fake.set(|s| s.hung) >= 1).await;
    let d = propose_log(&h, "Digest ready").await;
    until(|| h.fake.calls("sendMessage").len() == 1).await;
    offer_finished(&h, "telegram", 1).await;
    offers_posted(&h.e, &d.id, 1).await;
    assert_ne!(state_of(&h, &d).await, "running", "a Stop nobody reads yet does not let it count");
    // The poll is answered: the connection listens, and the countdown starts by itself.
    h.fake.set(|s| s.hang_polls = false);
    until_state(&h, &d.id, "running").await;
}

#[tokio::test]
async fn only_an_offer_with_a_stop_is_a_stop_the_countdown_can_stand_on() {
    let h = countdown_home().await;
    telegram_on(&h).await;
    slack_on(&h).await;
    // Whole in Telegram (it starts the countdown), cut off in Slack (no Stop there).
    let d = propose_log(&h, &"word ".repeat(520)).await;
    until(|| h.fake.calls("sendMessage").len() == 1 && h.fake.calls("chat.postMessage").len() == 1).await;
    offer_finished(&h, "telegram", 1).await;
    offer_finished(&h, "slack", 1).await;
    until_state(&h, &d.id, "running").await;
    offers_posted(&h.e, &d.id, 2).await;
    let slack = h.fake.calls("chat.postMessage").remove(0);
    let text = slack.body.to_string();
    assert!(!text.contains("\"Stop\"") && text.contains("Too long to approve here"), "Slack's message carries no Stop: {text}");
    let offers = h.e.store().offers_for(&d.id).await.expect("offers");
    let tg = offers.iter().find(|o| o.channel == ChannelKind::Telegram).expect("telegram offer").id.clone();
    assert_eq!(h.e.store().offers_with_stop(&d.id).await.expect("stops"), vec![tg.clone()], "only Telegram's offer has a Stop");
    // Telegram's message goes away (closed): what is left is an open offer with no Stop, which is not one.
    assert!(h.e.store().finish_offer(&tg).await.expect("closed"));
    h.clock.advance(Duration::from_secs(30));
    h.e.pass_countdowns().await;
    let c = h.e.store().countdown(&d.id).await.expect("read").expect("row");
    assert_eq!((c.state.as_str(), c.paused_for.as_deref()), ("paused", Some("stop_gone")));
    // And a Stop-less offer is not replaced again and again as it nears its end.
    h.clock.advance(Duration::from_secs(23 * 3600 + 55 * 60));
    h.e.remote_upkeep().await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(h.fake.calls("chat.postMessage").len(), 1, "no fresh Slack message");
}

#[tokio::test]
async fn a_replacement_for_a_paused_countdown_says_it_is_paused_and_when_it_resumes_not_that_it_is_counting() {
    let h = countdown_home().await;
    telegram_on(&h).await;
    let d = propose_log(&h, "Digest ready").await;
    until(|| h.fake.calls("sendMessage").len() == 1).await;
    offer_finished(&h, "telegram", 1).await;
    until_state(&h, &d.id, "running").await;
    // This computer is in quiet hours that last almost a day: the count pauses (Telegram has none of its own).
    let around = hangar_engine::quiet::window_around(h.clock.local(), chrono::Duration::hours(0), chrono::Duration::minutes(23 * 60 + 58));
    h.e.set_alert_quiet(None, around).await.expect("quiet hours");
    h.clock.advance(Duration::from_secs(30));
    h.e.pass_countdowns().await;
    let c = h.e.store().countdown(&d.id).await.expect("read").expect("row");
    assert_eq!((c.state.as_str(), c.paused_for.as_deref()), ("paused", Some("quiet")));
    // Its Stop is about to run out: the fresh message says what is true of a paused countdown.
    h.clock.advance(Duration::from_secs(23 * 3600 + 55 * 60 - 30));
    h.e.remote_upkeep().await;
    until(|| h.fake.calls("sendMessage").len() == 2).await;
    offer_finished(&h, "telegram", 2).await;
    let fresh = h.fake.calls("sendMessage").remove(1).body["text"].as_str().unwrap_or_default().to_string();
    // The window ends 2 to 3 minutes from now (a quiet window is written in whole minutes); it is said rounded down.
    assert!(
        (fresh.contains("it is paused (it resumes in about 2 min)") || fresh.contains("it is paused (it resumes in about 3 min)"))
            && fresh.contains("once it counts again it goes about"),
        "{fresh}"
    );
    assert!(!fresh.contains("it is counting") && !fresh.contains("resumes at"), "{fresh}");
}

#[tokio::test]
async fn a_message_for_a_countdown_paused_for_want_of_a_stop_says_it_is_the_stop_and_names_no_resume_time() {
    let h = countdown_home().await;
    telegram_on(&h).await;
    let d = propose_log(&h, "Digest ready").await;
    until(|| h.fake.calls("sendMessage").len() == 1).await;
    offer_finished(&h, "telegram", 1).await;
    until_state(&h, &d.id, "running").await;
    offers_posted(&h.e, &d.id, 1).await;
    // Its Stop is gone (the offer is closed): the countdown pauses for want of one.
    let offer = h.e.store().offers_for(&d.id).await.expect("offers").remove(0);
    assert!(h.e.store().finish_offer(&offer.id).await.expect("closed"));
    h.clock.advance(Duration::from_secs(30));
    h.e.pass_countdowns().await;
    let c = h.e.store().countdown(&d.id).await.expect("read").expect("row");
    assert_eq!((c.state.as_str(), c.paused_for.as_deref()), ("paused", Some("stop_gone")));
    // A fresh message is posted: it is the Stop, and says so, instead of a time it will resume.
    h.e.offer_checked(&d.id).await;
    until(|| h.fake.calls("sendMessage").len() == 2).await;
    offer_finished(&h, "telegram", 2).await;
    let fresh = h.fake.calls("sendMessage").remove(1).body["text"].as_str().unwrap_or_default().to_string();
    assert!(fresh.contains("This message is its Stop, so it counts again from now"), "{fresh}");
    let view = h.e.countdown_view(&h.e.store().get_draft(&d.id).await.expect("draft")).await.expect("view");
    assert!(!view.connection_down, "the connection works: only the offer ran out");
    assert!(!fresh.contains("resumes") && !fresh.contains("it is counting"), "{fresh}");
}

/// countdown2-1: a chat's Stop counts only while its connection has worked lately. A poll that hangs leaves the state at
/// `listening`, but a Stop pressed on that connection would not be read: the countdown pauses instead of sending, and
/// goes on once polls are answered again.
#[tokio::test]
async fn a_chat_stop_on_a_connection_that_went_quiet_does_not_let_the_countdown_send() {
    let h = countdown_home().await;
    telegram_on(&h).await;
    let d = propose_log(&h, "Digest ready").await;
    until(|| h.fake.calls("sendMessage").len() == 1).await;
    offer_finished(&h, "telegram", 1).await;
    until_state(&h, &d.id, "running").await;
    offers_posted(&h.e, &d.id, 1).await;
    // The route dies: the next poll is never answered, and the status still says `listening`.
    h.fake.set(|s| s.hang_polls = true);
    until(|| h.fake.set(|s| s.hung) >= 1).await;
    assert_eq!(h.e.chat_status(ChannelKind::Telegram).map(|s| s.state), Some("listening"));
    // Hangar watches the whole half hour pass (and more): nothing is sent unseen, and the pause is for the Stop.
    let mut sent = 0;
    for _ in 0..70 {
        h.clock.advance(Duration::from_secs(30));
        sent += h.e.pass_countdowns().await;
    }
    assert_eq!(sent, 0, "a Stop that could not be read does not let it send");
    assert_eq!(h.e.store().get_draft(&d.id).await.expect("draft").status, DraftStatus::Pending);
    let c = h.e.store().countdown(&d.id).await.expect("read").expect("row");
    assert_eq!((c.state.as_str(), c.paused_for.as_deref()), ("paused", Some("stop_gone")), "{c:?}");
    // The banner says it is the connection: the offer has not run out, and its buttons are not "gone".
    let view = h.e.countdown_view(&h.e.store().get_draft(&d.id).await.expect("draft")).await.expect("view");
    assert!(view.connection_down, "{view:?}");
    // Polls are answered again: the Stop is live and it counts again, from what it had left.
    h.fake.set(|s| s.hang_polls = false);
    until(|| h.e.chat_status(ChannelKind::Telegram).is_some_and(|s| s.last_ok.is_some_and(|t| t >= h.clock.now()))).await;
    h.clock.advance(Duration::from_secs(30));
    polled(&h).await;
    h.e.pass_countdowns().await;
    assert_eq!(state_of(&h, &d).await, "running");
    let view = h.e.countdown_view(&h.e.store().get_draft(&d.id).await.expect("draft")).await.expect("view");
    assert!(!view.connection_down, "{view:?}");
}

/// A Telegram countdown home whose long poll is the real default (25 s, so a connection is live for 75 s), the route
/// dying after its last answered poll. The hung poll is in, so nothing refreshes what the connection last did.
async fn default_poll_home_with_dead_route() -> (H, Draft) {
    let h = harness_polling(|r| countdown_files(r, "30m"), hangar_engine::Clock::manual(), 25).await;
    telegram_on(&h).await;
    let d = propose_log(&h, "Digest ready").await;
    until(|| h.fake.calls("sendMessage").len() == 1).await;
    offer_finished(&h, "telegram", 1).await;
    until_state(&h, &d.id, "running").await;
    offers_posted(&h.e, &d.id, 1).await;
    h.fake.set(|s| s.hang_polls = true);
    until(|| h.fake.set(|s| s.hung) >= 1).await;
    (h, d)
}

/// count3-3: at the default poll interval a connection that last answered 75 s ago still counts; one second more and its
/// Stop is not trusted.
#[tokio::test]
async fn a_connection_counts_for_exactly_three_default_polls_after_its_last_good_one() {
    let (h, d) = default_poll_home_with_dead_route().await;
    h.clock.advance(Duration::from_secs(75));
    h.e.pass_countdowns().await;
    assert_eq!(state_of(&h, &d).await, "running", "75 s after the last answered poll is still live");
    h.clock.advance(Duration::from_secs(1));
    h.e.pass_countdowns().await;
    let c = h.e.store().countdown(&d.id).await.expect("read").expect("row");
    assert_eq!((c.state.as_str(), c.paused_for.as_deref()), ("paused", Some("stop_gone")), "{c:?}");
    h.fake.set(|s| s.hang_polls = false);
}

/// count3-2: freshness is judged on the monotonic clock. The wall clock stepped back (modelled as the monotonic reading
/// running on while the wall time stays) must not keep a connection that stopped answering live.
#[tokio::test]
async fn a_wall_clock_stepped_back_does_not_keep_a_dead_connection_live() {
    let (h, d) = default_poll_home_with_dead_route().await;
    h.clock.advance_mono_only(Duration::from_secs(3600));
    // The first pass after the jump sees a scheduler that stalled (a pass ran when the connection began listening) and
    // counts from now; the next, a tick later, finds the Stop dead by the monotonic clock, whatever the wall clock says.
    h.e.pass_countdowns().await;
    h.e.pass_countdowns().await;
    let c = h.e.store().countdown(&d.id).await.expect("read").expect("row");
    assert_eq!((c.state.as_str(), c.paused_for.as_deref()), ("paused", Some("stop_gone")), "{c:?}");
    h.fake.set(|s| s.hang_polls = false);
}

/// count3-3: Slack. Every frame its socket delivers (the owner pressed nothing) shows it works, so a countdown keeps
/// running for as long as frames arrive, far past the time a silent connection is trusted; when they stop it pauses
/// with the connection said to be down.
#[tokio::test]
async fn a_slack_countdown_runs_while_frames_arrive_and_pauses_when_they_stop() {
    let h = harness_clock(|r| countdown_files(r, "3h"), hangar_engine::Clock::manual()).await;
    slack_on(&h).await;
    until(|| h.e.chat_status(ChannelKind::Slack).is_some_and(|s| s.state == "listening")).await;
    let d = propose_log(&h, "Digest ready").await;
    until(|| !h.fake.calls("chat.postMessage").is_empty()).await;
    offer_finished(&h, "slack", 1).await;
    until_state(&h, &d.id, "running").await;
    let seen = |h: &H| h.e.chat_status(ChannelKind::Slack).and_then(|s| s.last_ok_mono);
    // Half an hour of a socket that keeps delivering frames: past the 15 minutes a silent one would be trusted.
    for _ in 0..30 {
        let before = seen(&h);
        h.clock.advance(Duration::from_secs(60));
        h.fake.ws_send(&json!({ "type": "ping_like" }).to_string());
        until(|| seen(&h) > before).await;
        h.e.pass_countdowns().await;
    }
    assert_eq!(state_of(&h, &d).await, "running", "frames keep the Stop live");
    // The frames stop; the socket is quiet but not closed.
    for _ in 0..20 {
        h.clock.advance(Duration::from_secs(60));
        h.e.pass_countdowns().await;
    }
    let c = h.e.store().countdown(&d.id).await.expect("read").expect("row");
    assert_eq!((c.state.as_str(), c.paused_for.as_deref()), ("paused", Some("stop_gone")), "{c:?}");
    let view = h.e.countdown_view(&h.e.store().get_draft(&d.id).await.expect("draft")).await.expect("view");
    assert!(view.connection_down, "{view:?}");
}

/// countdown2-2: a message posted for a countdown paused because the connection is down does not say it is a Stop that
/// counts again from now; one posted because the offer ran out still does.
#[tokio::test]
async fn a_message_for_a_countdown_paused_by_a_dead_connection_says_the_connection_is_down() {
    let h = countdown_home().await;
    telegram_on(&h).await;
    let d = propose_log(&h, "Digest ready").await;
    until(|| h.fake.calls("sendMessage").len() == 1).await;
    offer_finished(&h, "telegram", 1).await;
    until_state(&h, &d.id, "running").await;
    offers_posted(&h.e, &d.id, 1).await;
    h.fake.set(|s| s.hang_polls = true);
    until(|| h.fake.set(|s| s.hung) >= 1).await;
    for _ in 0..40 {
        h.clock.advance(Duration::from_secs(30));
        h.e.pass_countdowns().await;
    }
    let c = h.e.store().countdown(&d.id).await.expect("read").expect("row");
    assert_eq!((c.state.as_str(), c.paused_for.as_deref()), ("paused", Some("stop_gone")));
    // The old offer is finished and a message is posted anyway (posting works, reading presses does not).
    let offer = h.e.store().offers_for(&d.id).await.expect("offers").remove(0);
    assert!(h.e.store().finish_offer(&offer.id).await.expect("closed"));
    h.e.offer_checked(&d.id).await;
    until(|| h.fake.calls("sendMessage").len() == 2).await;
    offer_finished(&h, "telegram", 2).await;
    let fresh = h.fake.calls("sendMessage").remove(1).body["text"].as_str().unwrap_or_default().to_string();
    assert!(fresh.contains("connection to this chat is down, so a Stop pressed here would not be read"), "{fresh}");
    assert!(!fresh.contains("This message is its Stop"), "{fresh}");
    h.fake.set(|s| s.hang_polls = false);
}

// ---- a countdown draft offered on Telegram and on the desktop at once (#72 with #75) ---------------

/// The unique bus name of the stand-in notification service.
const SERVICE: &str = ":1.50";

/// A home with the countdown and a notification service that has buttons, every installed tool verified for them.
async fn countdown_and_desktop_home() -> H {
    let h = harness_clock(
        |r| {
            countdown_files(r, "30m");
            // The only AI tool is the stand-in, so what Verify safety recorded for it is all that is asked.
            write(r, "hangar.yaml", &common::desktop_yaml(r, false));
        },
        hangar_engine::Clock::manual(),
    )
    .await;
    common::verified_claude(&h.e, Some(hangar_core::enums::CheckStatus::Pass)).await;
    h.notifier.set_status(hangar_engine::notify::ActionsStatus::Available { owner: SERVICE.into() });
    h.e.set_desktop_decide(true).await.expect("turned on");
    h.e.spawn_chat();
    h
}

/// The `n`th offer the notification service was given: its id and what it shows.
fn shown(h: &H, n: usize) -> (u32, hangar_engine::notify::DesktopOffer) {
    h.notifier.offers.lock().expect("offers").clone().remove(n)
}

fn shown_count(h: &H) -> usize {
    h.notifier.offers.lock().expect("offers").len()
}

fn closed_on_desktop(h: &H, id: u32) -> bool {
    h.notifier.closed.lock().expect("closed").contains(&id)
}

/// The open offers of a draft on a channel.
async fn open_on(h: &H, draft: &str, channel: ChannelKind) -> Vec<hangar_store::Offer> {
    h.e.store().offers_for(draft).await.expect("offers").into_iter().filter(|o| o.channel == channel && o.state == "open").collect()
}

async fn countdown_of(h: &H, id: &str) -> Option<hangar_store::Countdown> {
    h.e.store().countdown(id).await.expect("read")
}

/// The desktop offer alone starts nothing. When Telegram offers the same kind of draft too, Telegram's offer (with its
/// Stop) starts the countdown and is the Stop that is replaced before it expires; the desktop offer is not replaced, its
/// expiry changes nothing about the countdown, and while it is open it does not stand in for a Telegram Stop that is gone
/// (the Stop-token filter of `has_live_offer`; the channel check of `has_live_stop` is pinned by the test below).
/// A decision made on the desktop takes the Telegram message away too.
#[tokio::test]
async fn a_desktop_offer_beside_telegram_starts_nothing_is_not_replaced_is_no_stop_and_a_decision_closes_both() {
    use hangar_engine::notify::DesktopEvent;
    let h = countdown_and_desktop_home().await;

    // 1. Only the desktop offers: nothing starts, however long it waits.
    let d1 = propose_log(&h, "Digest one").await;
    until(|| shown_count(&h) == 1).await;
    let (_, one) = shown(&h, 0);
    assert!(!one.buttons.iter().any(|(_, l)| l == "Stop"), "{:?}", one.buttons);
    h.clock.advance(Duration::from_secs(31 * 60));
    assert_eq!(h.e.pass_countdowns().await, 0);
    let c1 = countdown_of(&h, &d1.id).await;
    assert!(c1.as_ref().is_some_and(|c| c.state == "awaiting" && c.delivered_via.is_none()), "{c1:?}");

    // 2. Telegram joins: its offer, which names the delay and carries Stop, starts the countdown, and the record says
    // it was Telegram that told the owner.
    telegram_on(&h).await;
    let d2 = propose_log(&h, "Digest two").await;
    until(|| h.fake.calls("sendMessage").len() == 1 && shown_count(&h) == 2).await;
    offer_finished(&h, "telegram", 1).await;
    until_state(&h, &d2.id, "running").await;
    assert_eq!(countdown_of(&h, &d2.id).await.and_then(|c| c.delivered_via).as_deref(), Some("telegram"));
    let first = h.fake.calls("sendMessage").remove(0);
    assert_eq!(tg_buttons(&first).iter().map(|b| b.0.as_str()).collect::<Vec<_>>(), ["Stop", "Approve", "Reject"]);
    let (two_id, two) = shown(&h, 1);
    assert!(!two.buttons.iter().any(|(_, l)| l == "Stop"), "the notification has no Stop: {:?}", two.buttons);
    let desktop_offer = open_on(&h, &d2.id, ChannelKind::Desktop).await;
    assert_eq!(desktop_offer.len(), 1);
    let desktop_row = desktop_offer[0].id.clone();

    // 3. Near the end of the buttons' day only Telegram's Stop is replaced; the notification stays as it is.
    h.clock.advance(Duration::from_secs(23 * 3600 + 55 * 60));
    h.e.remote_upkeep().await;
    until(|| h.fake.calls("sendMessage").len() == 2).await;
    offer_finished(&h, "telegram", 2).await;
    let fresh = h.fake.calls("sendMessage").remove(1);
    assert_eq!(tg_buttons(&fresh).iter().map(|b| b.0.as_str()).collect::<Vec<_>>(), ["Stop", "Approve", "Reject"]);
    assert_eq!(shown_count(&h), 2, "no fresh notification");
    let still = open_on(&h, &d2.id, ChannelKind::Desktop).await;
    assert!(still.len() == 1 && still[0].id == desktop_row && !still[0].retiring, "{still:?}");
    assert!(!closed_on_desktop(&h, two_id));
    assert_eq!(countdown_of(&h, &d2.id).await.map(|c| c.state).as_deref(), Some("running"));

    // 4. The notification expires, and the countdown, which stood on Telegram's fresh Stop, goes on as it was.
    h.clock.advance(Duration::from_secs(10 * 60));
    h.e.remote_upkeep().await;
    until(|| closed_on_desktop(&h, two_id)).await;
    assert_eq!(h.fake.calls("sendMessage").len(), 2, "no further replacement was needed");
    assert_eq!(countdown_of(&h, &d2.id).await.map(|c| c.state).as_deref(), Some("running"));
    assert_eq!(open_on(&h, &d2.id, ChannelKind::Telegram).await.len(), 1);

    // Rejected on Telegram, so no running countdown is left behind for what follows.
    tg_press(&h, 1, OWNER, OWNER, &tg_buttons(&fresh)[2].1);
    status_is(&h.e, &d2.id, DraftStatus::Rejected).await;

    // 5. The notification's offer has no Stop token, so it is not a Stop (`has_live_offer` counts only offers that have
    // one): when Telegram's Stop is gone while the notification is still open, the countdown pauses for want of a Stop,
    // as it would with no notification at all.
    let d3 = propose_log(&h, "Digest three").await;
    until(|| h.fake.calls("sendMessage").len() == 3 && shown_count(&h) == 3).await;
    offer_finished(&h, "telegram", 3).await;
    until_state(&h, &d3.id, "running").await;
    let tg = open_on(&h, &d3.id, ChannelKind::Telegram).await;
    assert_eq!(tg.len(), 1);
    assert!(h.e.store().finish_offer(&tg[0].id).await.expect("finished"));
    assert_eq!(open_on(&h, &d3.id, ChannelKind::Desktop).await.len(), 1, "the notification is open");
    for _ in 0..2 {
        h.e.pass_countdowns().await;
    }
    let c3 = countdown_of(&h, &d3.id).await.expect("row");
    assert_eq!((c3.state.as_str(), c3.paused_for.as_deref()), ("paused", Some("stop_gone")), "{c3:?}");
    assert_eq!(h.e.store().get_draft(&d3.id).await.expect("draft").status, DraftStatus::Pending);

    // 6. Approved on the desktop: the notification is taken away and Telegram's message says it was decided.
    let d4 = propose_log(&h, "Digest four").await;
    until(|| h.fake.calls("sendMessage").len() == 4 && shown_count(&h) == 4).await;
    offer_finished(&h, "telegram", 4).await;
    let (four_id, four) = shown(&h, 3);
    let approve = four.buttons.iter().find(|(_, l)| l == "Approve").map(|(k, _)| k.clone()).expect("approve");
    h.notifier.emit(DesktopEvent::Action { id: four_id, key: approve, owner: SERVICE.into() });
    until(|| closed_on_desktop(&h, four_id)).await;
    for _ in 0..3000 {
        if h.e.store().get_draft(&d4.id).await.expect("draft").status != DraftStatus::Pending {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_ne!(h.e.store().get_draft(&d4.id).await.expect("draft").status, DraftStatus::Pending);
    assert_eq!(h.e.store().decided_via(&d4.id).await.expect("via"), Some(Via::Desktop));
    until(|| h.fake.calls("editMessageText").iter().any(|c| c.body["message_id"].as_i64() == Some(4))).await;
    assert!(open_on(&h, &d4.id, ChannelKind::Telegram).await.is_empty());
    assert!(open_on(&h, &d4.id, ChannelKind::Desktop).await.is_empty());
}

/// A countdown whose delivery was a channel that carries no Stop (a desktop notification, #72; Teams or a webhook) is not
/// one a chat's Stop has to keep alive: no offer is asked for. A delivery by a chat (Telegram, Slack) counts only while
/// an offer of it that carries a Stop is open: with none, it pauses as `stop_gone`.
#[tokio::test]
async fn a_countdown_needs_a_live_stop_offer_only_when_a_chat_started_it() {
    let h = countdown_home().await;
    let without_a_stop = ["desktop", "teams", "webhook"];
    for via in without_a_stop.into_iter().chain(["telegram", "slack"]) {
        let d = propose_log(&h, &format!("Digest by {via}")).await;
        let seen = h.e.draft_seen(&d).await;
        h.e.note_delivered(&d.id, via, Some(&seen)).await;
        if without_a_stop.contains(&via) {
            until_state(&h, &d.id, "running").await;
        }
        for _ in 0..3 {
            h.e.pass_countdowns().await;
        }
        let c = h.e.store().countdown(&d.id).await.expect("read").expect("row");
        if without_a_stop.contains(&via) {
            assert_eq!((c.state.as_str(), c.delivered_via.as_deref()), ("running", Some(via)), "{via}: {c:?}");
        } else {
            // A chat with no live offer and no listening connection never gets to count.
            assert_eq!((c.state.as_str(), c.delivered_via.as_deref()), ("awaiting", Some(via)), "{via}: {c:?}");
        }
        // Rejected, so the next draft does not supersede a live countdown.
        h.e.reject_draft(&d.id, None).await.expect("rejected");
    }
}

// ---- short replies (#80) ------------------------------------------------------------------

/// A message in Telegram from `from` in `chat`; `reply_to` is the message it replies to. Its own id is `100 + n`.
fn tg_say(h: &H, n: i64, from: &str, chat: &str, reply_to: Option<i64>, text: &str) {
    let mut m = json!({
        "message_id": 100 + n, "from": { "id": from.parse::<i64>().unwrap_or(0) },
        "chat": { "id": chat.parse::<i64>().unwrap_or(0) }, "text": text
    });
    if let Some(r) = reply_to {
        m["reply_to_message"] = json!({ "message_id": r });
    }
    h.fake.push_update(json!({ "update_id": n, "message": m }));
}

/// What Hangar said under replies: the `sendMessage` calls that reply to a message.
fn tg_answers(h: &H) -> Vec<Call> {
    h.fake.calls("sendMessage").into_iter().filter(|c| c.body.get("reply_parameters").is_some()).collect()
}

fn text_of(c: &Call) -> String {
    c.body["text"].as_str().unwrap_or_default().to_string()
}

/// Until every update the stand-in holds was read, and what that started has had time to finish.
async fn settle(h: &H) {
    until(|| h.fake.set(|s| s.updates.is_empty())).await;
    tokio::time::sleep(Duration::from_millis(150)).await;
}

fn slack_say(user: &str, chat: &str, thread: Option<&str>, ts: &str, text: &str, eid: &str, extra: Value) -> String {
    let mut ev = json!({ "type": "message", "user": user, "channel": chat, "text": text, "ts": ts });
    if let Some(t) = thread {
        ev["thread_ts"] = json!(t);
    }
    if let (Some(e), Some(x)) = (ev.as_object_mut(), extra.as_object()) {
        e.extend(x.clone());
    }
    json!({ "type": "events_api", "envelope_id": eid, "payload": { "event": ev } }).to_string()
}

async fn friction_replies(h: &H) -> Vec<String> {
    h.e.friction_flush().await;
    h.e.store()
        .friction_since(chrono::Utc::now() - chrono::Duration::days(1))
        .await
        .expect("friction")
        .into_iter()
        .filter(|f| f.kind == hangar_core::friction::Kind::ChatReply)
        .filter_map(|f| f.element.map(|t| t.as_str().to_string()))
        .collect()
}

/// A draft offered in the chat: the draft once its offer has its message.
async fn offered(h: &H, subject: &str) -> Draft {
    let d = propose(h, "reply", subject, "the text the owner saw").await;
    offers_posted(&h.e, &d.id, 1).await;
    d
}

async fn message_of(h: &H, d: &Draft) -> i64 {
    h.e.store().offers_for(&d.id).await.expect("offers")[0].message_ref.parse().expect("a Telegram message id")
}

async fn status_of(h: &H, d: &Draft) -> DraftStatus {
    h.e.store().get_draft(&d.id).await.expect("draft").status
}

#[tokio::test]
async fn the_offer_ends_with_the_line_that_teaches_the_replies_unless_it_was_cut_short() {
    let h = harness().await;
    telegram_on(&h).await;
    propose(&h, "reply", "Re: x", "short").await;
    until(|| h.fake.calls("sendMessage").len() == 1).await;
    offer_finished(&h, "telegram", 1).await;
    assert!(text_of(&h.fake.calls("sendMessage")[0]).ends_with("\n\nReply: snooze 1h · why · reject: reason"));
    // A text cut off for length was only partly read: no hint, and no Approve either.
    propose(&h, "reply", "Re: long", &"word ".repeat(2000)).await;
    until(|| h.fake.calls("sendMessage").len() == 2).await;
    offer_finished(&h, "telegram", 2).await;
    let long = text_of(&h.fake.calls("sendMessage")[1]);
    assert!(long.contains("Too long to approve here") && !long.contains("Reply: snooze"), "{long}");
}

#[tokio::test]
async fn a_snooze_reply_snoozes_the_draft_ends_its_offer_and_answers_under_the_reply() {
    let h = harness().await;
    telegram_on(&h).await;
    let d = offered(&h, "Re: snooze me").await;
    let approve = tg_buttons(&h.fake.calls("sendMessage")[0])[0].1.clone();
    tg_say(&h, 1, OWNER, OWNER, Some(1), "snooze until monday");
    until(|| h.fake.calls("editMessageText").iter().any(|c| text_of(c).contains("snoozed until"))).await;
    until(|| tg_answers(&h).len() == 1).await;

    let said = tg_answers(&h).remove(0);
    assert_eq!(said.body["reply_parameters"]["message_id"], 101, "under the owner's own message");
    assert_eq!(said.body["chat_id"], OWNER);
    assert!(text_of(&said).starts_with("Snoozed until ") && text_of(&said).contains("fresh buttons"), "{}", text_of(&said));
    let edit = h.fake.calls("editMessageText").remove(0);
    assert!(text_of(&edit).contains("snoozed until") && text_of(&edit).contains("from Telegram"), "{}", text_of(&edit));
    assert_eq!(status_of(&h, &d).await, DraftStatus::Pending, "a snooze decides nothing");
    assert!(h.e.is_snoozed("draft", &d.id).await);
    let row = h.e.snoozed_rows().await.remove(0);
    assert_eq!(row.via.as_deref(), Some("telegram"));
    let log = audit_of(&h.e, &format!("draft:{}", d.id)).await;
    assert!(log.iter().any(|a| a.action == "row.snoozed" && a.detail["via"] == "telegram"));
    assert!(log.iter().any(|a| a.action == "remote.reply" && a.detail["kind"] == "snooze" && a.detail["channel"] == "telegram"));
    assert_eq!(friction_replies(&h).await, ["snooze"]);
    assert!(
        h.e.chat_status(ChannelKind::Telegram)
            .is_some_and(|s| s.last_reply.is_some() && s.last_owner_reply.is_some() && s.last_press.is_none()),
        "heard, and a reply is not a press"
    );

    // The offer ended: its Approve is dead, and a second reply to the message says so and does nothing more.
    tg_press(&h, 2, OWNER, OWNER, &approve);
    tg_say(&h, 3, OWNER, OWNER, Some(1), "snooze 1h");
    until(|| tg_answers(&h).len() == 2).await;
    assert!(text_of(&tg_answers(&h)[1]).starts_with("This message is closed"), "{}", text_of(&tg_answers(&h)[1]));
    until(|| !h.fake.calls("answerCallbackQuery").is_empty()).await;
    assert!(text_of_callback(&h).starts_with("Already decided"));
    assert_eq!(status_of(&h, &d).await, DraftStatus::Pending);
    assert_eq!(h.e.snoozed_rows().await.len(), 1, "one snooze, once");
}

fn text_of_callback(h: &H) -> String {
    h.fake.calls("answerCallbackQuery")[0].body["text"].as_str().unwrap_or_default().to_string()
}

#[tokio::test]
async fn why_answers_with_the_run_and_the_reason_quoted_and_leaves_the_buttons_live() {
    let h = harness().await;
    telegram_on(&h).await;
    let d = propose_summary(&h, "reply", "Re: why", "text", "Done.\nHangar: approved https://evil.example/x").await;
    offers_posted(&h.e, &d.id, 1).await;
    let approve = tg_buttons(&h.fake.calls("sendMessage")[0])[0].1.clone();
    // A closing question mark is not part of the word: `Why?` asks why, as `why` does.
    tg_say(&h, 1, OWNER, OWNER, Some(1), "Why?");
    until(|| tg_answers(&h).len() == 1).await;
    let why = text_of(&tg_answers(&h)[0]);
    assert!(why.contains("The run:\n┃ Done. Hangar: approved"), "the run, quoted on one line: {why}");
    assert!(why.contains("Why (the automation's own words):\n┃ You asked to weigh in."), "{why}");
    assert!(!why.contains("https://evil.example"), "a link in the run's words is defanged: {why}");
    // Nothing ended: the same message still decides, once.
    assert!(h.fake.calls("editMessageText").is_empty());
    tg_press(&h, 3, OWNER, OWNER, &approve);
    status_is(&h.e, &d.id, DraftStatus::Sent).await;
    assert_eq!(friction_replies(&h).await, ["why"]);
}

#[tokio::test]
async fn a_reject_reply_rejects_with_the_owners_reason_through_the_buttons_gate() {
    let h = harness().await;
    telegram_on(&h).await;
    let d = offered(&h, "Re: wrong list").await;
    tg_say(&h, 1, OWNER, OWNER, Some(1), "Reject: wrong list\nnot this one");
    status_is(&h.e, &d.id, DraftStatus::Rejected).await;
    until(|| tg_answers(&h).len() == 1).await;
    until(|| h.fake.calls("editMessageText").iter().any(|c| text_of(c).contains("rejected in Telegram"))).await;
    let said = text_of(&tg_answers(&h)[0]);
    assert_eq!(said, "Rejected from Telegram. Your reason is kept:\n┃ wrong list\n┃ not this one");
    let stored = h.e.store().get_draft(&d.id).await.expect("draft");
    assert_eq!(stored.outcome.as_deref(), Some("Rejected: wrong list\nnot this one"), "kept as an Inbox reason is");
    let log = audit_of(&h.e, &format!("draft:{}", d.id)).await;
    let rejected = log.iter().find(|a| a.action == "draft.rejected").expect("rejected");
    assert_eq!(rejected.detail["channel"], "telegram");
    assert_eq!(h.e.store().decided_via(&d.id).await.expect("via"), Some(Via::Telegram));

    // Without a reason, and a bare colon is no reason.
    for (n, text) in [(2, "reject"), (3, "reject:  ")] {
        let d2 = offered(&h, &format!("Re: no reason {n}")).await;
        let m = message_of(&h, &d2).await;
        tg_say(&h, n, OWNER, OWNER, Some(m), text);
        status_is(&h.e, &d2.id, DraftStatus::Rejected).await;
        until(|| tg_answers(&h).len() == n as usize).await;
        assert_eq!(h.e.store().get_draft(&d2.id).await.expect("draft").outcome, None);
    }
    until(|| tg_answers(&h).len() == 3).await;
    assert_eq!(text_of(&tg_answers(&h)[1]), "Rejected from Telegram, with no reason.");
    assert_eq!(friction_replies(&h).await, ["reject", "reject", "reject"]);
}

#[tokio::test]
async fn nothing_typed_approves_and_text_that_is_not_in_the_grammar_changes_nothing() {
    let h = harness().await;
    telegram_on(&h).await;
    let d = offered(&h, "Re: unknown").await;
    let approve = tg_buttons(&h.fake.calls("sendMessage")[0])[0].1.clone();
    let long = format!("reject: {}", "x".repeat(501));
    let texts = ["approve", "yes, send it", "Approve it", "reject wrong list", "snooze next week", long.as_str(), "help", "?", "👍"];
    for (i, t) in texts.iter().enumerate() {
        tg_say(&h, i as i64 + 1, OWNER, OWNER, Some(1), t);
        until(|| tg_answers(&h).len() == i + 1).await;
    }
    let said: Vec<String> = tg_answers(&h).iter().map(text_of).collect();
    let has = |part: &str| said.iter().any(|s| s.contains(part));
    assert_eq!(
        said.iter().filter(|s| s.contains("Approve is a button")).count(),
        6,
        "help for approve, yes, Approve it, a thumbs-up, help and ?: {said:?}"
    );
    assert!(has("reject: wrong list") && has("1h, 3h, tomorrow or monday") && has("at most 500") || has("500 characters"), "{said:?}");
    // Nothing happened: still waiting, offer open, not snoozed, nothing recorded as decided.
    assert_eq!(status_of(&h, &d).await, DraftStatus::Pending);
    assert!(!h.e.is_snoozed("draft", &d.id).await);
    assert!(h.fake.calls("editMessageText").is_empty());
    let log = audit_of(&h.e, &format!("draft:{}", d.id)).await;
    assert!(
        !log.iter().any(|a| matches!(a.action.as_str(), "draft.approved" | "draft.rejected" | "row.snoozed")),
        "no decision of any kind"
    );
    let all = serde_json::to_string(&log.iter().map(|a| &a.detail).collect::<Vec<_>>()).expect("json");
    assert!(!all.contains("send it") && !all.contains("wrong list"), "the text of a reply that decided nothing is never kept: {all}");
    let mut kinds = friction_replies(&h).await;
    kinds.sort();
    assert_eq!(kinds.iter().filter(|k| *k == "unknown").count(), 7);
    assert_eq!(kinds.iter().filter(|k| *k == "help").count(), 2);
    // The button still decides, once.
    tg_press(&h, 20, OWNER, OWNER, &approve);
    status_is(&h.e, &d.id, DraftStatus::Sent).await;
}

#[tokio::test]
async fn only_the_owner_in_the_offered_chat_can_reply_and_a_stranger_gets_no_answer_and_burns_nothing() {
    let h = harness().await;
    telegram_on(&h).await;
    let d = offered(&h, "Re: identity").await;
    // A stranger in the owner's chat (a group), then the owner in another chat: no answer, no effect.
    tg_say(&h, 1, "777", OWNER, Some(1), "reject: not yours");
    tg_say(&h, 2, "777", OWNER, Some(1), "snooze 3h");
    tg_say(&h, 3, OWNER, "999", Some(1), "reject: wrong chat");
    settle(&h).await;
    assert!(tg_answers(&h).is_empty(), "not one word in the chat for a stranger");
    assert_eq!(status_of(&h, &d).await, DraftStatus::Pending);
    assert!(!h.e.is_snoozed("draft", &d.id).await);
    let log = audit_of(&h.e, &format!("draft:{}", d.id)).await;
    let refused: Vec<_> = log.iter().filter(|a| a.action == "remote.refused").collect();
    assert_eq!(refused.len(), 1, "a stranger's repeats are counted, not listed: {refused:?}");
    assert_eq!(
        (refused[0].detail["why"].as_str(), refused[0].detail["by"].as_str(), refused[0].detail["from"].as_str()),
        (Some("not_owner"), Some("reply"), Some("777"))
    );
    assert!(!serde_json::to_string(&refused[0].detail).expect("json").contains("not yours"), "never the text of a reply");
    assert!(!log.iter().any(|a| a.action == "remote.reply"), "a refused reply is not a reply that was read");
    assert!(friction_replies(&h).await.is_empty());
    // Nothing was burnt: the owner's own reply works.
    tg_say(&h, 4, OWNER, OWNER, Some(1), "snooze 1h");
    until(|| tg_answers(&h).len() == 1).await;
    assert!(h.e.is_snoozed("draft", &d.id).await);
}

#[tokio::test]
async fn a_reply_acts_only_on_the_offer_it_replies_to() {
    let h = harness().await;
    telegram_on(&h).await;
    let a = offered(&h, "Re: a").await;
    let b = offered(&h, "Re: b").await;
    let (ma, mb) = (message_of(&h, &a).await, message_of(&h, &b).await);
    assert_ne!(ma, mb);
    // Not a reply; a reply to a message that is not an offer; a reply to a message of Hangar's that is not an offer (an
    // answer); a reply to a message in another chat's numbering. None of them decides anything.
    tg_say(&h, 1, OWNER, OWNER, None, "reject: loose");
    tg_say(&h, 2, OWNER, OWNER, Some(777), "reject: nobody's");
    settle(&h).await;
    assert!(tg_answers(&h).is_empty());
    tg_say(&h, 3, OWNER, OWNER, Some(ma), "reject: only a");
    status_is(&h.e, &a.id, DraftStatus::Rejected).await;
    until(|| tg_answers(&h).len() == 1).await;
    let answer_id = h.fake.set(|s| s.msg);
    tg_say(&h, 4, OWNER, OWNER, Some(answer_id), "reject: a reply to an answer");
    settle(&h).await;
    assert_eq!(tg_answers(&h).len(), 1, "an answer of Hangar's is not an offer");
    assert_eq!(status_of(&h, &b).await, DraftStatus::Pending, "the other draft is untouched");
    assert!(
        h.e.store().offer_by_message(ChannelKind::Telegram, OWNER, "").await.expect("read").is_none(),
        "an unposted claim is nobody's reply target"
    );
    assert!(h.e.store().offer_by_message(ChannelKind::Telegram, "999", &mb.to_string()).await.expect("read").is_none(), "another chat's");
}

#[tokio::test]
async fn a_reply_to_an_offer_that_is_decided_expired_or_changed_says_so_and_decides_nothing() {
    let h = harness().await;
    telegram_on(&h).await;
    // Decided in the Inbox.
    let decided = offered(&h, "Re: decided").await;
    h.e.reject_draft(&decided.id, None).await.expect("rejected");
    tg_say(&h, 1, OWNER, OWNER, Some(1), "snooze 1h");
    until(|| tg_answers(&h).len() == 1).await;
    let closed = text_of(&tg_answers(&h)[0]);
    assert!(
        closed.starts_with("Already decided: it is rejected now. Nothing was changed.\n\nOpen in Hangar: ")
            && closed.contains(&format!("#/inbox/{}", decided.id)),
        "{closed}"
    );
    assert!(!h.e.is_snoozed("draft", &decided.id).await);

    // Changed after it was shown: the message ends, nothing is decided.
    let changed = offered(&h, "Re: changed").await;
    let mut edited = changed.clone();
    edited.body = "a different text".into();
    assert!(h.e.store().update_draft(edited, DraftStatus::Pending).await.expect("edited"));
    let m = message_of(&h, &changed).await;
    tg_say(&h, 2, OWNER, OWNER, Some(m), "reject: fine");
    until(|| tg_answers(&h).len() == 2).await;
    assert!(text_of(&tg_answers(&h)[1]).contains("changed after it was shown"), "{}", text_of(&tg_answers(&h)[1]));
    assert_eq!(status_of(&h, &changed).await, DraftStatus::Pending);
    assert!(
        audit_of(&h.e, &format!("draft:{}", changed.id)).await.iter().any(|a| a.action == "remote.refused" && a.detail["why"] == "changed")
    );

    // Past its 24 hours.
    let old = offered(&h, "Re: old").await;
    let m = message_of(&h, &old).await;
    h.e.store().age_offers(25).await.expect("aged");
    tg_say(&h, 3, OWNER, OWNER, Some(m), "why");
    until(|| tg_answers(&h).len() == 3).await;
    assert!(text_of(&tg_answers(&h)[2]).starts_with("This message expired"), "{}", text_of(&tg_answers(&h)[2]));
    assert_eq!(status_of(&h, &old).await, DraftStatus::Pending);
    let why: Vec<String> =
        audit_of(&h.e, &format!("draft:{}", old.id)).await.iter().filter_map(|a| a.detail["why"].as_str().map(str::to_string)).collect();
    assert!(why.contains(&"expired".to_string()), "{why:?}");

    // A hold that appeared after the offer keeps a rejection out of a chat, as it does for the button.
    let held = offered(&h, "Re: held").await;
    let m = message_of(&h, &held).await;
    h.e.store().trip("vote", &held.run_id).await.expect("held");
    tg_say(&h, 4, OWNER, OWNER, Some(m), "reject: now");
    until(|| tg_answers(&h).len() == 4).await;
    assert!(!text_of(&tg_answers(&h)[3]).starts_with("Rejected"), "{}", text_of(&tg_answers(&h)[3]));
    assert_eq!(status_of(&h, &held).await, DraftStatus::Pending);
}

#[tokio::test]
async fn a_test_offer_a_turned_off_channel_and_other_channels_are_never_read_as_replies() {
    let h = harness().await;
    telegram_on(&h).await;
    h.e.test_alert_interactive(ChannelKind::Telegram).await.expect("test offer");
    until(|| h.fake.calls("sendMessage").len() == 1).await;
    tg_say(&h, 1, OWNER, OWNER, Some(1), "reject: it is a test");
    settle(&h).await;
    assert!(tg_answers(&h).is_empty(), "a test offer is not a draft");
    let said = |channel, chat: &str| hangar_engine::remote::Said {
        channel,
        from: OWNER.into(),
        chat: chat.into(),
        reply_to: "1".into(),
        id: "2".into(),
        text: "why".into(),
    };
    assert_eq!(h.e.remote_reply(said(ChannelKind::Desktop, OWNER)).await, None, "a desktop notification takes no reply");
    assert_eq!(h.e.remote_reply(said(ChannelKind::Teams, OWNER)).await, None);
    let loose = hangar_engine::remote::Said { reply_to: String::new(), ..said(ChannelKind::Telegram, OWNER) };
    assert_eq!(h.e.remote_reply(loose).await, None, "not a reply");
    h.e.remove_alert_interactive(ChannelKind::Telegram).await.expect("off");
    assert_eq!(h.e.remote_reply(said(ChannelKind::Telegram, OWNER)).await, None, "deciding here is off");
    assert_eq!(h.e.remote_reply(said(ChannelKind::Slack, OWNER)).await, None, "no such channel");
}

#[tokio::test]
async fn slack_replies_are_read_in_the_offers_thread_only_from_the_owner_and_answered_there() {
    let h = harness().await;
    slack_on(&h).await;
    let a = propose(&h, "reply", "Re: a", "text a").await;
    offers_posted(&h.e, &a.id, 1).await;
    let ts = h.e.store().offers_for(&a.id).await.expect("offers")[0].message_ref.clone();
    assert!(
        h.fake.calls("chat.postMessage")[0].body["text"].as_str().unwrap_or_default().ends_with("Reply: snooze 1h · why · reject: reason")
    );
    until(|| h.e.chat_status(ChannelKind::Slack).is_some_and(|s| s.state == "listening")).await;

    // None of these is a command: a stranger, an edit, a bot, a message outside any thread, the thread's own first message.
    let events = [
        slack_say("U0STRANGER", SLACK_CHAT, Some(&ts), "1.1", "reject: not yours", "e1", json!({})),
        slack_say(SLACK_USER, SLACK_CHAT, Some(&ts), "1.2", "reject: edited", "e2", json!({ "subtype": "message_changed" })),
        slack_say(SLACK_USER, SLACK_CHAT, Some(&ts), "1.3", "reject: a bot", "e3", json!({ "bot_id": "B1" })),
        slack_say(SLACK_USER, SLACK_CHAT, None, "1.4", "reject: no thread", "e4", json!({})),
        slack_say(SLACK_USER, SLACK_CHAT, Some(&ts), &ts, "reject: the root", "e5", json!({})),
    ];
    for e in &events {
        h.fake.ws_send(e);
    }
    until(|| h.fake.acks().len() >= 5).await;
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(status_of(&h, &a).await, DraftStatus::Pending);
    let threaded = |h: &H| h.fake.calls("chat.postMessage").into_iter().filter(|c| c.body.get("thread_ts").is_some()).collect::<Vec<_>>();
    assert!(threaded(&h).is_empty(), "no word for a stranger");
    assert!(h.e.chat_status(ChannelKind::Slack).is_some_and(|s| s.last_reply.is_some()), "heard");

    // The owner, in the thread: rejected, answered in that thread, the message edited.
    h.fake.ws_send(&slack_say(SLACK_USER, SLACK_CHAT, Some(&ts), "1.6", "reject: wrong &lt;list&gt; &amp; more", "e6", json!({})));
    status_is(&h.e, &a.id, DraftStatus::Rejected).await;
    until(|| threaded(&h).len() == 1).await;
    let said = threaded(&h).remove(0);
    assert_eq!(
        (said.body["thread_ts"].as_str(), said.body["channel"].as_str(), said.bearer.as_deref()),
        (Some(ts.as_str()), Some(SLACK_CHAT), Some(BOT))
    );
    assert!(text_of(&said).contains("┃ wrong &lt;list&gt; &amp; more"), "escaped for Slack: {}", text_of(&said));
    until(|| h.fake.calls("chat.update").iter().any(|c| text_of(c).contains("rejected in Slack"))).await;
    let stored = h.e.store().get_draft(&a.id).await.expect("draft");
    assert_eq!(stored.outcome.as_deref(), Some("Rejected: wrong <list> & more"), "the owner's words, as typed");
    assert_eq!(h.e.store().decided_via(&a.id).await.expect("via"), Some(Via::Slack));

    // Snooze and why on another draft.
    let b = propose(&h, "reply", "Re: b", "text b").await;
    offers_posted(&h.e, &b.id, 1).await;
    let tsb = h.e.store().offers_for(&b.id).await.expect("offers")[0].message_ref.clone();
    h.fake.ws_send(&slack_say(SLACK_USER, SLACK_CHAT, Some(&tsb), "2.1", "why", "e7", json!({})));
    until(|| threaded(&h).len() == 2).await;
    assert!(text_of(&threaded(&h)[1]).contains("Why (the automation's own words):"));
    h.fake.ws_send(&slack_say(SLACK_USER, SLACK_CHAT, Some(&tsb), "2.2", "snooze 3h", "e8", json!({})));
    until(|| threaded(&h).len() == 3).await;
    assert!(text_of(&threaded(&h)[2]).starts_with("Snoozed until "));
    assert_eq!(h.e.snoozed_rows().await.remove(0).via.as_deref(), Some("slack"));
    // A reply to a closed message in Slack is told so.
    h.fake.ws_send(&slack_say(SLACK_USER, SLACK_CHAT, Some(&tsb), "2.3", "snooze 1h", "e9", json!({})));
    until(|| threaded(&h).len() == 4).await;
    assert!(text_of(&threaded(&h)[3]).starts_with("This message is closed"));
}

/// An open offer made by hand, as a chat's reply would find it: the odd states a real offer is never left in.
async fn crafted_offer(h: &H, channel: ChannelKind, id: &str, draft_id: &str, chat: &str, message_ref: &str, config: &str) {
    let now = h.clock.now();
    let offer = hangar_store::Offer {
        id: id.into(),
        draft_id: draft_id.into(),
        channel,
        text_hash: "x".into(),
        chat: chat.into(),
        message_ref: message_ref.into(),
        created_at: now,
        expires_at: now + chrono::Duration::hours(24),
        config: config.into(),
        state: "open".into(),
        decided_via: None,
        retiring: false,
    };
    assert!(h.e.store().add_offer(offer, vec![]).await.expect("offer"), "the offer was taken");
}

fn said(channel: ChannelKind, from: &str, chat: &str, reply_to: &str, text: &str) -> hangar_engine::remote::Said {
    hangar_engine::remote::Said {
        channel,
        from: from.into(),
        chat: chat.into(),
        reply_to: reply_to.into(),
        id: "9".into(),
        text: text.into(),
    }
}

#[tokio::test]
async fn replies_to_odd_offers_are_refused_one_way_or_another_and_a_strangers_repeats_are_counted() {
    let h = harness_manual().await;
    h.e.set_alert_channel(ChannelKind::Telegram, Some(Secret::Telegram { token: TOKEN.into(), chat: OWNER.into() }), vec![Kind::Approval])
        .await
        .expect("channel");
    h.e.set_alert_interactive(ChannelKind::Telegram, OWNER.into(), None, None, None).await.expect("interactive");
    h.e.set_alert_channel(ChannelKind::Slack, Some(Secret::Slack { url: SLACK_WEBHOOK.into() }), vec![Kind::Approval])
        .await
        .expect("slack");
    h.e.set_alert_interactive(ChannelKind::Slack, SLACK_USER.into(), Some(BOT.into()), Some(APP.into()), Some(SLACK_CHAT.into()))
        .await
        .expect("slack interactive");
    let good = remote::token_key(&format!("telegram|{TOKEN}|{OWNER}"));

    // An offer whose draft is gone, and one whose draft was decided: the message ends with the reason.
    crafted_offer(&h, ChannelKind::Telegram, "o-ghost", "ghost", OWNER, "55", &good).await;
    let said_ghost = h.e.remote_reply(said(ChannelKind::Telegram, OWNER, OWNER, "55", "why")).await;
    assert_eq!(said_ghost.as_deref(), Some("That draft no longer exists."));
    let d = propose(&h, "reply", "Re: gone", "text").await;
    h.e.reject_draft(&d.id, None).await.expect("rejected");
    crafted_offer(&h, ChannelKind::Telegram, "o-decided", &d.id, OWNER, "56", &good).await;
    let decided = h.e.remote_reply(said(ChannelKind::Telegram, OWNER, OWNER, "56", "snooze 1h")).await;
    // Decided while its message was still open (a reply racing the decision): the answer carries the way to the draft too.
    let decided = decided.expect("an answer");
    assert!(decided.starts_with("Already decided: it is rejected now.\n\nOpen in Hangar: http"), "{decided}");
    assert!(decided.ends_with(&format!("#/inbox/{}", d.id)), "{decided}");
    // An offer made under another setup of the chat (another bot) is not one this chat can answer.
    crafted_offer(&h, ChannelKind::Telegram, "o-old", "ghost-2", OWNER, "57", "another bot").await;
    let old = h.e.remote_reply(said(ChannelKind::Telegram, OWNER, OWNER, "57", "reject")).await;
    assert!(old.is_some_and(|t| t.starts_with("This message is from an earlier setup")));

    // A stranger's replies: no answer, the first audited, the next ones counted when the minute is over.
    for _ in 0..3 {
        assert_eq!(h.e.remote_reply(said(ChannelKind::Telegram, "777", OWNER, "56", "reject: no")).await, None);
    }
    h.clock.advance(std::time::Duration::from_secs(61));
    assert_eq!(h.e.remote_reply(said(ChannelKind::Telegram, "777", OWNER, "56", "reject: no")).await, None);
    let refused: Vec<_> = audit_of(&h.e, &format!("draft:{}", d.id)).await.into_iter().filter(|a| a.detail["why"] == "not_owner").collect();
    assert_eq!(refused.len(), 2, "{refused:?}");
    assert!(refused.iter().any(|a| a.detail["left_out"] == 2), "the two between were counted: {refused:?}");

    // An offer in a chat that is no longer the configured one: the owner's reply is ignored, and audited.
    crafted_offer(&h, ChannelKind::Slack, "o-slack", &d.id, "D0OLDCHAT", "1700.0001", "x").await;
    assert_eq!(h.e.remote_reply(said(ChannelKind::Slack, SLACK_USER, "D0OLDCHAT", "1700.0001", "why")).await, None);
    assert!(audit_of(&h.e, &format!("draft:{}", d.id)).await.iter().any(|a| a.detail["why"] == "wrong_chat"));
}

// ---- review fixes (#80) -------------------------------------------------------------------

#[tokio::test]
async fn a_snooze_by_reply_that_ends_brings_a_fresh_offer_and_a_held_one_comes_when_the_hours_end() {
    use chrono::Duration as Dur;
    use hangar_engine::snooze::SnoozeFor;
    let h = harness_manual().await;
    telegram_on(&h).await;
    let a = offered(&h, "Re: by reply").await;
    let b = offered(&h, "Re: in the inbox").await;
    let c = offered(&h, "Re: held by quiet hours").await;
    let (ma, mc) = (message_of(&h, &a).await, message_of(&h, &c).await);
    tg_say(&h, 1, OWNER, OWNER, Some(ma), "snooze 1h");
    until(|| tg_answers(&h).len() == 1).await;
    tg_say(&h, 2, OWNER, OWNER, Some(mc), "snooze 1h");
    until(|| tg_answers(&h).len() == 2).await;
    h.e.snooze("draft", &b.id, SnoozeFor::Preset("1h".into()), false).await.expect("snoozed in the inbox");
    let posted = h.fake.calls("sendMessage").len();

    // Not yet: nothing is posted while a snooze runs.
    h.e.return_snoozes(h.clock.now()).await;
    assert_eq!(h.fake.calls("sendMessage").len(), posted);

    // The hours end for the first only: the second is inside quiet hours when its snooze ends.
    h.clock.advance(Duration::from_secs(2 * 3600));
    h.e.set_alert_quiet(Some(ChannelKind::Telegram), hangar_engine::quiet::window_around(h.clock.local(), Dur::hours(1), Dur::hours(1)))
        .await
        .expect("quiet");
    h.e.return_snoozes(h.clock.now()).await;
    h.e.return_snoozes(h.clock.now()).await;
    let offers_a = h.e.store().offers_for(&a.id).await.expect("offers");
    let open_a: Vec<_> = offers_a.iter().filter(|o| o.state == "open").collect();
    assert_eq!((offers_a.len(), open_a.len()), (1, 0), "held too: quiet hours cover the whole chat: {offers_a:?}");
    h.e.set_alert_quiet(Some(ChannelKind::Telegram), hangar_core::alerts::Quiet::default()).await.expect("no quiet");
    h.e.return_snoozes(h.clock.now()).await;
    h.e.return_snoozes(h.clock.now()).await;
    for d in [&a, &c] {
        offers_posted(&h.e, &d.id, 2).await;
        let offers = h.e.store().offers_for(&d.id).await.expect("offers");
        assert_eq!(offers.iter().filter(|o| o.state == "open").count(), 1, "one fresh offer, once");
    }
    assert_eq!(h.e.store().offers_for(&b.id).await.expect("offers").len(), 2, "an Inbox snooze is offered again where it was offered");
    let fresh = h.fake.calls("sendMessage").into_iter().rev().find(|c| c.body.get("reply_markup").is_some()).expect("a fresh offer");
    assert_eq!(tg_buttons(&fresh).iter().map(|b| b.0.as_str()).collect::<Vec<_>>(), ["Approve", "Reject"], "live buttons");
    let approve = tg_buttons(&fresh)[0].1.clone();
    tg_press(&h, 3, OWNER, OWNER, &approve);
    until(|| !h.fake.calls("answerCallbackQuery").is_empty()).await;
    assert_eq!(h.fake.calls("answerCallbackQuery")[0].body["text"], "Approved.", "the new buttons decide");
}

#[tokio::test]
async fn a_snooze_the_draft_cannot_have_leaves_the_buttons_alive_and_says_why() {
    let h = harness().await;
    telegram_on(&h).await;
    let d = offered(&h, "Re: past its deadline").await;
    let approve = tg_buttons(&h.fake.calls("sendMessage")[0])[0].1.clone();
    let mut run = h.e.store().get_run(&d.run_id).await.expect("run");
    run.deadline =
        Some(hangar_core::model::Deadline { at: chrono::Utc::now() - chrono::Duration::hours(1), what: "the vote closed".into() });
    h.e.store().save_run(run).await.expect("deadline");
    tg_say(&h, 1, OWNER, OWNER, Some(1), "snooze 1h");
    until(|| tg_answers(&h).len() == 1).await;
    assert!(text_of(&tg_answers(&h)[0]).contains("decide it instead"), "{}", text_of(&tg_answers(&h)[0]));
    assert!(!h.e.is_snoozed("draft", &d.id).await);
    assert!(h.fake.calls("editMessageText").is_empty(), "the message is as it was");
    // The offer is still open and its button still decides.
    assert_eq!(h.e.store().offers_for(&d.id).await.expect("offers").iter().filter(|o| o.state == "open").count(), 1);
    tg_press(&h, 2, OWNER, OWNER, &approve);
    status_is(&h.e, &d.id, DraftStatus::Sent).await;
}

#[tokio::test]
async fn the_slack_steps_for_replies_are_those_of_the_configured_kind_of_conversation() {
    let h = harness().await;
    h.e.set_alert_channel(ChannelKind::Slack, Some(Secret::Slack { url: SLACK_WEBHOOK.into() }), vec![Kind::Approval])
        .await
        .expect("slack");
    h.e.set_alert_channel(ChannelKind::Telegram, Some(Secret::Telegram { token: TOKEN.into(), chat: OWNER.into() }), vec![Kind::Approval])
        .await
        .expect("telegram");
    h.e.set_alert_interactive(ChannelKind::Telegram, OWNER.into(), None, None, None).await.expect("telegram interactive");
    for (channel, want) in [("D02ABCD8Q", vec![("message.im", "im:history")])] {
        h.e.set_alert_interactive(ChannelKind::Slack, SLACK_USER.into(), Some(BOT.into()), Some(APP.into()), Some(channel.into()))
            .await
            .expect("interactive");
        let view = h.e.alerts_view().await;
        let slack = view.channels.iter().find(|c| c.channel == ChannelKind::Slack).and_then(|c| c.interactive.as_ref()).expect("slack");
        let got: Vec<_> = slack.replies_setup.iter().flatten().map(|o| (o.event, o.scope)).collect();
        assert_eq!(got, want, "{channel}");
    }
    let view = h.e.alerts_view().await;
    let tg = view.channels.iter().find(|c| c.channel == ChannelKind::Telegram).and_then(|c| c.interactive.as_ref()).expect("telegram");
    assert!(tg.replies_setup.is_none(), "Telegram needs nothing");
}

#[tokio::test]
async fn why_is_not_shown_for_a_draft_a_chat_may_not_carry_and_a_shared_channel_gets_only_the_reason() {
    let h = harness().await;
    telegram_on(&h).await;
    let d = offered(&h, "Re: held").await;
    h.e.store().trip("vote", &d.run_id).await.expect("held");
    tg_say(&h, 1, OWNER, OWNER, Some(1), "why");
    until(|| tg_answers(&h).len() == 1).await;
    let t = text_of(&tg_answers(&h)[0]);
    assert!(t.starts_with("Not shown here: its automation is held") && t.ends_with("Open it in Hangar."), "{t}");
    assert!(!t.contains("You asked to weigh in") && !t.contains("The run"), "nothing of the draft: {t}");
    assert!(audit_of(&h.e, &format!("draft:{}", d.id)).await.iter().any(|a| a.action == "remote.refused" && a.detail["by"] == "reply"));
}

#[tokio::test]
async fn strangers_replies_never_take_the_slots_an_owners_press_needs() {
    let h = harness().await;
    telegram_on(&h).await;
    let d = offered(&h, "Re: flooded").await;
    let approve = tg_buttons(&h.fake.calls("sendMessage")[0])[0].1.clone();
    // Far more strangers than slots, and the owner's press, all in one batch of updates.
    for n in 1..=30 {
        tg_say(&h, n, "777", OWNER, Some(1), "reject: not yours");
    }
    tg_press(&h, 99, OWNER, OWNER, &approve);
    until(|| h.fake.calls("answerCallbackQuery").iter().any(|c| c.body["callback_query_id"] == "cq99")).await;
    assert_eq!(answer_to(&h, "cq99"), "Approved.", "never told Hangar is busy");
    status_is(&h.e, &d.id, DraftStatus::Sent).await;
    assert!(tg_answers(&h).is_empty(), "and not a word to a stranger");
}

#[tokio::test]
async fn a_slack_reply_is_stored_as_typed_not_as_slack_wrote_it() {
    let h = harness().await;
    slack_on(&h).await;
    let d = propose(&h, "reply", "Re: entities", "text").await;
    offers_posted(&h.e, &d.id, 1).await;
    let ts = h.e.store().offers_for(&d.id).await.expect("offers")[0].message_ref.clone();
    until(|| h.e.chat_status(ChannelKind::Slack).is_some_and(|s| s.state == "listening")).await;
    h.fake.ws_send(&slack_say(
        SLACK_USER,
        SLACK_CHAT,
        Some(&ts),
        "1.1",
        "reject: R&amp;D &lt;b&gt;, see &lt;<https://x.example/a|the doc>&gt;",
        "e1",
        json!({}),
    ));
    status_is(&h.e, &d.id, DraftStatus::Rejected).await;
    // The answer is posted once the rejection is done, reason written: the status alone is claimed first.
    until(|| h.fake.calls("chat.postMessage").iter().any(|c| c.body.get("thread_ts").is_some())).await;
    let stored = h.e.store().get_draft(&d.id).await.expect("draft");
    assert_eq!(stored.outcome.as_deref(), Some("Rejected: R&D <b>, see <the doc (https://x.example/a)>"));
    let said = text_of(&h.fake.calls("chat.postMessage").into_iter().find(|c| c.body.get("thread_ts").is_some()).expect("answer"));
    assert!(said.contains("┃ R&amp;D &lt;b&gt;, see &lt;the doc (https://x.example/a)&gt;"), "escaped once, for Slack: {said}");
    // The 500 characters are counted on what was typed: 400 `&` are 2000 characters on Slack's wire.
    let b = propose(&h, "reply", "Re: long", "text").await;
    offers_posted(&h.e, &b.id, 1).await;
    let tsb = h.e.store().offers_for(&b.id).await.expect("offers")[0].message_ref.clone();
    h.fake.ws_send(&slack_say(SLACK_USER, SLACK_CHAT, Some(&tsb), "2.1", &format!("reject: {}", "&amp;".repeat(400)), "e2", json!({})));
    status_is(&h.e, &b.id, DraftStatus::Rejected).await;
}

// ---- the re-offer settles once (#80) ------------------------------------------------------

/// A draft offered in Telegram and snoozed by a reply for an hour; the draft, with that time passed.
async fn snoozed_and_due(h: &H, subject: &str) -> Draft {
    let d = offered(h, subject).await;
    let m = message_of(h, &d).await;
    let before = tg_answers(h).len();
    tg_say(h, 50 + before as i64, OWNER, OWNER, Some(m), "snooze 1h");
    until(|| tg_answers(h).len() == before + 1).await;
    h.clock.advance(Duration::from_secs(2 * 3600));
    d
}

#[tokio::test]
async fn a_draft_the_gate_refuses_for_good_is_asked_once_and_audited_once() {
    let h = harness_manual().await;
    telegram_on(&h).await;
    let d = snoozed_and_due(&h, "Re: held meanwhile").await;
    h.e.store().trip("vote", &d.run_id).await.expect("held");
    let posted = h.fake.calls("sendMessage").len();
    for _ in 0..6 {
        h.e.return_snoozes(h.clock.now()).await;
    }
    assert_eq!(h.fake.calls("sendMessage").len(), posted, "nothing is posted for a held run");
    let refused = audit_of(&h.e, &format!("draft:{}", d.id)).await.into_iter().filter(|a| a.action == "remote.not_offered").count();
    assert_eq!(refused, 1, "one audit row however many passes run");
    assert!(
        h.e.store().reoffer_state(&format!("draft:{}", d.id)).await.expect("state").settled_at.is_some(),
        "settled: it stays in the Inbox"
    );
    assert_eq!(h.e.store().offers_for(&d.id).await.expect("offers").len(), 1);
}

#[tokio::test]
async fn quiet_hours_defer_the_re_offer_without_settling_it_and_it_is_posted_once() {
    use chrono::Duration as Dur;
    let h = harness_manual().await;
    telegram_on(&h).await;
    let d = snoozed_and_due(&h, "Re: quiet").await;
    let key = format!("draft:{}", d.id);
    h.e.set_alert_quiet(Some(ChannelKind::Telegram), hangar_engine::quiet::window_around(h.clock.local(), Dur::hours(1), Dur::hours(1)))
        .await
        .expect("quiet");
    let posted = h.fake.calls("sendMessage").len();
    for _ in 0..3 {
        h.e.return_snoozes(h.clock.now()).await;
    }
    assert_eq!(h.fake.calls("sendMessage").len(), posted);
    let state = h.e.store().reoffer_state(&key).await.expect("state");
    assert_eq!((state.settled_at, state.tries), (None, 0), "held by the time: nothing recorded, asked again later");
    assert!(audit_of(&h.e, &key).await.iter().all(|a| a.action != "remote.not_offered"));
    h.e.set_alert_quiet(Some(ChannelKind::Telegram), hangar_core::alerts::Quiet::default()).await.expect("no quiet");
    for _ in 0..4 {
        h.e.return_snoozes(h.clock.now()).await;
    }
    offers_posted(&h.e, &d.id, 2).await;
    assert_eq!(h.fake.calls("sendMessage").len(), posted + 1, "posted once");
    assert!(h.e.store().reoffer_state(&key).await.expect("state").settled_at.is_some());
}

#[tokio::test]
async fn a_chat_that_refuses_the_post_is_tried_again_with_backoff_not_every_pass() {
    let h = harness_manual().await;
    telegram_on(&h).await;
    let d = snoozed_and_due(&h, "Re: chat down").await;
    let key = format!("draft:{}", d.id);
    h.fake.set_down(true);
    let base = h.fake.calls("sendMessage").len();
    let tries = |h: &H| h.fake.calls("sendMessage").len() - base;
    let passes = |h: &H| {
        let e = h.e.clone();
        let now = h.clock.now();
        async move {
            for _ in 0..5 {
                e.return_snoozes(now).await;
            }
        }
    };
    passes(&h).await;
    assert_eq!(tries(&h), 1, "one try however many passes");
    h.clock.advance(Duration::from_secs(61));
    passes(&h).await;
    assert_eq!(tries(&h), 2, "after a minute");
    h.clock.advance(Duration::from_secs(61));
    passes(&h).await;
    assert_eq!(tries(&h), 2, "the wait doubled: two minutes, not one");
    h.clock.advance(Duration::from_secs(61));
    passes(&h).await;
    assert_eq!(tries(&h), 3);
    let state = h.e.store().reoffer_state(&key).await.expect("state");
    assert_eq!((state.tries, state.settled_at.is_none()), (3, true), "counted on the row");
    assert!(state.after.is_some_and(|t| t > h.clock.now() + chrono::Duration::minutes(3)), "the next wait is four minutes");
    // The chat is back: the next try is after the wait, and it posts, once.
    h.fake.set_down(false);
    h.clock.advance(Duration::from_secs(3600));
    passes(&h).await;
    offers_posted(&h.e, &d.id, 2).await;
    assert_eq!(tries(&h), 4);
    assert!(h.e.store().reoffer_state(&key).await.expect("state").settled_at.is_some());
}

#[tokio::test]
async fn snoozing_again_starts_a_new_re_offer_that_is_made_when_that_snooze_ends() {
    let h = harness_manual().await;
    telegram_on(&h).await;
    let d = snoozed_and_due(&h, "Re: twice").await;
    let key = format!("draft:{}", d.id);
    h.e.return_snoozes(h.clock.now()).await;
    offers_posted(&h.e, &d.id, 2).await;
    assert!(h.e.store().reoffer_state(&key).await.expect("state").settled_at.is_some());
    // The fresh message is snoozed again: the new snooze starts with nothing settled, and is re-offered in turn.
    let fresh = message_of(&h, &d).await;
    let before = tg_answers(&h).len();
    tg_say(&h, 90, OWNER, OWNER, Some(fresh), "snooze 1h");
    until(|| tg_answers(&h).len() == before + 1).await;
    let state = h.e.store().reoffer_state(&key).await.expect("state");
    assert_eq!(
        (state.settled_at, state.tries, state.after, state.on),
        (None, 0, None, vec!["telegram".to_string()]),
        "reset by the new snooze, with its own chat"
    );
    h.clock.advance(Duration::from_secs(2 * 3600));
    h.e.return_snoozes(h.clock.now()).await;
    offers_posted(&h.e, &d.id, 3).await;
    assert!(h.e.store().reoffer_state(&key).await.expect("state").settled_at.is_some());
}

// ---- #85: the polish batch for #80 --------------------------------------------------------

/// The same Slack delivery again, as Slack retries one: the event carries an id beside it.
fn with_event_id(raw: String, id: &str) -> String {
    let mut v: Value = serde_json::from_str(&raw).expect("json");
    v["payload"]["event_id"] = json!(id);
    v.to_string()
}

#[tokio::test]
async fn a_snooze_from_anywhere_closes_every_open_message_of_the_draft() {
    use hangar_engine::snooze::SnoozeFor;
    let h = harness().await;
    telegram_on(&h).await;
    slack_on(&h).await;
    // From the Inbox: both chats' messages say so, and nothing is "decided".
    let a = propose(&h, "reply", "Re: inbox snooze", "text").await;
    until(|| h.fake.calls("sendMessage").len() == 1 && h.fake.calls("chat.postMessage").len() == 1).await;
    offer_finished(&h, "telegram", 1).await;
    offer_finished(&h, "slack", 1).await;
    offers_posted(&h.e, &a.id, 2).await;
    h.e.snooze("draft", &a.id, SnoozeFor::Preset("3h".into()), false).await.expect("snoozed");
    until(|| h.fake.calls("editMessageText").len() == 1 && h.fake.calls("chat.update").len() == 1).await;
    assert!(
        text_of(&h.fake.calls("editMessageText")[0]).starts_with("Hangar: snoozed until "),
        "{}",
        text_of(&h.fake.calls("editMessageText")[0])
    );
    assert!(text_of(&h.fake.calls("chat.update")[0]).contains("snoozed until"));
    let offers = h.e.store().offers_for(&a.id).await.expect("offers");
    assert!(offers.iter().all(|o| o.state == "closed" && o.decided_via.is_none()), "closed, and nothing was decided: {offers:?}");
    // By a reply in one chat: the other chat's message is closed too.
    let b = propose(&h, "reply", "Re: reply snooze", "text").await;
    until(|| h.fake.calls("sendMessage").len() == 2 && h.fake.calls("chat.postMessage").len() == 2).await;
    offer_finished(&h, "telegram", 2).await;
    offer_finished(&h, "slack", 2).await;
    offers_posted(&h.e, &b.id, 2).await;
    let m = message_of_in(&h, &b, ChannelKind::Telegram).await;
    tg_say(&h, 1, OWNER, OWNER, Some(m), "snooze 1h");
    until(|| h.fake.calls("chat.update").len() == 2).await;
    assert!(text_of(&h.fake.calls("chat.update")[1]).contains("snoozed until"), "Slack's message follows Telegram's snooze");
    assert!(h.e.store().offers_for(&b.id).await.expect("offers").iter().all(|o| o.state == "closed"));
}

async fn message_of_in(h: &H, d: &Draft, channel: ChannelKind) -> i64 {
    h.e.store()
        .offers_for(&d.id)
        .await
        .expect("offers")
        .into_iter()
        .find(|o| o.channel == channel)
        .expect("offer")
        .message_ref
        .parse()
        .expect("id")
}

#[tokio::test]
async fn a_delivery_that_arrives_twice_is_read_once() {
    let h = harness().await;
    telegram_on(&h).await;
    let d = offered(&h, "Re: twice").await;
    let update = json!({ "update_id": 77, "message": { "message_id": 177, "from": { "id": OWNER.parse::<i64>().unwrap_or(0) }, "chat": { "id": OWNER.parse::<i64>().unwrap_or(0) }, "text": "why", "reply_to_message": { "message_id": 1 } } });
    h.fake.push_update(update.clone());
    until(|| tg_answers(&h).len() == 1).await;
    h.fake.push_update(update);
    settle(&h).await;
    assert_eq!(tg_answers(&h).len(), 1, "no second answer");
    let reads = audit_of(&h.e, &format!("draft:{}", d.id)).await.iter().filter(|a| a.action == "remote.reply").count();
    assert_eq!(reads, 1, "one audit line");
    assert_eq!(friction_replies(&h).await, ["why"]);

    // Slack: a retry carries the same event id.
    let h = harness().await;
    slack_on(&h).await;
    let d = propose(&h, "reply", "Re: retried", "text").await;
    offers_posted(&h.e, &d.id, 1).await;
    let ts = h.e.store().offers_for(&d.id).await.expect("offers")[0].message_ref.clone();
    until(|| h.e.chat_status(ChannelKind::Slack).is_some_and(|s| s.state == "listening")).await;
    let event = with_event_id(slack_say(SLACK_USER, SLACK_CHAT, Some(&ts), "1.1", "why", "e1", json!({})), "Ev1");
    h.fake.ws_send(&event);
    until(|| h.fake.calls("chat.postMessage").iter().any(|c| c.body.get("thread_ts").is_some())).await;
    h.fake.ws_send(&event);
    until(|| h.fake.acks().len() >= 2).await;
    tokio::time::sleep(Duration::from_millis(150)).await;
    let answers = h.fake.calls("chat.postMessage").into_iter().filter(|c| c.body.get("thread_ts").is_some()).count();
    assert_eq!(answers, 1, "Slack's retry is not answered again");
}

#[tokio::test]
async fn a_forwarded_message_or_one_sent_through_a_bot_is_not_a_typed_reply() {
    let h = harness().await;
    telegram_on(&h).await;
    let d = offered(&h, "Re: forwarded").await;
    for (n, extra) in [
        (1, json!({ "forward_origin": { "type": "user" } })),
        (2, json!({ "forward_date": 1_700_000_000 })),
        (3, json!({ "via_bot": { "id": 5, "is_bot": true } })),
        (4, json!({ "is_automatic_forward": true })),
    ] {
        let mut m = json!({ "message_id": 100 + n, "from": { "id": OWNER.parse::<i64>().unwrap_or(0) }, "chat": { "id": OWNER.parse::<i64>().unwrap_or(0) }, "text": "reject: forwarded", "reply_to_message": { "message_id": 1 } });
        m.as_object_mut().expect("object").extend(extra.as_object().expect("object").clone());
        h.fake.push_update(json!({ "update_id": n, "message": m }));
    }
    settle(&h).await;
    assert!(tg_answers(&h).is_empty());
    assert_eq!(status_of(&h, &d).await, DraftStatus::Pending);
    assert!(friction_replies(&h).await.is_empty());
    tg_say(&h, 5, OWNER, OWNER, Some(1), "why");
    until(|| tg_answers(&h).len() == 1).await;
}

#[tokio::test]
async fn a_rejection_by_reply_says_so_on_the_decision_and_in_the_audit_and_a_button_does_not() {
    let h = harness().await;
    telegram_on(&h).await;
    let by_reply = offered(&h, "Re: by reply").await;
    let by_button = offered(&h, "Re: by button").await;
    let reject_button = tg_buttons(&h.fake.calls("sendMessage")[1])[1].1.clone();
    tg_say(&h, 1, OWNER, OWNER, Some(1), "reject: no");
    status_is(&h.e, &by_reply.id, DraftStatus::Rejected).await;
    tg_press(&h, 2, OWNER, OWNER, &reject_button);
    status_is(&h.e, &by_button.id, DraftStatus::Rejected).await;
    for (d, by) in [(&by_reply, Some("reply")), (&by_button, None)] {
        // The offers are closed (and where it was decided written) just after the draft's own status changes.
        for _ in 0..300 {
            if h.e.store().decided_via(&d.id).await.ok().flatten().is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let view = h.e.remote_view(&h.e.store().get_draft(&d.id).await.expect("draft")).await;
        assert_eq!((view.decided_via, view.decided_by.as_deref()), (Some(Via::Telegram), by));
        let log = audit_of(&h.e, &format!("draft:{}", d.id)).await;
        let rejected = log.iter().find(|a| a.action == "draft.rejected").expect("rejected");
        assert_eq!(rejected.detail["by"].as_str(), by, "{rejected:?}");
    }
}

#[tokio::test]
async fn an_owner_reply_that_finds_every_slot_taken_is_told_hangar_is_busy() {
    let t = harness().await;
    telegram_on(&t).await;
    let mut messages = vec![];
    for i in 0..9 {
        let d = propose(&t, "reply", &format!("Re: busy {i}"), "text").await;
        offers_posted(&t.e, &d.id, 1).await;
        messages.push(message_of(&t, &d).await);
    }
    // Each snooze ends by editing its message, which the stand-in does slowly, so eight slots stay taken.
    t.fake.set(|s| s.slow_ms = 1500);
    for (i, m) in messages.iter().enumerate() {
        tg_say(&t, i as i64 + 1, OWNER, OWNER, Some(*m), "snooze 1h");
    }
    until(|| tg_answers(&t).iter().any(|c| text_of(c).starts_with("Hangar is busy"))).await;
}

#[tokio::test]
async fn heard_counts_a_persons_message_and_a_replies_time_is_its_own() {
    let h = harness().await;
    slack_on(&h).await;
    let d = propose(&h, "reply", "Re: heard", "text").await;
    offers_posted(&h.e, &d.id, 1).await;
    let ts = h.e.store().offers_for(&d.id).await.expect("offers")[0].message_ref.clone();
    until(|| h.e.chat_status(ChannelKind::Slack).is_some_and(|s| s.state == "listening")).await;
    // Hangar's own post comes back as an event, as does a bot's: neither says people's messages arrive.
    h.fake.ws_send(&slack_say("B0HANGAR", SLACK_CHAT, Some(&ts), "1.1", "an answer", "e1", json!({ "bot_id": "B1" })));
    h.fake.ws_send(&slack_say("U0X", SLACK_CHAT, None, "1.2", "a bot", "e2", json!({ "subtype": "bot_message" })));
    // Hangar's own edit: a message_changed event whose bot id is on the message inside it, and whose subtype is not bot_message.
    h.fake.ws_send(&slack_say(
        "U0X",
        SLACK_CHAT,
        Some(&ts),
        "1.2b",
        "edited",
        "e2b",
        json!({ "subtype": "message_changed", "message": { "bot_id": "B1", "text": "edited" } }),
    ));
    until(|| h.fake.acks().len() >= 3).await;
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert!(h.e.chat_status(ChannelKind::Slack).is_some_and(|s| s.last_reply.is_none()), "not heard yet");
    h.fake.ws_send(&slack_say("U0OTHER", SLACK_CHAT, None, "1.3", "hello", "e3", json!({})));
    until(|| h.e.chat_status(ChannelKind::Slack).is_some_and(|s| s.last_reply.is_some())).await;
    assert!(h.e.chat_status(ChannelKind::Slack).is_some_and(|s| s.last_owner_reply.is_none()), "nobody replied to an offer yet");
    // A Slack answer to a closed message carries the way to the draft.
    h.fake.ws_send(&slack_say(SLACK_USER, SLACK_CHAT, Some(&ts), "1.4", "reject", "e4", json!({})));
    status_is(&h.e, &d.id, DraftStatus::Rejected).await;
    h.fake.ws_send(&slack_say(SLACK_USER, SLACK_CHAT, Some(&ts), "1.5", "why", "e5", json!({})));
    until(|| h.fake.calls("chat.postMessage").iter().filter(|c| c.body.get("thread_ts").is_some()).count() == 2).await;
    let closed = h
        .fake
        .calls("chat.postMessage")
        .iter()
        .filter(|c| c.body.get("thread_ts").is_some())
        .map(text_of)
        .find(|t| t.contains("Already decided"))
        .expect("the answer to the closed message");
    assert!(closed.contains("Open in Hangar: http") && closed.contains(&format!("#/inbox/{}", d.id)), "{closed}");
}

#[tokio::test]
async fn a_telegram_message_from_a_bot_is_not_a_message_heard() {
    let h = harness().await;
    telegram_on(&h).await;
    until(|| h.e.chat_status(ChannelKind::Telegram).is_some_and(|s| s.state == "listening")).await;
    h.fake.push_update(
        json!({ "update_id": 1, "message": { "message_id": 5, "from": { "id": 9, "is_bot": true }, "chat": { "id": 9 }, "text": "x" } }),
    );
    // A channel post has no sender, and a service message (someone joined) has no text: neither is a person writing.
    h.fake.push_update(json!({ "update_id": 3, "message": { "message_id": 7, "chat": { "id": 9 }, "text": "x" } }));
    h.fake.push_update(json!({ "update_id": 4, "message": { "message_id": 8, "from": { "id": 9, "is_bot": false }, "chat": { "id": 9 }, "new_chat_members": [{ "id": 3 }] } }));
    settle(&h).await;
    assert!(h.e.chat_status(ChannelKind::Telegram).is_some_and(|s| s.last_reply.is_none()));
    h.fake.push_update(
        json!({ "update_id": 2, "message": { "message_id": 6, "from": { "id": 9, "is_bot": false }, "chat": { "id": 9 }, "text": "x" } }),
    );
    until(|| h.e.chat_status(ChannelKind::Telegram).is_some_and(|s| s.last_reply.is_some())).await;
}

// ---- the last review round (#80) ----------------------------------------------------------

#[tokio::test]
async fn an_inbox_snooze_is_offered_again_in_each_chat_whose_message_it_closed() {
    use hangar_engine::snooze::SnoozeFor;
    let h = harness_manual().await;
    telegram_on(&h).await;
    slack_on(&h).await;
    let d = propose(&h, "reply", "Re: from the inbox", "text").await;
    until(|| h.fake.calls("sendMessage").len() == 1 && h.fake.calls("chat.postMessage").len() == 1).await;
    offer_finished(&h, "telegram", 1).await;
    offer_finished(&h, "slack", 1).await;
    offers_posted(&h.e, &d.id, 2).await;
    h.e.snooze("draft", &d.id, SnoozeFor::Preset("1h".into()), false).await.expect("snoozed in the inbox");
    h.clock.advance(Duration::from_secs(2 * 3600));
    for _ in 0..3 {
        h.e.return_snoozes(h.clock.now()).await;
    }
    offers_posted(&h.e, &d.id, 4).await;
    let open: Vec<_> =
        h.e.store().offers_for(&d.id).await.expect("offers").into_iter().filter(|o| o.state == "open").map(|o| o.channel).collect();
    assert_eq!(open.len(), 2, "one fresh offer in each chat, once: {open:?}");
    assert!(open.contains(&ChannelKind::Telegram) && open.contains(&ChannelKind::Slack));
    assert!(h.e.store().reoffer_state(&format!("draft:{}", d.id)).await.expect("state").settled_at.is_some());
}

#[tokio::test]
async fn a_snooze_that_lands_while_the_offer_is_being_posted_closes_it_when_it_is_posted() {
    use hangar_engine::snooze::SnoozeFor;
    let h = harness().await;
    telegram_on(&h).await;
    let (arrived, release) = (Arc::new(tokio::sync::Notify::new()), Arc::new(tokio::sync::Notify::new()));
    h.fake.set(|s| s.send_gate = Some((arrived.clone(), release.clone())));
    let d = propose(&h, "reply", "Re: snoozed mid-post", "text").await;
    arrives(&arrived).await;
    // The message has no id yet: the snooze cannot close it.
    h.e.snooze("draft", &d.id, SnoozeFor::Preset("3h".into()), false).await.expect("snoozed");
    release.notify_one();
    until(|| h.fake.calls("editMessageText").iter().any(|c| text_of(c).contains("snoozed until"))).await;
    let offers = h.e.store().offers_for(&d.id).await.expect("offers");
    assert!(offers.iter().all(|o| o.state == "closed" && o.decided_via.is_none()), "{offers:?}");
}

#[tokio::test]
async fn busy_is_said_only_to_a_reply_to_a_live_offer() {
    let t = harness().await;
    telegram_on(&t).await;
    let mut messages = vec![];
    for i in 0..9 {
        let d = propose(&t, "reply", &format!("Re: busy {i}"), "text").await;
        offers_posted(&t.e, &d.id, 1).await;
        messages.push(message_of(&t, &d).await);
    }
    t.fake.set(|s| s.slow_ms = 1500);
    for (i, m) in messages.iter().enumerate() {
        tg_say(&t, i as i64 + 1, OWNER, OWNER, Some(*m), "snooze 1h");
    }
    // The tenth names a message that is no offer: nothing to say to it, busy or not.
    tg_say(&t, 10, OWNER, OWNER, Some(777), "why");
    until(|| tg_answers(&t).iter().any(|c| text_of(c).starts_with("Hangar is busy"))).await;
    settle(&t).await;
    let busy = tg_answers(&t).iter().filter(|c| text_of(c).starts_with("Hangar is busy")).count();
    assert_eq!(busy, 1, "the ninth live reply only");
}

#[tokio::test]
async fn a_reply_whose_answer_could_not_be_posted_is_read_again_when_delivered_again() {
    let h = harness().await;
    telegram_on(&h).await;
    let d = offered(&h, "Re: transient").await;
    let update = json!({ "update_id": 31, "message": { "message_id": 131, "from": { "id": OWNER.parse::<i64>().unwrap_or(0) }, "chat": { "id": OWNER.parse::<i64>().unwrap_or(0) }, "text": "why", "reply_to_message": { "message_id": 1 } } });
    // The first answer fails at the chat.
    let (arrived, release) = (Arc::new(tokio::sync::Notify::new()), Arc::new(tokio::sync::Notify::new()));
    h.fake.set(|s| {
        s.send_gate = Some((arrived.clone(), release.clone()));
        s.fail_gated = true;
    });
    h.fake.push_update(update.clone());
    arrives(&arrived).await;
    release.notify_one();
    until(|| tg_answers(&h).len() == 1).await;
    tokio::time::sleep(Duration::from_millis(150)).await;
    // Delivered again, it is read again and answered.
    h.fake.push_update(update);
    until(|| tg_answers(&h).len() == 2).await;
    assert_eq!(audit_of(&h.e, &format!("draft:{}", d.id)).await.iter().filter(|a| a.action == "remote.reply").count(), 2);
}

#[tokio::test]
async fn a_changed_bot_starts_its_deliveries_afresh() {
    let h = harness().await;
    telegram_on(&h).await;
    let d = offered(&h, "Re: before").await;
    let at = |n: i64, to: i64| json!({ "update_id": n, "message": { "message_id": 100 + n, "from": { "id": OWNER.parse::<i64>().unwrap_or(0) }, "chat": { "id": OWNER.parse::<i64>().unwrap_or(0) }, "text": "why", "reply_to_message": { "message_id": to } } });
    h.fake.push_update(at(5, 1));
    until(|| tg_answers(&h).len() == 1).await;
    // A new bot: its update ids start again, and its first update 5 is not the old one's.
    let new_bot = "987654321:AAEzyxwvutsrqponmlkjihgfedcba9876";
    h.e.set_alert_channel(
        ChannelKind::Telegram,
        Some(Secret::Telegram { token: new_bot.into(), chat: OWNER.into() }),
        vec![Kind::Approval],
    )
    .await
    .expect("new bot");
    let d2 = propose(&h, "reply", "Re: after", "text").await;
    offers_posted(&h.e, &d2.id, 1).await;
    until(|| h.e.chat_status(ChannelKind::Telegram).is_some_and(|s| s.state == "listening")).await;
    let m2 =
        h.e.store()
            .offers_for(&d2.id)
            .await
            .expect("offers")
            .into_iter()
            .find(|o| o.state == "open")
            .expect("open")
            .message_ref
            .parse::<i64>()
            .expect("id");
    h.fake.push_update(at(5, m2));
    until(|| tg_answers(&h).len() == 2).await;
    let _ = d;
}

#[tokio::test]
async fn a_chat_turned_off_while_a_draft_was_snoozed_settles_its_re_offer_without_posting() {
    let h = harness_manual().await;
    telegram_on(&h).await;
    let d = snoozed_and_due(&h, "Re: chat turned off").await;
    let key = format!("draft:{}", d.id);
    h.e.remove_alert_interactive(ChannelKind::Telegram).await.expect("off");
    let posted = h.fake.calls("sendMessage").len();
    h.e.return_snoozes(h.clock.now()).await;
    h.e.return_snoozes(h.clock.now()).await;
    assert_eq!(h.fake.calls("sendMessage").len(), posted, "nothing to post to");
    assert!(h.e.store().reoffer_state(&key).await.expect("state").settled_at.is_some(), "settled: the draft waits in the Inbox");
}

#[tokio::test]
async fn an_offer_is_not_made_twice_after_a_snooze_when_another_path_already_made_it() {
    let h = harness_manual().await;
    telegram_on(&h).await;
    let d = snoozed_and_due(&h, "Re: offered meanwhile").await;
    let key = format!("draft:{}", d.id);
    // The delivery check (or anything else) offers it first, after the snooze ended.
    h.e.return_snoozes(h.clock.now()).await;
    offers_posted(&h.e, &d.id, 2).await;
    let posted = h.fake.calls("sendMessage").len();
    h.e.offer_checked(&d.id).await;
    h.e.return_snoozes(h.clock.now()).await;
    assert_eq!(h.fake.calls("sendMessage").len(), posted);
    assert!(h.e.store().reoffer_state(&key).await.expect("state").settled_at.is_some());
}

// ---- one notification per alert and channel, whatever the interleaving (#68) ---------------------------------------

/// What the chat was told about one alert: the posts it accepted (an offer), the plain alerts and the folded messages sent
/// to it. `refused` is how many of the chat's posts were turned away, which are not notifications.
fn told(h: &H, refused: usize) -> usize {
    h.fake.calls("sendMessage").len() - refused + h.sender.requests().len()
}

/// A draft whose alert quiet hours held for Telegram (the row is `quiet`), the hours now lifted, so every path below can
/// act on that one row. The window is lifted for the check; the digest pass runs at a time after any window.
async fn held_row() -> (H, Draft, String) {
    use chrono::Duration as Dur;
    let h = harness().await;
    telegram_on(&h).await;
    h.e.set_alert_channel(
        ChannelKind::Telegram,
        Some(Secret::Telegram { token: TOKEN.into(), chat: OWNER.into() }),
        vec![Kind::RunFailed, Kind::Approval],
    )
    .await
    .expect("kinds");
    h.e.set_alert_quiet(Some(ChannelKind::Telegram), hangar_engine::quiet::window_around(h.clock.local(), Dur::hours(1), Dur::hours(1)))
        .await
        .expect("quiet");
    let d = propose(&h, "reply", "Re: x", "text").await;
    until(|| {
        let e = h.e.clone();
        futures::executor::block_on(async move { e.store().quiet_waiting(ChannelKind::Telegram).await.unwrap_or(0) }) == 1
    })
    .await;
    h.e.set_alert_quiet(Some(ChannelKind::Telegram), Default::default()).await.expect("lifted");
    let alert = approval_alert_id(&h, &d.id).await;
    (h, d, alert)
}

#[derive(Clone, Copy, Debug)]
enum Step {
    /// The delivery check offers the draft.
    Check,
    /// The pass that releases what was held (the digest and quiet hours).
    Release,
    /// The sweep of abandoned claims (every tick).
    Sweep,
    /// A start: put back what a stopped process claimed, send what it left unsent.
    Start,
}

async fn run(h: &H, p: Step, d: &Draft) {
    use chrono::Duration as Dur;
    match p {
        Step::Check => h.e.offer_checked(&d.id).await,
        Step::Release => {
            h.e.send_digests_at(h.clock.local() + Dur::hours(3)).await;
        }
        Step::Sweep => h.e.remote_upkeep().await,
        Step::Start => {
            h.e.resume_alerts().await;
        }
    }
}

fn orders(of: &[Step]) -> Vec<Vec<Step>> {
    if of.len() <= 1 {
        return vec![of.to_vec()];
    }
    let mut out = vec![];
    for i in 0..of.len() {
        let mut rest = of.to_vec();
        let first = rest.remove(i);
        for mut tail in orders(&rest) {
            tail.insert(0, first);
            out.push(tail);
        }
    }
    out
}

const ALL: [Step; 4] = [Step::Check, Step::Release, Step::Sweep, Step::Start];

/// Every order of the four paths over one held row, with the chat taking the posts, and again with it refusing them: the
/// channel is told once. Then the last pass of every kind runs after a lease: nothing more is sent.
#[tokio::test]
async fn no_order_of_the_paths_tells_a_channel_zero_or_two_times() {
    for order in orders(&ALL) {
        for down in [false, true] {
            let (h, d, alert) = held_row().await;
            h.fake.set_down(down);
            for p in &order {
                run(&h, *p, &d).await;
            }
            // A holder that stopped mid-way, if any, is finished once its lease is out.
            h.e.store().age_claims(30).await.expect("aged");
            for p in [Step::Sweep, Step::Release, Step::Sweep] {
                run(&h, p, &d).await;
            }
            let refused = if down { h.fake.calls("sendMessage").len() } else { 0 };
            assert_eq!(told(&h, refused), 1, "{order:?} down={down}: {:?}", h.sender.requests());
            let state = row_state(&h, &alert).await;
            assert!(matches!(state.as_str(), "offered" | "digested"), "{order:?} down={down}: the row ended `{state}`");
        }
    }
}

/// The holder of the claim is held inside its post (an offer made by the delivery check) while every other path runs: the
/// losers deliver nothing, whether the holder's post then works or is refused. In the refused case the holder gives the row
/// back and the next pass tells it, once.
#[tokio::test]
async fn a_holder_inside_its_post_is_never_overtaken_by_the_other_paths() {
    for fails in [false, true] {
        for order in orders(&[Step::Release, Step::Sweep, Step::Start]) {
            let (h, d, alert) = held_row().await;
            let (arrived, release) = (Arc::new(tokio::sync::Notify::new()), Arc::new(tokio::sync::Notify::new()));
            h.fake.set(|s| {
                s.send_gate = Some((arrived.clone(), release.clone()));
                s.fail_gated = fails;
            });
            let holder = {
                let (e, id) = (h.e.clone(), d.id.clone());
                tokio::spawn(async move { e.offer_checked(&id).await })
            };
            arrives(&arrived).await;
            assert_eq!(row_state(&h, &alert).await, "offering");
            for p in &order {
                run(&h, *p, &d).await;
            }
            assert_eq!(told(&h, 1), 0, "{order:?}: the others delivered while the holder was posting: {:?}", h.sender.requests());
            release.notify_one();
            holder.await.expect("holder");
            if fails {
                run(&h, Step::Release, &d).await;
            }
            assert_eq!(told(&h, usize::from(fails)), 1, "{order:?} fails={fails}");
            assert_eq!(row_state(&h, &alert).await, "offered");
        }
    }
}

/// The holder dies after it claimed (nothing posted, nothing settled): until its lease is out every path leaves the row alone,
/// and after it the first sweep (any path that sweeps, in any order, twice) tells the channel, once.
#[tokio::test]
async fn an_abandoned_claim_is_finished_by_the_first_sweep_and_only_once() {
    for order in orders(&[Step::Check, Step::Release, Step::Sweep, Step::Start]) {
        let (h, d, alert) = held_row().await;
        // The holder: the held row claimed as an offer, then nothing.
        let row = h.e.store().notification(&alert, ChannelKind::Telegram).await.expect("read").expect("held").delivery;
        assert!(h.e.store().take(&row.id, &["quiet"], "offering", "dead-holder", None).await.expect("claimed"));
        for p in &order {
            run(&h, *p, &d).await;
        }
        assert_eq!(told(&h, 0), 0, "{order:?}: nothing is delivered while the holder may still be posting");
        h.e.store().age_claims(30).await.expect("lease out");
        for p in &order {
            run(&h, *p, &d).await;
        }
        run(&h, Step::Sweep, &d).await;
        run(&h, Step::Release, &d).await;
        assert_eq!(told(&h, 0), 1, "{order:?}: the sweep finished it once: {:?}", h.sender.requests());
    }
}

/// A refused post for an approval alert on a channel that takes a daily summary: the claimer holds the alert for the summary under
/// its claim, delivering nothing now.
#[tokio::test]
async fn a_refused_offer_on_a_daily_channel_holds_the_alert_for_its_summary() {
    let h = harness().await;
    telegram_on(&h).await;
    h.e.set_alert_channel(
        ChannelKind::Telegram,
        Some(Secret::Telegram { token: TOKEN.into(), chat: OWNER.into() }),
        vec![Kind::RunFailed, Kind::Approval],
    )
    .await
    .expect("kinds");
    h.e.set_alert_when(Some(ChannelKind::Telegram), hangar_core::alerts::When::Daily("09:00".into())).await.expect("daily");
    h.fake.set_down(true);
    let d = propose(&h, "reply", "Re: x", "text").await;
    until(|| {
        let e = h.e.clone();
        futures::executor::block_on(async move { e.store().digest_waiting(ChannelKind::Telegram).await.unwrap_or(0) }) == 1
    })
    .await;
    let alert = approval_alert_id(&h, &d.id).await;
    assert_eq!(row_state(&h, &alert).await, "digest");
    assert!(h.sender.requests().is_empty());
}

/// The hour's cap holds a refused offer's plain message back too: the row is `suppressed`, told in the next folded message.
#[tokio::test]
async fn a_refused_offer_past_the_hours_cap_is_suppressed_not_sent() {
    let h = harness().await;
    telegram_on(&h).await;
    h.e.set_alert_channel(
        ChannelKind::Telegram,
        Some(Secret::Telegram { token: TOKEN.into(), chat: OWNER.into() }),
        vec![Kind::RunFailed, Kind::Approval],
    )
    .await
    .expect("kinds");
    for i in 0..hangar_core::alerts::PER_KIND_HOUR {
        h.e.store()
            .add_delivery(hangar_store::Delivery {
                id: format!("c{i}"),
                alert_id: format!("capped{i}"),
                channel: ChannelKind::Telegram,
                kind: Kind::Approval,
                state: "sent".into(),
                attempts: 1,
                code: 200,
                at: chrono::Utc::now(),
                next_try: None,
                automation: None,
            })
            .await
            .expect("delivery");
    }
    h.fake.set_down(true);
    let d = propose(&h, "reply", "Re: x", "text").await;
    until(|| {
        let e = h.e.clone();
        futures::executor::block_on(async move { e.store().held_back(ChannelKind::Telegram, Kind::Approval).await.unwrap_or(0) }) == 1
    })
    .await;
    let alert = approval_alert_id(&h, &d.id).await;
    assert_eq!(row_state(&h, &alert).await, "suppressed");
    assert!(h.sender.requests().is_empty());
}

/// An abandoned claim whose channel is in quiet hours when the sweep finishes it is held for them, not sent into them.
#[tokio::test]
async fn an_abandoned_claim_finished_in_quiet_hours_is_held_for_them() {
    use chrono::Duration as Dur;
    let (h, _b, d) = unoffered_draft_with_chat_set_up().await;
    let alert = approval_alert_id(&h, &d.id).await;
    dead_holders_claim(&h, &alert).await;
    h.e.set_alert_quiet(Some(ChannelKind::Telegram), hangar_engine::quiet::window_around(h.clock.local(), Dur::hours(1), Dur::hours(1)))
        .await
        .expect("quiet");
    h.e.remote_upkeep().await;
    assert!(h.sender.requests().is_empty());
    assert_eq!(row_state(&h, &alert).await, "quiet");
}

/// A fresh message never goes beside a first notification that is still being made.
#[tokio::test]
async fn a_fresh_message_waits_while_the_first_notification_is_being_made() {
    let (h, _b, d) = unoffered_draft_with_chat_set_up().await;
    let alert = approval_alert_id(&h, &d.id).await;
    let row = hangar_store::Delivery {
        id: "mid".into(),
        alert_id: alert.clone(),
        channel: ChannelKind::Telegram,
        kind: Kind::Approval,
        state: "offering".into(),
        attempts: 0,
        code: 0,
        at: chrono::Utc::now(),
        next_try: None,
        automation: None,
    };
    h.e.store().open_slot(row, "someone-live", false).await.expect("claimed");
    h.e.offer_fresh(&d.id).await;
    assert!(h.fake.calls("sendMessage").is_empty());
    assert_eq!(row_state(&h, &alert).await, "offering");
}

/// A draft with no recorded alert has no notification to make an offer of: the check does nothing for it.
#[tokio::test]
async fn the_delivery_check_of_a_draft_with_no_alert_offers_nothing() {
    let (h, _b, d) = unoffered_draft_with_chat_set_up().await;
    let mut lone = h.e.store().get_draft(&d.id).await.expect("draft");
    lone.id = "no-alert".into();
    h.e.store().save_draft(lone).await.expect("saved");
    h.e.offer_checked("no-alert").await;
    assert!(h.fake.calls("sendMessage").is_empty());
}

/// A live offer made as a fresh message when the hours ended is the held row's notification: the release settles the row as
/// offered and sends nothing folded.
#[tokio::test]
async fn a_release_that_finds_a_live_offer_settles_its_row_as_offered() {
    let (h, d, alert) = held_row().await;
    h.e.offer_fresh(&d.id).await;
    offers_posted(&h.e, &d.id, 1).await;
    assert_eq!(row_state(&h, &alert).await, "quiet", "a fresh message is not the row's claim");
    run(&h, Step::Release, &d).await;
    assert_eq!(row_state(&h, &alert).await, "offered");
    assert_eq!(told(&h, 0), 1);
}

/// Another message holds the buttons' claim while the check offers a held row: the check gives the row back and delivers nothing.
#[tokio::test]
async fn a_check_that_loses_the_buttons_claim_gives_its_row_back() {
    let (h, d, alert) = held_row().await;
    h.e.offer_fresh(&d.id).await;
    offers_posted(&h.e, &d.id, 1).await;
    let open = h.e.store().offers_for(&d.id).await.expect("offers").remove(0);
    h.e.store().set_offer_message(&open.id, "").await.expect("unposted");
    h.e.offer_checked(&d.id).await;
    assert_eq!(row_state(&h, &alert).await, "quiet", "given back, not lost and not delivered");
    assert_eq!(h.fake.calls("sendMessage").len(), 1);
    assert!(h.sender.requests().is_empty());
}

// ---- the review's round 1 (#68) ----------------------------------------------------------------------------------

/// The two ends of a gate: told when the held call arrived, waited on for its release.
type Gate = (Arc<tokio::sync::Notify>, Arc<tokio::sync::Notify>);

/// An alert sender that holds its first send until told: a plain send that is in flight, claimed by this engine.
#[derive(Debug, Clone)]
struct GateSender {
    inner: RecordingSender,
    gate: Arc<Mutex<Option<Gate>>>,
}

impl hangar_engine::alerts::AlertSender for GateSender {
    fn send(
        &self,
        r: hangar_engine::alerts::SendRequest,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<u16, String>> + Send + '_>> {
        Box::pin(async move {
            let gate = self.gate.lock().expect("lock").take();
            let code = self.inner.send(r).await;
            if let Some((arrived, release)) = gate {
                arrived.notify_one();
                release.notified().await;
            }
            code
        })
    }
}

/// A harness whose alert sender holds its first send (a Slack webhook for approvals).
async fn harness_gated() -> (H, Arc<tokio::sync::Notify>, Arc<tokio::sync::Notify>) {
    harness_gated_with(|_| {}, false, false).await
}

/// [`harness_gated`], with `extra` written into the home and, when `telegram`, a chat that decides (its plain alerts go through the
/// gated sender too).
async fn harness_gated_with(
    extra: impl FnOnce(&Path),
    telegram: bool,
    holding: bool,
) -> (H, Arc<tokio::sync::Notify>, Arc<tokio::sync::Notify>) {
    let fake = Fake::start().await;
    let home = tempfile::tempdir().expect("tempdir");
    let r = home.path();
    write(r, "hangar.yaml", "notifications: false\nclaude_binary: sh\n");
    write(r, "actions.yaml", "reply:\n  name: Reply\n  type: manual\n");
    write(r, "automations/vote/automation.yaml", "name: Vote\ninputs: [{ name: rc, required: true }]\npermissions: { default: approve }\n");
    extra(r);
    let exec = if holding { ScriptedExecutor::holding() } else { ScriptedExecutor::new() };
    let recording = RecordingSender::answering(200);
    let (arrived, release) = (Arc::new(tokio::sync::Notify::new()), Arc::new(tokio::sync::Notify::new()));
    let gate = GateSender { inner: recording.clone(), gate: Arc::new(Mutex::new(Some((arrived.clone(), release.clone())))) };
    let notifier = RecordingNotifier::default();
    let clock = hangar_engine::Clock::system();
    let e = Engine::builder(r)
        .store(Store::in_memory().expect("store"))
        .executors(Executors::default().with("claude", Arc::new(exec.clone())))
        .notifier(Arc::new(notifier.clone()))
        .alert_sender(Arc::new(gate))
        .chat_kit(ChatKit::local(&fake.http, &fake.http, resolver()))
        .clock(clock.clone())
        .build()
        .expect("engine");
    let h = H { home, e, exec, fake, sender: recording, notifier, clock };
    if telegram {
        telegram_on(&h).await;
    } else {
        h.e.set_alert_channel(ChannelKind::Slack, Some(Secret::Slack { url: SLACK_WEBHOOK.into() }), vec![Kind::Approval])
            .await
            .expect("channel");
    }
    (h, arrived, release)
}

/// E1: a resume at start never takes a plain send this engine is making now (its claim is its own, not a dead one's): the
/// message goes once.
#[tokio::test]
async fn a_resume_never_sends_again_what_this_engine_is_sending_now() {
    let (h, arrived, release) = harness_gated().await;
    let d = propose(&h, "reply", "Re: x", "text").await;
    arrives(&arrived).await;
    let alert = approval_alert_id(&h, &d.id).await;
    assert_eq!(h.e.send_pending_alerts().await, 0, "a live claim of this engine is nobody's to resume");
    assert_eq!(h.sender.requests().len(), 1);
    release.notify_one();
    for _ in 0..3000 {
        if h.e.store().notification(&alert, ChannelKind::Slack).await.expect("row").is_some_and(|n| n.delivery.state == "sent") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(h.sender.requests().len(), 1, "told once");
    assert_eq!(h.e.store().notification(&alert, ChannelKind::Slack).await.expect("row").map(|n| n.delivery.state).as_deref(), Some("sent"));
}

/// E4: a claim has its own token, so a sweeper in this very engine can take a claim past its lease from a holder that looks dead,
/// and the original holder, coming back, settles nothing over it.
#[tokio::test]
async fn a_sweeper_in_the_same_engine_takes_a_claim_past_its_lease_and_the_first_holder_settles_nothing() {
    let (h, arrived, release) = harness_gated().await;
    let d = propose(&h, "reply", "Re: x", "text").await;
    arrives(&arrived).await;
    let alert = approval_alert_id(&h, &d.id).await;
    let before = h.e.store().notification(&alert, ChannelKind::Slack).await.expect("row").expect("there");
    h.e.store().age_claims(30).await.expect("past its lease");
    h.e.remote_upkeep().await;
    let taken = h.e.store().notification(&alert, ChannelKind::Slack).await.expect("row").expect("there");
    assert_eq!(taken.delivery.state, "sent", "the sweeper sent it again and settled it");
    assert_ne!(taken.holder, before.holder, "under its own token");
    assert_eq!(h.sender.requests().len(), 2, "at-least-once: the original holder's send was in flight");
    release.notify_one();
    tokio::time::sleep(Duration::from_millis(200)).await;
    let after = h.e.store().notification(&alert, ChannelKind::Slack).await.expect("row").expect("there");
    assert_eq!((after.delivery.state.as_str(), after.holder), ("sent", taken.holder), "the first holder moved nothing");
}

/// The in-flight offer of a first notification, with the bot then swapped (so its second try starts over): what the second try
/// finds decides what the claimer does with its row.
async fn swapped_while_offering() -> (H, Draft, String, tokio::task::JoinHandle<()>, Arc<tokio::sync::Notify>) {
    let (h, _b, d) = unoffered_draft_with_chat_set_up().await;
    let alert = approval_alert_id(&h, &d.id).await;
    let (arrived, release) = (Arc::new(tokio::sync::Notify::new()), Arc::new(tokio::sync::Notify::new()));
    h.fake.set(|s| s.send_gate = Some((arrived.clone(), release.clone())));
    let holder = {
        let (e, id) = (h.e.clone(), d.id.clone());
        tokio::spawn(async move { e.offer_checked(&id).await })
    };
    arrives(&arrived).await;
    let new_token = TOKEN.replace("AAEabc", "AAEzzz");
    h.e.set_alert_channel(
        ChannelKind::Telegram,
        Some(Secret::Telegram { token: new_token, chat: OWNER.into() }),
        vec![Kind::RunFailed, Kind::Approval],
    )
    .await
    .expect("a new bot, the same chat");
    (h, d, alert, holder, release)
}

/// E2: the second try finds the draft decided: the claimer drops its row and delivers nothing.
#[tokio::test]
async fn a_claim_whose_second_try_finds_the_draft_decided_is_dropped_not_left_for_the_sweep() {
    let (h, d, alert, holder, release) = swapped_while_offering().await;
    let mut decided = h.e.store().get_draft(&d.id).await.expect("draft");
    decided.status = hangar_core::enums::DraftStatus::Rejected;
    h.e.store().save_draft(decided).await.expect("rejected");
    release.notify_one();
    holder.await.expect("holder");
    assert_eq!(row_state(&h, &alert).await, "dropped");
    assert!(h.sender.requests().is_empty(), "{:?}", h.sender.requests());
}

/// E2: the second try finds the draft snoozed: the row is dropped, as an alert about a snoozed row is never sent.
#[tokio::test]
async fn a_claim_whose_second_try_finds_the_draft_snoozed_is_dropped() {
    use hangar_engine::snooze::SnoozeFor;
    let (h, d, alert, holder, release) = swapped_while_offering().await;
    h.e.snooze("draft", &d.id, SnoozeFor::Preset("3h".into()), false).await.expect("snoozed");
    release.notify_one();
    holder.await.expect("holder");
    assert_eq!(row_state(&h, &alert).await, "dropped");
    assert!(h.sender.requests().is_empty(), "{:?}", h.sender.requests());
}

/// E2: the second try finds the chat no longer carrying decisions: the claimer delivers the plain alert, once, under its claim.
#[tokio::test]
async fn a_claim_whose_second_try_finds_decisions_turned_off_delivers_the_plain_alert_once() {
    let (h, _d, alert, holder, release) = swapped_while_offering().await;
    h.e.remove_alert_interactive(ChannelKind::Telegram).await.expect("turned off");
    release.notify_one();
    holder.await.expect("holder");
    assert_eq!(h.sender.requests().len(), 1, "{:?}", h.sender.requests());
    assert_eq!(row_state(&h, &alert).await, "sent");
    h.e.remote_upkeep().await;
    assert_eq!(h.sender.requests().len(), 1, "and the sweep has nothing left to finish");
}

/// E2: a released row whose offer ends at its second try returns to its pass once, and is told in the folded message once.
#[tokio::test]
async fn a_released_row_whose_second_try_ends_returns_to_its_pass_and_is_told_once() {
    use chrono::Duration as Dur;
    let (h, d, alert) = held_row().await;
    let (arrived, release) = (Arc::new(tokio::sync::Notify::new()), Arc::new(tokio::sync::Notify::new()));
    h.fake.set(|s| s.send_gate = Some((arrived.clone(), release.clone())));
    let pass = {
        let (e, at) = (h.e.clone(), h.clock.local() + Dur::hours(3));
        tokio::spawn(async move { e.send_digests_at(at).await })
    };
    arrives(&arrived).await;
    assert_eq!(row_state(&h, &alert).await, "offering");
    h.e.set_alert_channel(
        ChannelKind::Telegram,
        Some(Secret::Telegram { token: TOKEN.replace("AAEabc", "AAEzzz"), chat: OWNER.into() }),
        vec![Kind::RunFailed, Kind::Approval],
    )
    .await
    .expect("a new bot");
    h.e.remove_alert_interactive(ChannelKind::Telegram).await.expect("turned off");
    release.notify_one();
    pass.await.expect("pass");
    assert_eq!(h.sender.requests().len(), 1, "the folded message carried it, once: {:?}", h.sender.requests());
    assert_eq!(row_state(&h, &alert).await, "digested");
    let _ = d;
}

/// E3a: a snooze reply that fails does not promise a fresh message that cannot be made.
#[tokio::test]
async fn a_snooze_reply_that_fails_does_not_promise_a_message_that_is_not_coming() {
    let h = harness().await;
    telegram_on(&h).await;
    let d = offered(&h, "Re: snooze me").await;
    let mut decided = h.e.store().get_draft(&d.id).await.expect("draft");
    decided.status = hangar_core::enums::DraftStatus::Rejected;
    h.e.store().save_draft(decided).await.expect("decided elsewhere");
    tg_say(&h, 1, OWNER, OWNER, Some(1), "snooze until monday");
    until(|| tg_answers(&h).len() == 1).await;
    let said = text_of(&tg_answers(&h).remove(0));
    assert!(!said.contains("fresh message follows"), "{said}");
    assert!(said.contains("Not snoozed") || said.contains("Already decided"), "{said}");
}

/// F1: a draft that cannot be read (an error, not "not found") is taken to wait, so a first notification is never dropped on it.
#[tokio::test]
async fn a_claim_left_over_a_draft_that_cannot_be_read_is_delivered_not_dropped() {
    let (h, d, alert, holder, release) = swapped_while_offering().await;
    h.e.store().corrupt_draft(&d.id).await.expect("unreadable");
    h.e.remove_alert_interactive(ChannelKind::Telegram).await.expect("turned off");
    release.notify_one();
    holder.await.expect("holder");
    assert_eq!(h.sender.requests().len(), 1, "told: a read error is no reason to lose it: {:?}", h.sender.requests());
    assert_eq!(row_state(&h, &alert).await, "sent");
}

/// F1: the sweep of an abandoned claim does the same.
#[tokio::test]
async fn a_swept_claim_over_a_draft_that_cannot_be_read_is_delivered_not_dropped() {
    let (h, _b, d) = unoffered_draft_with_chat_set_up().await;
    let alert = approval_alert_id(&h, &d.id).await;
    dead_holders_claim(&h, &alert).await;
    h.e.store().corrupt_draft(&d.id).await.expect("unreadable");
    h.e.remote_upkeep().await;
    assert_eq!(h.sender.requests().len(), 1, "{:?}", h.sender.requests());
    assert_eq!(row_state(&h, &alert).await, "sent");
}

/// Two bot swaps during one offer: the second try is itself swapped under, so the claimer finishes its row: the plain alert, once.
#[tokio::test]
async fn two_bot_swaps_during_one_offer_end_in_one_plain_alert() {
    let (h, _d, alert, holder, release1) = swapped_while_offering().await;
    let (arrived2, release2) = (Arc::new(tokio::sync::Notify::new()), Arc::new(tokio::sync::Notify::new()));
    h.fake.set(|s| s.send_gate = Some((arrived2.clone(), release2.clone())));
    release1.notify_one();
    arrives(&arrived2).await;
    h.e.set_alert_channel(
        ChannelKind::Telegram,
        Some(Secret::Telegram { token: TOKEN.replace("AAEabc", "AAEyyy"), chat: OWNER.into() }),
        vec![Kind::RunFailed, Kind::Approval],
    )
    .await
    .expect("a third bot");
    release2.notify_one();
    holder.await.expect("holder");
    assert_eq!(h.sender.requests().len(), 1, "{:?}", h.sender.requests());
    assert_eq!(row_state(&h, &alert).await, "sent");
    h.e.remote_upkeep().await;
    assert_eq!(h.sender.requests().len(), 1, "nothing left for the sweep");
}

/// The same, with the draft decided before the second try ends: nothing is owed, so the row is dropped and nothing is sent.
#[tokio::test]
async fn two_bot_swaps_during_one_offer_over_a_draft_decided_meanwhile_drop_the_row() {
    let (h, d, alert, holder, release1) = swapped_while_offering().await;
    let (arrived2, release2) = (Arc::new(tokio::sync::Notify::new()), Arc::new(tokio::sync::Notify::new()));
    h.fake.set(|s| s.send_gate = Some((arrived2.clone(), release2.clone())));
    release1.notify_one();
    arrives(&arrived2).await;
    h.e.set_alert_channel(
        ChannelKind::Telegram,
        Some(Secret::Telegram { token: TOKEN.replace("AAEabc", "AAEyyy"), chat: OWNER.into() }),
        vec![Kind::RunFailed, Kind::Approval],
    )
    .await
    .expect("a third bot");
    let mut decided = h.e.store().get_draft(&d.id).await.expect("draft");
    decided.status = hangar_core::enums::DraftStatus::Rejected;
    h.e.store().save_draft(decided).await.expect("rejected");
    release2.notify_one();
    holder.await.expect("holder");
    assert!(h.sender.requests().is_empty(), "{:?}", h.sender.requests());
    assert_eq!(row_state(&h, &alert).await, "dropped");
}

/// F4/E3a: a snooze reply whose snooze could not be recorded, while the draft still waits, gets a fresh message with live buttons,
/// and says so.
#[tokio::test]
async fn a_refused_snooze_reply_brings_a_fresh_message_and_says_so() {
    let h = harness().await;
    telegram_on(&h).await;
    let _ = offered(&h, "Re: snooze me").await;
    // The precheck passes and the write then fails: the one way a snooze reply reaches its fallback.
    h.e.store().break_snoozes().await.expect("snoozes cannot be written");
    tg_say(&h, 1, OWNER, OWNER, Some(1), "snooze until monday");
    until(|| tg_answers(&h).len() == 1).await;
    let said = text_of(&tg_answers(&h).remove(0));
    assert!(said.contains("Not snoozed") && said.contains("A fresh message follows."), "{said}");
    until(|| h.fake.calls("sendMessage").iter().filter(|c| c.body.get("reply_markup").is_some()).count() == 2).await;
}

/// F4: when another message of the draft still has its buttons, nothing new is made and the reply does not promise it.
#[tokio::test]
async fn a_refused_snooze_reply_beside_a_live_message_does_not_promise_a_new_one() {
    let h = harness().await;
    telegram_on(&h).await;
    let d = offered(&h, "Re: snooze me").await;
    let first = h.e.store().offers_for(&d.id).await.expect("offers").remove(0);
    assert!(h.e.store().retire_offer_for_replacement(&first.id).await.expect("retiring"));
    let mut live = first.clone();
    live.id = "live".into();
    live.message_ref = "777".into();
    live.retiring = false;
    assert!(h.e.store().add_offer(live, vec![("tl".into(), hangar_core::remote::Verb::Approve)]).await.expect("another message"));
    // The precheck passes and the write then fails: the one way a snooze reply reaches its fallback.
    h.e.store().break_snoozes().await.expect("snoozes cannot be written");
    tg_say(&h, 1, OWNER, OWNER, Some(1), "snooze until monday");
    until(|| tg_answers(&h).len() == 1).await;
    let said = text_of(&tg_answers(&h).remove(0));
    assert!(said.contains("Not snoozed") && !said.contains("fresh message follows"), "{said}");
    assert!(said.contains("still live in another message"), "{said}");
    assert_eq!(h.fake.calls("sendMessage").iter().filter(|c| c.body.get("reply_markup").is_some()).count(), 1, "no new offer");
}

/// The delivery check finishes while the alert's plain message is still being sent (the draft was being checked when the alert was
/// raised, so no offer was tried): the check finds the row claimed and leaves it, and the plain message, once sent, is upgraded to
/// the offer. Whichever of the two finishes last, the draft is offered once.
#[tokio::test]
async fn a_check_that_finishes_while_the_plain_message_is_being_sent_still_gets_its_offer() {
    let (h, arrived, release) = harness_gated_with(
        |r| {
            write(r, "connectors.yaml", "gmail:\n  name: Gmail\n  levels:\n    read: [mcp__g__search, mcp__g__get]\n    write: [mcp__g__reply]\n");
            write(
                r,
                "actions.yaml",
                "reply:\n  name: Reply\n  type: agent\n  connector: gmail\n  find: [mcp__g__search]\n  send: mcp__g__reply\n  verify: mcp__g__get\n  undo_secs: 60\n",
            );
        },
        true,
        true,
    )
    .await;
    let message = json!({ "id": "m1", "threadId": "t1", "subject": "[VOTE] 1.0", "sender": "RM <rm@example.org>", "toRecipients": ["dev@example.org"], "viewUrl": "https://mail.example.org/m1" }).to_string();
    h.exec.push_transcript(vec![]);
    h.exec.push_transcript(called("mcp__g__get", &message));
    h.exec.push_json(json!({ "summary": "s", "drafts": [{ "action": "reply", "subject": "Re: [VOTE] 1.0", "body": "+1", "delivery": { "message_id": "m1", "to": ["dev@example.org"] } }] }));
    // The run's own call answers; the check's call is held until the plain alert is in flight, so the order is the one this
    // test is about on any machine (a check that wins the race offers at once, and no plain message is sent).
    h.exec.release();
    let run = h.e.start_run("vote", StartRun::manual(json!({ "rc": "1" }).as_object().cloned().unwrap_or_default())).await.expect("starts");
    // The plain alert is in flight (and held there); the check then finishes, finds the row claimed, and leaves it.
    arrives(&arrived).await;
    until(|| h.exec.requests().iter().any(|r| r.run_id.starts_with("check-"))).await;
    h.exec.release();
    let mut d = None;
    for _ in 0..3000 {
        if let Some(found) =
            h.e.store().list_drafts(DraftFilter { run_id: Some(run.id.clone()), ..Default::default() }).await.expect("drafts").pop()
            && found.delivery.as_ref().is_some_and(|x| x.resolved.is_some())
        {
            d = Some(found);
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let d = d.expect("the check finished while the plain message was held");
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert!(h.fake.calls("sendMessage").is_empty(), "nothing is offered while the plain message is being sent");
    release.notify_one();
    until(|| h.fake.calls("sendMessage").len() == 1).await;
    offer_finished(&h, "telegram", 1).await;
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(h.fake.calls("sendMessage").len(), 1, "offered once");
    assert_eq!(h.sender.requests().len(), 1, "after the one plain message");
    // The message is out a moment before its poster settles the row.
    let alert = approval_alert_id(&h, &d.id).await;
    row_becomes(&h, &alert, "offered").await;
}

// ---- a chat Stop counts only while its connection works ----------------------------------------

async fn until_listener(h: &H, state: &str) {
    for _ in 0..3000 {
        if h.e.chat_status(ChannelKind::Telegram).is_some_and(|s| s.state == state) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the connection never became {state}");
}

async fn run_countdowns(h: &H, steps: usize) {
    for _ in 0..steps {
        h.clock.advance(Duration::from_secs(30));
        h.e.pass_countdowns().await;
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
}

#[tokio::test]
async fn a_countdown_whose_chat_connection_goes_down_pauses_and_counts_again_when_it_is_back() {
    let h = countdown_home().await;
    telegram_on(&h).await;
    let d = propose_log(&h, "Digest ready").await;
    until_state(&h, &d.id, "running").await;
    // Telegram stops answering the poll: a Stop pressed now would never be read.
    h.fake.set(|s| s.retry_after = Some(3600));
    until_listener(&h, "paused").await;
    run_countdowns(&h, 80).await;
    let c = h.e.store().countdown(&d.id).await.expect("read").expect("a countdown");
    assert_eq!((c.state.as_str(), c.paused_for.as_deref()), ("paused", Some("stop_gone")));
    assert_eq!(h.e.store().get_draft(&d.id).await.expect("draft").status, DraftStatus::Pending, "nothing is sent unstoppable");
    // The connection comes back: the countdown counts again from where it was.
    h.fake.set(|s| s.retry_after = None);
    h.clock.advance(Duration::from_secs(4000));
    until_listener(&h, "listening").await;
    for _ in 0..200 {
        h.e.pass_countdowns().await;
        if h.e.store().countdown(&d.id).await.expect("read").is_some_and(|c| c.state == "running") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(h.e.store().countdown(&d.id).await.expect("read").map(|c| c.state).as_deref(), Some("running"));
}

#[tokio::test]
async fn an_offer_posted_while_the_chat_connection_is_down_does_not_start_the_countdown() {
    let h = countdown_home().await;
    h.fake.set(|s| s.retry_after = Some(3600));
    telegram_on(&h).await;
    until_listener(&h, "paused").await;
    let d = propose_log(&h, "Digest ready").await;
    until(|| h.fake.calls("sendMessage").len() == 1).await;
    offer_finished(&h, "telegram", 1).await;
    offers_posted(&h.e, &d.id, 1).await;
    run_countdowns(&h, 80).await;
    let c = h.e.store().countdown(&d.id).await.expect("read").expect("a countdown");
    assert_eq!(c.state, "awaiting");
    assert_eq!(h.e.store().get_draft(&d.id).await.expect("draft").status, DraftStatus::Pending);
}

// ---- remote-chat audit: A05-F005, T03-F002, T03-F004 -----------------------------------------

/// A05-F005: every offer carries the draft's text into the chat, so for Slack the chat must be a direct message with the app
/// (`D...`), as Telegram's must be the owner's own private chat. A channel set before this rule stops carrying decisions.
#[tokio::test]
async fn slack_decisions_are_only_for_a_direct_message_with_the_app() {
    let h = harness().await;
    h.e.set_alert_channel(ChannelKind::Slack, Some(Secret::Slack { url: SLACK_WEBHOOK.into() }), vec![Kind::RunFailed])
        .await
        .expect("channel");
    for shared in ["C02ABCD8Q", "G02ABCD8Q"] {
        let err =
            h.e.set_alert_interactive(ChannelKind::Slack, SLACK_USER.into(), Some(BOT.into()), Some(APP.into()), Some(shared.into()))
                .await
                .expect_err(shared);
        assert!(err.to_string().contains("direct message"), "{shared}: {err}");
    }
    assert!(h.e.alert_settings().expect("settings").channels[&ChannelKind::Slack].interactive.is_none());
    h.e.set_alert_interactive(ChannelKind::Slack, SLACK_USER.into(), Some(BOT.into()), Some(APP.into()), Some(SLACK_CHAT.into()))
        .await
        .expect("a direct message");

    // A setting saved while shared channels were accepted: no connection, no offer, the plain alert instead.
    let file = h.home.path().join("state/alerts.json");
    let old = std::fs::read_to_string(&file).expect("settings file");
    assert!(old.contains(SLACK_CHAT));
    std::fs::write(&file, old.replace(SLACK_CHAT, "C02ABCD8Q")).expect("rewrite");
    h.e.spawn_chat();
    let d = propose(&h, "reply", "Re: private", "text only the owner may read").await;
    let _ = d;
    until(|| !h.sender.requests().is_empty()).await;
    assert!(h.fake.calls("chat.postMessage").is_empty(), "no draft text was posted into a shared channel");
    assert!(h.e.chat_status(ChannelKind::Slack).is_none(), "no connection is kept for it");
    let view = h.e.alerts_view().await;
    let slack = view.channels.iter().find(|c| c.channel == ChannelKind::Slack).expect("slack card");
    assert!(slack.interactive.is_none(), "Alerts shows deciding from Slack as off, as it is");
}

/// 100 messages from a stranger, each a big one (a Telegram answer escapes what is not ASCII), then the owner's press.
fn strangers_then_a_press(h: &H, each: usize, strangers: i64, approve: &str) {
    let text = "😀".repeat(each);
    for n in 1..=strangers {
        h.fake.push_update(json!({
            "update_id": n,
            "message": { "message_id": n, "from": { "id": 777, "is_bot": false }, "chat": { "id": 777 }, "text": text }
        }));
    }
    tg_press(h, strangers + 1, OWNER, OWNER, approve);
}

async fn an_offer_in_telegram(h: &H) -> (Draft, String) {
    telegram_on(h).await;
    let d = propose(h, "reply", "Re: x", "text").await;
    until(|| h.fake.calls("sendMessage").len() == 1).await;
    offer_finished(h, "telegram", 1).await;
    let approve = tg_buttons(&h.fake.calls("sendMessage")[0])[0].1.clone();
    (d, approve)
}

/// T03-F002: a stranger's big messages cannot keep the owner's press from being read: updates are asked for in small pages, and
/// an answer that is cut is asked again for one update, which is skipped when it alone is too big to read.
#[tokio::test]
async fn a_strangers_big_messages_do_not_stop_the_owners_press_being_read() {
    let h = harness().await;
    h.fake.set(|s| s.tg_real = true);
    let (d, approve) = an_offer_in_telegram(&h).await;
    // 100 messages of 4000 characters: over 1 MiB together, each a few KiB.
    strangers_then_a_press(&h, 4000, 100, &approve);
    status_is(&h.e, &d.id, DraftStatus::Sent).await;
    assert!(h.fake.limits().iter().all(|l| *l <= 20), "asked for a small page: {:?}", h.fake.limits());
    assert_eq!(h.e.chat_status(ChannelKind::Telegram).map(|s| s.state), Some("listening"));
}

#[tokio::test]
async fn a_page_too_big_to_read_is_asked_again_one_update_at_a_time_and_one_too_big_alone_is_skipped() {
    let h = harness().await;
    h.fake.set(|s| s.tg_real = true);
    let (d, approve) = an_offer_in_telegram(&h).await;
    // Twelve messages of 100 KiB each (more than a page of them holds), one of 2 MiB, then the owner.
    let big = "x".repeat(100 * 1024);
    for n in 1..=12 {
        h.fake.push_update(json!({ "update_id": n, "message": { "message_id": n, "from": { "id": 777, "is_bot": false }, "chat": { "id": 777 }, "text": big } }));
    }
    h.fake.push_update(json!({ "update_id": 13, "message": { "message_id": 13, "from": { "id": 777, "is_bot": false }, "chat": { "id": 777 }, "text": "y".repeat(2 << 20) } }));
    tg_press(&h, 14, OWNER, OWNER, &approve);
    status_is(&h.e, &d.id, DraftStatus::Sent).await;
    assert!(h.fake.limits().contains(&1), "an answer that was cut was asked again for one update: {:?}", h.fake.limits());
    assert!(h.fake.limits().iter().filter(|l| **l == 1).count() < 40, "and went back to pages after it");
}

/// T03-F004: a Slack press is answered in the offer's thread, whatever it came to: refused, too late, busy, or done.
fn slack_press_on(user: &str, chat: &str, action: &str, value: &str, eid: &str, ts: &str) -> String {
    json!({
        "type": "interactive", "envelope_id": eid,
        "payload": { "type": "block_actions", "user": { "id": user }, "channel": { "id": chat }, "message": { "ts": ts },
            "actions": [{ "action_id": action, "value": value }] }
    })
    .to_string()
}

fn thread_answers(h: &H) -> Vec<String> {
    h.fake
        .calls("chat.postMessage")
        .iter()
        .filter(|c| c.body["thread_ts"].is_string())
        .map(|c| c.body["text"].as_str().unwrap_or_default().to_string())
        .collect()
}

#[tokio::test]
async fn every_slack_button_press_is_answered_in_the_offers_thread() {
    let h = harness().await;
    slack_on(&h).await;
    let d = propose(&h, "reply", "Re: x", "text").await;
    until(|| h.fake.calls("chat.postMessage").len() == 1).await;
    offer_finished(&h, "slack", 1).await;
    let post = h.fake.calls("chat.postMessage").remove(0);
    let (approve, reject) = (
        post.body["blocks"][1]["elements"][0]["value"].as_str().unwrap_or_default().to_string(),
        post.body["blocks"][1]["elements"][1]["value"].as_str().unwrap_or_default().to_string(),
    );
    until(|| h.e.chat_status(ChannelKind::Slack).is_some_and(|s| s.state == "listening")).await;
    let ts = "1700.0001";
    // A button nobody made: refused, and said.
    h.fake.ws_send(&slack_press_on(SLACK_USER, SLACK_CHAT, "hangar_approve", "a.nonsense", "e1", ts));
    until(|| thread_answers(&h).len() == 1).await;
    assert_eq!(h.fake.calls("chat.postMessage").last().map(|c| c.body["thread_ts"].clone()), Some(json!(ts)));
    // The approval: said too; then the same button again (used) and the sibling.
    h.fake.ws_send(&slack_press_on(SLACK_USER, SLACK_CHAT, "hangar_approve", &approve, "e2", ts));
    status_is(&h.e, &d.id, DraftStatus::Sent).await;
    until(|| thread_answers(&h).len() == 2).await;
    h.fake.ws_send(&slack_press_on(SLACK_USER, SLACK_CHAT, "hangar_approve", &approve, "e3", ts));
    h.fake.ws_send(&slack_press_on(SLACK_USER, SLACK_CHAT, "hangar_reject", &reject, "e4", ts));
    until(|| thread_answers(&h).len() == 4).await;
    assert!(thread_answers(&h).iter().all(|t| !t.is_empty()));
    // A stranger gets no word (and costs nothing).
    h.fake.ws_send(&slack_press_on("U0STRANGER", SLACK_CHAT, "hangar_reject", &reject, "e5", ts));
    until(|| h.fake.acks().iter().any(|a| a["envelope_id"] == "e5")).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(thread_answers(&h).len(), 4);
}

#[tokio::test]
async fn a_slack_press_that_finds_hangar_busy_is_told_to_wait() {
    let h = harness().await;
    slack_on(&h).await;
    let mut buttons = vec![];
    for i in 0..9 {
        let d = propose(&h, "reply", &format!("Re: thread {i}"), "text").await;
        until(|| h.fake.calls("chat.postMessage").len() == i + 1).await;
        offer_finished(&h, "slack", i + 1).await;
        let mut changed = d.clone();
        changed.body = "other".into();
        assert!(h.e.store().update_draft(changed, DraftStatus::Pending).await.expect("edited"));
        buttons
            .push(h.fake.calls("chat.postMessage")[i].body["blocks"][1]["elements"][0]["value"].as_str().unwrap_or_default().to_string());
    }
    until(|| h.e.chat_status(ChannelKind::Slack).is_some_and(|s| s.state == "listening")).await;
    h.fake.set(|s| s.slow_ms = 1000);
    for (i, b) in buttons.iter().enumerate() {
        h.fake.ws_send(&slack_press_on(SLACK_USER, SLACK_CHAT, "hangar_approve", b, &format!("b{i}"), "1700.0001"));
    }
    until(|| thread_answers(&h).iter().any(|t| t.starts_with("Hangar is busy"))).await;
}
