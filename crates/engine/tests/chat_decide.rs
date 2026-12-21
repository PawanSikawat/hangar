//! Deciding a draft from Telegram or Slack (#43), against local stand-ins for
//! both services: an HTTP server for the Bot and Web APIs and a WebSocket
//! server for Slack's Socket Mode. Nothing here reaches a real service.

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

// ---- the stand-ins --------------------------------------------------------------------

#[derive(Debug, Clone)]
struct Call {
    path: String,
    body: Value,
    bearer: Option<String>,
}

#[derive(Default)]
struct State {
    calls: Vec<Call>,
    msg: i64,
    updates: VecDeque<Value>,
    down: bool,
    next: i64,
    ws_url: String,
    acks: Vec<Value>,
    ws_tx: Option<mpsc::UnboundedSender<String>>,
    connects: usize,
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

    fn set_down(&self, down: bool) {
        self.st.lock().expect("lock").down = down;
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
    let (status, answer) = {
        let mut g = st.lock().expect("lock");
        if !path.ends_with("getUpdates") {
            g.calls.push(Call { path: path.clone(), body: body.clone(), bearer });
        }
        g.next += 1;
        let id = g.next;
        if g.down {
            (500, json!({ "ok": false, "description": "stand-in is down" }))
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
    if path.ends_with("getUpdates") && answer["result"].as_array().is_some_and(Vec::is_empty) {
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
    let text = answer.to_string();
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
}

fn resolver() -> hangar_engine::kremote::Resolver {
    hangar_engine::kremote::Resolver(Arc::new(|_: &str| Ok(vec!["1.1.1.1".parse().expect("ip")])))
}

async fn harness() -> H {
    harness_with(|_| {}).await
}

async fn harness_with(extra: impl FnOnce(&Path)) -> H {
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
    let e = Engine::builder(r)
        .store(Store::in_memory().expect("store"))
        .executors(Executors::default().with("claude", Arc::new(exec.clone())))
        .notifier(Arc::new(RecordingNotifier::default()))
        .alert_sender(Arc::new(sender.clone()))
        .chat_kit(ChatKit::local(&fake.http, &fake.http, resolver()))
        .build()
        .expect("engine");
    assert!(e.registry().problems.is_empty(), "{:#?}", e.registry().problems);
    H { home, e, exec, fake, sender }
}

async fn until(f: impl Fn() -> bool) {
    for _ in 0..500 {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("timed out");
}

async fn status_is(e: &Engine, id: &str, want: DraftStatus) {
    for _ in 0..500 {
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
}

async fn slack_on(h: &H) {
    h.e.set_alert_channel(ChannelKind::Slack, Some(Secret::Slack { url: SLACK_WEBHOOK.into() }), vec![Kind::RunFailed])
        .await
        .expect("channel");
    h.e.set_alert_interactive(ChannelKind::Slack, SLACK_USER.into(), Some(BOT.into()), Some(APP.into()), Some(SLACK_CHAT.into()))
        .await
        .expect("interactive");
    h.e.spawn_chat();
}

/// A run of `vote` that proposes one draft; the draft, waiting.
async fn propose(h: &H, action: &str, subject: &str, body: &str) -> Draft {
    h.exec.push_json(json!({ "summary": "s", "drafts": [{ "action": action, "subject": subject, "body": body, "rationale": "You asked to weigh in." }] }));
    let run =
        h.e.start_run("vote", StartRun::manual(json!({ "rc": "1" }).as_object().cloned().unwrap_or_else(Map::new))).await.expect("starts");
    for _ in 0..500 {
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

async fn audit_of(e: &Engine, subject: &str) -> Vec<hangar_core::model::AuditEntry> {
    e.store().list_audit(AuditFilter { subject: Some(subject.to_string()), ..Default::default() }).await.expect("audit")
}

fn base() -> &'static str {
    "http://127.0.0.1:7878"
}

// ---- Telegram ----------------------------------------------------------------------------

#[tokio::test]
async fn approving_in_telegram_decides_once_with_the_text_shown_and_names_the_channel() {
    let h = harness().await;
    telegram_on(&h).await;
    let d = propose(&h, "reply", "Re: [VOTE] 1.0", "+1 (non-binding)").await;
    until(|| h.fake.calls("sendMessage").len() == 1).await;
    let sent = h.fake.calls("sendMessage").remove(0);

    // The text shown is the Inbox's text, and the chat is the owner's.
    assert_eq!(sent.body["text"], remote::message(&d, "Reply", base(), remote::TELEGRAM_LIMIT).text);
    for part in
        ["vote proposes: Reply", "Subject: Re: [VOTE] 1.0", "+1 (non-binding)", "Why: You asked to weigh in.", &format!("#/inbox/{}", d.id)]
    {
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
    assert!(
        events.iter().any(|f| f.kind == hangar_core::friction::Kind::NotificationSent
            && f.element.as_ref().is_some_and(|t| t.as_str() == "telegram.approval")
            && f.entity.as_ref().is_some_and(|t| t.as_str() == d.id)),
        "the offer is the notification the time to decide is measured from"
    );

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
async fn rejecting_in_telegram_rejects_and_closes_the_message() {
    let h = harness().await;
    telegram_on(&h).await;
    let d = propose(&h, "reply", "Re: x", "text").await;
    until(|| h.fake.calls("sendMessage").len() == 1).await;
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
    let approve = tg_buttons(&h.fake.calls("sendMessage")[0])[0].1.clone();

    tg_press(&h, 1, "999", OWNER, &approve); // someone else, in the owner's chat (a group, a forward)
    tg_press(&h, 2, OWNER, "999", &approve); // the owner, in another chat
    until(|| h.fake.calls("answerCallbackQuery").len() == 2).await;
    let answers: Vec<String> =
        h.fake.calls("answerCallbackQuery").iter().map(|c| c.body["text"].as_str().unwrap_or_default().to_string()).collect();
    assert_eq!(answers[0], "Only the owner can decide here.");
    assert!(answers[1].contains("not the chat"));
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
            hangar_engine::remote::Origin { via: Via::Telegram, expect: Some(remote::text_hash(&d)) },
        )
        .await;
    assert!(matches!(stale, Err(EngineError::Conflict(m)) if m.contains("changed")), "decided against the old text");
    assert_eq!(h.e.store().get_draft(&d.id).await.expect("draft").status, DraftStatus::Pending);

    // A button past its 24 hours.
    let d2 = propose(&h, "reply", "Re: y", "second").await;
    until(|| h.fake.calls("sendMessage").len() == 2).await;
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
    let approve = tg_buttons(&h.fake.calls("sendMessage")[0])[0].1.clone();
    tg_press(&h, 1, OWNER, OWNER, &approve);
    status_is(&h.e, &d.id, DraftStatus::Sending).await;
    until(|| !h.fake.calls("answerCallbackQuery").is_empty() && !h.fake.calls("editMessageText").is_empty()).await;
    assert!(h.fake.calls("answerCallbackQuery")[0].body["text"].as_str().unwrap_or_default().contains("undo it in Hangar"));
    assert!(h.fake.calls("editMessageText")[0].body["text"].as_str().unwrap_or_default().contains("unless you undo it in Hangar"));
    // Undo is the Inbox's: the draft is waiting again, unchanged.
    let back = h.e.undo_send(&d.id).await.expect("undone");
    assert_eq!((back.status, back.body.as_str()), (DraftStatus::Pending, "text"));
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
    let answers: Vec<String> =
        h.fake.calls("answerCallbackQuery").iter().map(|c| c.body["text"].as_str().unwrap_or_default().to_string()).collect();
    assert_eq!(answers[0], "Only the owner can decide here.");
    assert!(answers[1].starts_with("Test: your press reached Hangar"));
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
    for bad in ["@pawan", "", "12 3"] {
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
    assert!(h.e.remove_alert_interactive(ChannelKind::Telegram).await.is_ok(), "set before, kept through the secret change");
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
    let post = h.fake.calls("chat.postMessage").remove(0);
    assert_eq!(post.bearer.as_deref(), Some(BOT));
    assert_eq!(post.body["channel"], SLACK_CHAT);
    let blocks = &post.body["blocks"];
    assert_eq!(blocks[0]["text"]["text"], remote::message(&d, "Reply", base(), remote::SLACK_LIMIT).text, "the text shown is the Inbox's");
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
    assert!(refused.iter().filter(|a| a.detail["why"] == "used").count() >= 2);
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
    assert_eq!(h.e.store().offers_for(&d.id).await.expect("offers").len(), 1);
    // Offered once, however many times the alert is raised again for it.
    assert!(h.e.remote_view(&h.e.store().get_draft(&d.id).await.expect("draft")).await.offered_on == vec![ChannelKind::Telegram]);
}

#[tokio::test]
async fn curl_carries_a_chat_call_with_its_token_in_a_private_file_and_hands_back_the_answer() {
    use hangar_engine::alerts::CurlSender;
    use hangar_engine::chat::{ChatCall, ChatHttp, CurlChat};
    let t = tempfile::tempdir().expect("tempdir");
    let d = t.path().display();
    let script = format!(
        "#!/bin/sh\necho \"$@\" > \"{d}/args\"\nout=''\nwhile [ $# -gt 0 ]; do if [ \"$1\" = -K ]; then cp \"$2\" \"{d}/config\"; fi; if [ \"$1\" = --output ]; then out=\"$2\"; fi; shift; done\nprintf '{{\"ok\":true,\"ts\":\"1.2\"}}' > \"$out\"\nprintf 200\n"
    );
    let curl = t.path().join("curl");
    std::fs::write(&curl, script).expect("script");
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::set_permissions(&curl, std::fs::Permissions::from_mode(0o755)).expect("exec");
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
    for _ in 0..500 {
        let r = h.e.store().get_run(&run.id).await.expect("run");
        if r.status.is_terminal() && !h.e.is_active(&run.id) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let d = h.e.store().list_drafts(DraftFilter { run_id: Some(run.id), ..Default::default() }).await.expect("drafts").remove(0);
    // Offered once, whichever of the alert and the check came first, and only after the check.
    until(|| h.fake.calls("sendMessage").len() == 1).await;
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(h.fake.calls("sendMessage").len(), 1);
    let now = h.e.store().get_draft(&d.id).await.expect("draft");
    assert!(now.delivery.as_ref().is_some_and(|x| x.resolved.is_some()), "checked first");
    let text = h.fake.calls("sendMessage")[0].body["text"].as_str().unwrap_or_default().to_string();
    assert!(text.contains("To: dev@example.org"), "{text}");
    assert_eq!(
        text,
        remote::message(&now, "Reply", base(), remote::TELEGRAM_LIMIT).text,
        "the text shown is the Inbox's, recipients included"
    );
}

#[tokio::test]
async fn a_newer_draft_for_the_same_reply_closes_the_older_ones_message() {
    let h = harness().await;
    telegram_on(&h).await;
    propose(&h, "reply", "Re: same thread", "first version").await;
    until(|| h.fake.calls("sendMessage").len() == 1).await;
    let newer = propose(&h, "reply", "Re: same thread", "second version").await;
    until(|| !h.fake.calls("editMessageText").is_empty()).await;
    assert!(h.fake.calls("editMessageText")[0].body["text"].as_str().unwrap_or_default().contains("replaced by a newer draft"));
    until(|| h.fake.calls("sendMessage").len() == 2).await;
    assert_eq!(h.e.store().get_draft(&newer.id).await.expect("draft").status, DraftStatus::Pending);
}

#[tokio::test]
async fn the_tick_says_when_buttons_expired_and_the_supervisor_follows_the_settings_until_hangar_stops() {
    let h = harness().await;
    telegram_on(&h).await;
    slack_on(&h).await;
    until(|| h.e.chat_status(ChannelKind::Telegram).is_some_and(|s| s.state == "listening")).await;
    let d = propose(&h, "reply", "Re: x", "text").await;
    until(|| h.fake.calls("sendMessage").len() == 1 && h.fake.calls("chat.postMessage").len() == 1).await;
    h.e.store().age_offers(25).await.expect("aged");
    h.e.tick().await;
    until(|| h.fake.calls("editMessageText").len() == 1 && h.fake.calls("chat.update").len() == 1).await;
    assert!(h.fake.calls("editMessageText")[0].body["text"].as_str().unwrap_or_default().contains("expired"));
    assert_eq!(h.e.store().get_draft(&d.id).await.expect("draft").status, DraftStatus::Pending, "an expiry decides nothing");

    // A changed owner restarts the connection; Slack's tokens are kept when not given again.
    h.e.set_alert_interactive(ChannelKind::Telegram, "5999999999".into(), None, None, None).await.expect("changed");
    h.e.set_alert_interactive(ChannelKind::Slack, "U02ZZZZZZ".into(), None, None, None).await.expect("owner only");
    assert!(
        matches!(h.e.alert_settings().expect("settings").channels[&ChannelKind::Slack].interactive, Some(hangar_core::alerts::Interactive::Slack { ref bot_token, .. }) if bot_token == BOT)
    );
    let before = h.fake.connects();
    until(|| h.fake.connects() > before).await;

    // Stopping Hangar ends the supervisor and cancels the connections.
    h.e.stop_all_runs(Duration::from_millis(10)).await;
    h.e.set_alert_interactive(ChannelKind::Telegram, OWNER.into(), None, None, None).await.expect("wakes it");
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
