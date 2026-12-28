use super::funnel::tests::Fake;
use super::*;
use crate::db::{Avatar, Provider};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

const REDIRECT: &str = "https://grok.com/callback";
const VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";

/// A runtime whose familiars answer once `gate` opens, and a person who answers as `allows` says.
struct FakeHost {
    db: Arc<Db>,
    gate: Semaphore,
    /// None leaves the question on screen.
    allows: Mutex<Option<Decision>>,
    asked: Mutex<Vec<String>>,
    stopped: Mutex<Vec<String>>,
    approvals: approvals::Approvals,
    starting: Mutex<bool>,
    /// Ends the turns that are running.
    cut: Notify,
}

struct Handle(Arc<FakeHost>);

impl Host for Handle {
    fn busy(&self) -> Vec<String> {
        vec!["scribe".into()]
    }

    fn waiting(&self, chat: &SideChat) -> bool {
        self.0.approvals.waiting_in(&chat.target_id, &chat.id)
    }

    fn side_turn(&self, chat: &str, handoff: i64, app: &str, message: &str) -> BoxFuture<'static, TurnOutcome> {
        let (host, chat, source, message) = (self.0.clone(), chat.to_string(), format!("From {app}"), message.to_string());
        Box::pin(async move {
            let target = side::get(&host.db, &chat).unwrap().unwrap().target_id;
            host.db.insert_message_in(&chat, &target, "user", &message, "done", Some(&source)).unwrap();
            handoffs::set(&host.db, handoff, Status::Accepted).unwrap();
            tokio::select! {
                permit = host.gate.acquire() => permit.unwrap().forget(),
                _ = host.cut.notified() => {
                    handoffs::set(&host.db, handoff, Status::Failed).unwrap();
                    return TurnOutcome::Stopped;
                }
            }
            if message == "fail" {
                host.db.insert_message_in(&chat, &target, "error", "Usage limit reached", "done", None).unwrap();
                handoffs::set(&host.db, handoff, Status::Failed).unwrap();
                return TurnOutcome::Failed("Usage limit reached".into());
            }
            let reply = format!("You said {message}");
            host.db.insert_message_in(&chat, &target, "assistant", &reply, "done", None).unwrap();
            handoffs::set(&host.db, handoff, Status::Done).unwrap();
            TurnOutcome::Done(reply)
        })
    }

    fn approve<'a>(&'a self, chat: &'a str, request: approvals::Request) -> BoxFuture<'a, Decision> {
        self.0.asked.lock().unwrap().push(request.title.clone());
        let decision = *self.0.allows.lock().unwrap();
        Box::pin(async move {
            match decision {
                Some(decision) => decision,
                None => self.0.approvals.wait_for(request, Some(chat)).await.unwrap(),
            }
        })
    }

    /// Like the runtime, this does nothing for a turn that is still `starting`.
    fn stop(&self, lane: String) -> BoxFuture<'static, ()> {
        let host = self.0.clone();
        Box::pin(async move {
            host.stopped.lock().unwrap().push(lane);
            if !std::mem::take(&mut *host.starting.lock().unwrap()) {
                host.cut.notify_waiters();
            }
        })
    }

    fn emit(&self, _event: &str) {}
}

struct Setup {
    outside: Arc<Outside>,
    host: Arc<FakeHost>,
    tailscale: Arc<Fake>,
}

struct SharedFake(Arc<Fake>);

impl Tailscale for SharedFake {
    fn run<'a>(&'a self, args: &'a [&'a str], wait: Duration) -> BoxFuture<'a, Result<link::Ran, link::NoCli>> {
        self.0.run(args, wait)
    }
}

fn familiar(db: &Db, id: &str, name: &str, access: crate::db::Access) {
    let agent = Agent {
        id: id.into(),
        name: name.into(),
        provider: Provider::Claude,
        model: None,
        workspace: format!("/tmp/{id}"),
        access,
        session_id: None,
        avatar: Avatar::for_seed(id),
        effort: None,
        active_model: None,
        coven_id: None,
        host: None,
        created_at: now_ms(),
    };
    db.insert_agent(&agent).unwrap();
}

/// A server that's on, at a port of its own, with one workspace familiar and one with full access.
async fn setup() -> Setup {
    setup_with(false).await
}

async fn setup_with(hangs: bool) -> Setup {
    let db = Arc::new(Db::open_in_memory().unwrap());
    familiar(&db, "scribe", "Scribe", crate::db::Access::Workspace);
    familiar(&db, "root", "Root", crate::db::Access::Full);
    let host = Arc::new(FakeHost {
        db: db.clone(),
        gate: Semaphore::new(100),
        allows: Mutex::new(Some(Decision::Once)),
        asked: Mutex::default(),
        stopped: Mutex::default(),
        approvals: approvals::Approvals::default(),
        starting: Mutex::default(),
        cut: Notify::new(),
    });
    // Held together, so they differ.
    let free = [0, 0].map(|port| std::net::TcpListener::bind(("127.0.0.1", port)).unwrap());
    let [port, public_port] = free.map(|listener| listener.local_addr().unwrap().port());
    let tailscale = Arc::new(Fake { hangs, ..Fake::new(json!({ "TCP": { "443": { "HTTPS": true } } })) });
    let outside = Outside::new(db, Arc::new(Handle(host.clone())), Arc::new(SharedFake(tailscale.clone())), port, public_port);
    outside.switch(ON, true).unwrap();
    outside.refresh().await;
    Setup { outside, host, tailscale }
}

struct Answer {
    status: u16,
    head: String,
    body: String,
}

impl Answer {
    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or_else(|_| panic!("{}", self.body))
    }

    fn header(&self, name: &str) -> Option<&str> {
        self.head.lines().find_map(|line| line.split_once(": ").filter(|(key, _)| key.eq_ignore_ascii_case(name)).map(|(_, value)| value))
    }
}

impl Setup {
    fn local(&self) -> String {
        format!("127.0.0.1:{}", self.outside.port)
    }

    async fn send(&self, host: &str, method: &str, path: &str, token: Option<&str>, body: &str) -> Answer {
        self.send_sized(host, method, path, token, body, body.len()).await
    }

    /// `send` with a Content-Length of `length`.
    async fn send_sized(&self, host: &str, method: &str, path: &str, token: Option<&str>, body: &str, length: usize) -> Answer {
        self.send_to(self.outside.port, host, method, path, token, body, length).await
    }

    #[allow(clippy::too_many_arguments)]
    async fn send_to(&self, port: u16, host: &str, method: &str, path: &str, token: Option<&str>, body: &str, length: usize) -> Answer {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let auth = token.map(|t| format!("Authorization: Bearer {t}\r\n")).unwrap_or_default();
        let request = format!("{method} {path} HTTP/1.1\r\nHost: {host}\r\n{auth}Content-Length: {length}\r\n\r\n{body}");
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).await.unwrap();
        let (head, body) = response.split_once("\r\n\r\n").unwrap_or_default();
        Answer { status: head.get(9..12).and_then(|s| s.parse().ok()).unwrap_or(0), head: head.into(), body: body.into() }
    }

    async fn post(&self, path: &str, body: &str) -> Answer {
        self.send(&self.local(), "POST", path, None, body).await
    }

    async fn register(&self) -> String {
        let answer = self.post("/oauth/register", &json!({ "client_name": "Grok Bot", "redirect_uris": [REDIRECT] }).to_string()).await;
        assert_eq!(answer.status, 201);
        answer.json()["client_id"].as_str().unwrap().to_string()
    }

    fn form(client: &str, more: &str) -> String {
        let challenge = crate::connectors::code_challenge(VERIFIER);
        format!("client_id={client}&redirect_uri={REDIRECT}&response_type=code&code_challenge={challenge}&code_challenge_method=S256&state=s1{more}")
    }

    /// The code the browser carries back to the app.
    async fn grant(&self, client: &str, access: Access) -> String {
        let code = self.outside.new_code(access).unwrap().code;
        let answer = self.post("/oauth/authorize", &Self::form(client, &format!("&approval={}", code.to_lowercase()))).await;
        assert_eq!(answer.status, 303, "{}", answer.body);
        let back = tauri::Url::parse(answer.header("location").unwrap()).unwrap();
        let fields = oauth::fields(back.query().unwrap());
        assert_eq!((fields["state"].as_str(), fields["iss"].as_str()), ("s1", format!("http://{}", self.local()).as_str()));
        fields["code"].clone()
    }

    fn trade(client: &str, grant: &str, verifier: &str) -> String {
        format!("grant_type=authorization_code&client_id={client}&redirect_uri={REDIRECT}&code={grant}&code_verifier={verifier}")
    }

    async fn sign_in(&self, access: Access) -> String {
        let client = self.register().await;
        let grant = self.grant(&client, access).await;
        let answer = self.post("/oauth/token", &Self::trade(&client, &grant, VERIFIER)).await;
        assert_eq!(answer.status, 200, "{}", answer.body);
        answer.json()["access_token"].as_str().unwrap().to_string()
    }

    async fn rpc(&self, token: &str, method: &str, params: Value) -> Answer {
        let body = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params }).to_string();
        self.send(&self.local(), "POST", "/mcp", Some(token), &body).await
    }

    /// Calls a tool, and returns its result or its error.
    async fn tool(&self, token: &str, name: &str, arguments: Value) -> Result<Value, String> {
        let answer = self.rpc(token, "tools/call", json!({ "name": name, "arguments": arguments })).await;
        assert_eq!(answer.status, 200, "{}", answer.body);
        let result = answer.json()["result"].clone();
        let text = result["content"][0]["text"].as_str().unwrap().to_string();
        if result["isError"] == true { Err(text) } else { Ok(serde_json::from_str(&text).unwrap()) }
    }
}

#[tokio::test]
async fn an_app_signs_in_messages_a_familiar_and_hears_back() {
    let s = setup().await;
    // An MCP client starts with no token and follows the addresses it's given.
    let first = s.send(&s.local(), "POST", "/mcp", None, "{}").await;
    let metadata = format!("http://{}/.well-known/oauth-protected-resource/mcp", s.local());
    assert_eq!((first.status, first.header("www-authenticate")), (401, Some(format!("Bearer resource_metadata=\"{metadata}\"").as_str())));
    let resource = s.send(&s.local(), "GET", "/.well-known/oauth-protected-resource/mcp", None, "").await.json();
    assert_eq!(resource["authorization_servers"][0], format!("http://{}", s.local()));
    let server = s.send(&s.local(), "GET", "/.well-known/oauth-authorization-server", None, "").await.json();
    assert_eq!(server["token_endpoint"], format!("http://{}/oauth/token", s.local()));
    let client = s.register().await;
    let page = s.send(&s.local(), "GET", &format!("/oauth/authorize?{}", Setup::form(&client, "")), None, "").await;
    assert!(page.status == 200 && page.body.contains("Connect Grok Bot to Grimoire") && page.header("x-frame-options") == Some("DENY"));

    let token = s.sign_in(Access::Message).await;
    assert!(s.outside.app_for(Some(&format!("bearer {token}"))).is_some());
    assert!(s.outside.app_for(Some(&format!("Basic {token}"))).is_none());
    let hello = s.rpc(&token, "initialize", json!({ "protocolVersion": "2099-01-01" })).await.json();
    assert_eq!(hello["result"]["protocolVersion"], "2025-06-18", "never claims a version it doesn't know");
    let ready = s.send(&s.local(), "POST", "/mcp", Some(&token), r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#).await;
    assert_eq!((ready.status, ready.body.as_str()), (202, ""));
    let familiars = s.tool(&token, "list_familiars", json!({})).await.unwrap();
    assert_eq!((&familiars["familiars"][0]["name"], &familiars["familiars"][0]["working"]), (&json!("Scribe"), &json!(true)));

    let sent = s.tool(&token, "send_message", json!({ "familiar": "scribe", "message": "hello" })).await.unwrap();
    let conversation = sent["conversation"].clone();
    let reply = s.tool(&token, "wait_for_reply", json!({ "conversation": conversation })).await.unwrap();
    assert_eq!((&reply["status"], &reply["reply"]), (&json!("done"), &json!("You said hello")));
    // A follow-up stays in the conversation, and its own reply comes back.
    s.tool(&token, "send_message", json!({ "familiar": "Scribe", "message": "again", "conversation": conversation })).await.unwrap();
    let reply = s.tool(&token, "wait_for_reply", json!({ "conversation": conversation })).await.unwrap();
    assert_eq!(reply["reply"], "You said again");
    s.tool(&token, "send_message", json!({ "familiar": "Scribe", "message": "fail", "conversation": conversation })).await.unwrap();
    let reply = s.tool(&token, "wait_for_reply", json!({ "conversation": conversation })).await.unwrap();
    assert_eq!((&reply["status"], &reply["error"]), (&json!("failed"), &json!("Usage limit reached")));

    // The person sees all of it under Handoffs, and none of it in the familiar's own chat.
    let list = handoffs::list(&s.outside.db, 10).unwrap();
    assert_eq!((list.len(), list[0].from_name.as_str(), list[0].from_mac.as_deref(), list[0].to_name.as_str()), (3, "Grok Bot (outside app)", None, "Scribe"));
    assert!(s.outside.db.list_messages("scribe", None, 10).unwrap().is_empty());
    let status = s.outside.status().unwrap();
    assert_eq!((status.apps.len(), status.apps[0].host.as_str(), status.apps[0].last_seen.is_some()), (1, "grok.com", true));
}

#[tokio::test]
async fn an_app_only_gets_what_its_code_gave_it() {
    let s = setup().await;
    let (reader, writer, full) = (s.sign_in(Access::Read).await, s.sign_in(Access::Message).await, s.sign_in(Access::Full).await);
    let names = |tools: Value| tools["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    assert_eq!(names(s.rpc(&reader, "tools/list", json!({})).await.json()), ["list_familiars", "read_chat"]);
    assert_eq!(names(s.rpc(&writer, "tools/list", json!({})).await.json()).len(), 5);
    let to = |familiar: &str| json!({ "familiar": familiar, "message": "hi" });
    // Leaving a tool off the list isn't what stops it.
    assert!(s.tool(&reader, "send_message", to("Scribe")).await.unwrap_err().contains("may only read"));
    assert!(s.tool(&writer, "send_message", to("Root")).await.unwrap_err().contains("full access"));
    let started = s.tool(&full, "send_message", to("Root")).await.unwrap()["conversation"].clone();
    // Another app can't read, follow up in or stop a conversation it didn't start.
    for (tool, more) in [("wait_for_reply", json!({})), ("stop_reply", json!({})), ("send_message", to("Scribe"))] {
        let mut arguments = more;
        arguments["conversation"] = started.clone();
        assert!(s.tool(&writer, tool, arguments).await.unwrap_err().contains("no conversation with that id"), "{tool}");
    }
    assert!(s.host.stopped.lock().unwrap().is_empty());

    let db = &s.outside.db;
    db.insert_message("scribe", "user", "My question", "done").unwrap();
    db.insert_message("scribe", "tool", "$ cat secret", "done").unwrap();
    db.insert_message("scribe", "assistant", "My answer", "done").unwrap();
    let chat = s.tool(&reader, "read_chat", json!({ "familiar": "Scribe" })).await.unwrap();
    let rows: Vec<_> = chat["messages"].as_array().unwrap().iter().map(|m| (m["from"].as_str().unwrap(), m["text"].as_str().unwrap())).collect();
    assert_eq!(rows, [("The person", "My question"), ("Scribe", "My answer")]);
}

#[tokio::test]
async fn signing_in_again_cannot_keep_the_previous_conversation_permissions() {
    let s = setup().await;
    let client = s.register().await;
    let sign_in = |access| { let (s, client) = (&s, &client); async move {
        let grant = s.grant(client, access).await;
        s.post("/oauth/token", &Setup::trade(client, &grant, VERIFIER)).await.json()["access_token"].as_str().unwrap().to_string()
    } };
    let full = sign_in(Access::Full).await;
    let chat = s.tool(&full, "send_message", json!({ "familiar": "Root", "message": "hello" })).await.unwrap()["conversation"].clone();
    for access in [Access::Message, Access::Read] {
        let token = sign_in(access).await;
        for name in ["wait_for_reply", "stop_reply"] {
            assert!(s.tool(&token, name, json!({ "conversation": chat, "seconds": 0 })).await.is_err(), "{access:?} {name}");
        }
    }
}

#[tokio::test]
async fn a_familiar_stays_alone_with_an_app() {
    let s = setup().await;
    let token = s.sign_in(Access::Message).await;
    let sent = s.tool(&token, "send_message", json!({ "familiar": "Scribe", "message": "hi" })).await.unwrap();
    let db = &s.outside.db;
    for tool in ["ask_familiar", "message_familiar"] {
        assert!(check_lane(db, sent["conversation"].as_str(), tool).is_err(), "Root has more access than the app was given");
        let own = side::create(db, "root", "scribe", "hi").unwrap();
        let linked = side::create_remote(db, "a-linked-mac", "x", "X", "scribe", "hi").unwrap();
        assert!(check_lane(db, Some(&own.id), tool).is_ok() && check_lane(db, Some(&linked.id), tool).is_ok() && check_lane(db, None, tool).is_ok());
    }
    assert!(check_lane(db, sent["conversation"].as_str(), "read_memory").is_ok());
}

#[tokio::test]
async fn approval_codes_work_once_and_die_after_wrong_tries() {
    let s = setup().await;
    let client = s.register().await;
    let post = |code: String| { let (s, client) = (&s, &client); async move { s.post("/oauth/authorize", &Setup::form(client, &format!("&approval={code}"))).await } };
    assert_eq!(post("AAAAAAAA".into()).await.status, 403, "no code is live");
    let code = s.outside.new_code(Access::Full).unwrap().code;
    assert_eq!(post(code.clone()).await.status, 303);
    assert_eq!(post(code).await.status, 403, "used");
    let code = s.outside.new_code(Access::Full).unwrap().code;
    for _ in 0..CODE_TRIES {
        let wrong = post("wrong".into()).await;
        assert!(wrong.status == 403 && wrong.header("location").is_none());
    }
    assert_eq!(post(code).await.status, 403, "too many misses");
    let code = s.outside.new_code(Access::Full).unwrap().code;
    assert_eq!(s.outside.use_code(&code, Instant::now() + link::CODE_TTL), None, "expired");
    // An edited form can't send the code anywhere else, and doesn't use it up.
    let evil = Setup::form(&client, &format!("&approval={code}")).replace("https://grok.com", "https://evil.com");
    let refused = s.post("/oauth/authorize", &evil).await;
    assert!(refused.status == 400 && refused.header("location").is_none());
    assert_eq!(post(code).await.status, 303);
}

#[tokio::test]
async fn only_the_app_that_started_a_sign_in_can_finish_it() {
    let s = setup().await;
    let (client, other) = (s.register().await, s.register().await);
    for (who, verifier, more) in [(&other, VERIFIER, ""), (&client, "wrong-verifier-wrong-verifier-wrong-verifier-x", ""), (&client, "", ""), (&client, VERIFIER, "&resource=https://other.example/mcp")] {
        let grant = s.grant(&client, Access::Read).await;
        let refused = s.post("/oauth/token", &format!("{}{more}", Setup::trade(who, &grant, verifier))).await;
        assert_eq!((refused.status, refused.json()), (400, json!({ "error": "invalid_grant" })));
        // A failed try spends it.
        assert_eq!(s.post("/oauth/token", &Setup::trade(&client, &grant, VERIFIER)).await.status, 400);
    }
    assert!(s.outside.apps().unwrap().is_empty());
    let grant = s.grant(&client, Access::Read).await;
    assert_eq!(s.post("/oauth/token", &Setup::trade(&client, &grant, VERIFIER)).await.status, 200);
    assert_eq!(s.post("/oauth/token", &Setup::trade(&client, &grant, VERIFIER)).await.status, 400, "a grant works once");
}

#[tokio::test]
async fn a_removed_or_expired_app_is_out_at_once() {
    let s = setup().await;
    let (token, second) = (s.sign_in(Access::Message).await, s.sign_in(Access::Message).await);
    s.host.gate.forget_permits(100);
    let sent = s.tool(&token, "send_message", json!({ "familiar": "Scribe", "message": "hi" })).await.unwrap();
    let conversation = sent["conversation"].as_str().unwrap().to_string();
    let id = s.outside.apps().unwrap()[0].id.clone();
    let waiting = s.rpc(&token, "tools/call", json!({ "name": "wait_for_reply", "arguments": { "conversation": conversation } }));
    let remove = async {
        tokio::time::sleep(Duration::from_millis(200)).await;
        s.outside.remove(&id).unwrap();
    };
    let (waited, ()) = tokio::join!(waiting, remove);
    assert_eq!(waited.status, 401, "how it ended stays here");
    assert_eq!(*s.host.stopped.lock().unwrap(), [side::lane_key("scribe", &conversation)]);
    assert_eq!(s.rpc(&token, "tools/list", json!({})).await.status, 401);

    let mut apps = s.outside.apps().unwrap();
    assert_eq!(s.rpc(&second, "tools/list", json!({})).await.status, 200, "other apps stay");
    apps[0].expires_at = now_ms() - 1;
    s.outside.save_apps(&apps).unwrap();
    assert_eq!(s.rpc(&second, "tools/list", json!({})).await.status, 401);

    let third = s.sign_in(Access::Read).await;
    assert_eq!(s.post("/oauth/revoke", &format!("token={third}")).await.status, 200);
    assert_eq!(s.rpc(&third, "tools/list", json!({})).await.status, 401);
    // Only a hash of each token is kept.
    let fourth = s.sign_in(Access::Read).await;
    assert!(!s.outside.db.setting(APPS).unwrap().unwrap().contains(&fourth));
}

#[tokio::test]
async fn the_person_can_be_asked_first() {
    let s = setup().await;
    let token = s.sign_in(Access::Message).await;
    delegation::save(&s.outside.db, delegation::Settings { approve: true, ..Default::default() }).unwrap();
    *s.host.allows.lock().unwrap() = Some(Decision::Deny);
    let sent = s.tool(&token, "send_message", json!({ "familiar": "Scribe", "message": "hi" })).await.unwrap();
    let reply = s.tool(&token, "wait_for_reply", json!({ "conversation": sent["conversation"] })).await.unwrap();
    assert_eq!((&reply["status"], &reply["error"]), (&json!("failed"), &json!("The person didn't allow this.")));
    assert_eq!(*s.host.asked.lock().unwrap(), ["Grok Bot wants to message Scribe"]);
}

#[tokio::test]
async fn a_question_that_appears_during_the_wait_is_reported_at_timeout() {
    let s = setup().await;
    s.sign_in(Access::Message).await;
    let app = s.outside.apps().unwrap().pop().unwrap();
    delegation::save(&s.outside.db, delegation::Settings { approve: true, ..Default::default() }).unwrap();
    *s.host.allows.lock().unwrap() = None;
    tokio::time::pause();
    let sent = s.outside.send(&app, &json!({ "familiar": "Scribe", "message": "hi" })).unwrap();
    assert!(s.host.approvals.waiting().is_empty());
    let state = s.outside.wait(&app, &sent).await.unwrap();
    assert!(state["note"].as_str().unwrap().contains("waiting for the person"));
    let request = s.host.approvals.waiting().pop().unwrap();
    assert_eq!(request.agent_id, "scribe");
    s.host.approvals.answer(&request.id, Decision::Deny).unwrap();
    assert_eq!(s.outside.wait(&app, &sent).await.unwrap()["status"], "failed");
}

#[tokio::test]
async fn only_the_conversation_asking_for_vault_access_reports_it() {
    use crate::vault;
    let s = setup().await;
    let token = s.sign_in(Access::Message).await;
    s.host.gate.forget_permits(100);
    let send = || s.tool(&token, "send_message", json!({ "familiar": "Scribe", "message": "hi" }));
    let first = send().await.unwrap()["conversation"].clone();
    let second = send().await.unwrap()["conversation"].clone();
    let status = |chat: &Value| s.tool(&token, "wait_for_reply", json!({ "conversation": chat, "seconds": 0 }));
    let input = vault::ItemInput {
        id: None, kind: vault::Kind::Login, name: "Example".into(), site: None, username: None,
        secret: json!({ "password": "example" }).as_object().unwrap().clone(),
    };
    let item = vault::save(&s.outside.db, &vault::MemoryStore::new(), input).unwrap();
    let key = side::lane_key("scribe", first.as_str().unwrap());
    let (caller, chat) = side::split(&key);
    let ask = |question: approvals::Request| async {
        assert_eq!(question.agent_id, "scribe");
        let id = question.id.clone();
        let main = s.host.approvals.wait_for(question.clone(), None);
        assert!(status(&first).await.unwrap().get("note").is_none(), "the main chat is unrelated");
        s.host.approvals.answer(&id, Decision::Deny).unwrap();
        assert_eq!(main.await.unwrap(), Decision::Deny);
        let answer = s.host.approvals.wait_for(question, chat);
        assert!(status(&second).await.unwrap().get("note").is_none());
        let state = status(&first).await.unwrap();
        assert!(state["status"] == "working" && state["note"].as_str().is_some_and(|note| note.contains("waiting for the person")), "{state}");
        s.host.approvals.answer(&id, Decision::Deny).unwrap();
        answer.await.unwrap()
    };
    assert!(tools::allow_vault_use(&s.outside.db, caller, &item, "password", "use login", ask).await.is_err());
    assert!(status(&first).await.unwrap().get("note").is_none());
}

#[tokio::test]
async fn an_app_can_only_have_so_much_going() {
    let s = setup().await;
    let token = s.sign_in(Access::Message).await;
    s.host.gate.forget_permits(100);
    let send = |more: Value| { let (s, token) = (&s, &token); async move {
        let mut arguments = json!({ "familiar": "Scribe", "message": "hi" });
        arguments.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        s.tool(token, "send_message", arguments).await
    } };
    let first = send(json!({})).await.unwrap()["conversation"].clone();
    assert!(send(json!({ "conversation": first })).await.unwrap_err().contains("still on your last message"));
    for _ in 1..IN_FLIGHT {
        send(json!({})).await.unwrap();
    }
    assert!(send(json!({})).await.unwrap_err().contains("in progress"));
    assert!(send(json!({ "message": " " })).await.is_err() && send(json!({ "message": "x".repeat(MAX_TEXT_CHARS + 1) })).await.is_err());
}

#[tokio::test]
async fn a_stop_reaches_a_message_wherever_it_is() {
    let s = setup().await;
    let token = s.sign_in(Access::Message).await;
    s.host.gate.forget_permits(100);
    let send = |more: Value| { let (s, token) = (&s, &token); async move {
        let mut arguments = json!({ "familiar": "Scribe", "message": "hi" });
        arguments.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        s.tool(token, "send_message", arguments).await.unwrap()["conversation"].clone()
    } };
    let end = |chat: Value| { let (s, token) = (&s, &token); async move { s.tool(token, "wait_for_reply", json!({ "conversation": chat, "seconds": 5 })).await.unwrap() } };
    let stop = |chat: Value| { let (s, token) = (&s, &token); async move { s.tool(token, "stop_reply", json!({ "conversation": chat })).await.unwrap()["stopping"].clone() } };

    // The first try finds a turn that is still starting, so it takes a second.
    *s.host.starting.lock().unwrap() = true;
    let chat = send(json!({})).await;
    assert_eq!((stop(chat.clone()).await, end(chat.clone()).await["status"].clone()), (json!(true), json!("failed")));
    assert_eq!(*s.host.stopped.lock().unwrap(), vec![side::lane_key("scribe", chat.as_str().unwrap()); 2]);
    // With nothing running there's nothing to stop, and the next message isn't cut short by the last stop.
    assert_eq!(stop(chat.clone()).await, json!(false));
    s.host.gate.add_permits(1);
    send(json!({ "conversation": chat })).await;
    assert_eq!(end(chat).await["reply"], "You said hi");

    // A message the person hasn't decided on never starts.
    delegation::save(&s.outside.db, delegation::Settings { approve: true, ..Default::default() }).unwrap();
    *s.host.allows.lock().unwrap() = None;
    let chat = send(json!({})).await;
    stop(chat.clone()).await;
    assert!(end(chat).await["error"].as_str().unwrap().contains("before the familiar started"));

    // Turning the server off stops everything.
    delegation::save(&s.outside.db, delegation::Settings::default()).unwrap();
    let chat = send(json!({})).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    s.outside.switch(ON, false).unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(handoffs::latest(&s.outside.db, chat.as_str().unwrap()).unwrap(), Some(Status::Failed));
}

#[tokio::test]
async fn nothing_is_asked_for_an_app_that_is_already_out() {
    let s = setup().await;
    s.sign_in(Access::Message).await;
    delegation::save(&s.outside.db, delegation::Settings { approve: true, ..Default::default() }).unwrap();
    let app = s.outside.apps().unwrap()[0].clone();
    let chat = side::create_remote(&s.outside.db, PEER, &app.id, &app.name, "scribe", "hi").unwrap();
    // A message can be recorded just as the switch goes off, or the app is removed.
    s.outside.switch(ON, false).unwrap();
    assert!(s.outside.run(&app, &chat.id, 0, "hi").await.is_err());
    s.outside.switch(ON, true).unwrap();
    s.outside.remove(&app.id).unwrap();
    assert!(s.outside.run(&app, &chat.id, 0, "hi").await.unwrap_err().contains("removed"));
    assert!(s.host.asked.lock().unwrap().is_empty());
    // The switch also stops what's left from an app whose sign-in ran out.
    handoffs::record(&s.outside.db, &chat.id, "message", "hi", Status::Accepted).unwrap();
    s.outside.switch(ON, false).unwrap();
    assert!(s.outside.stops.lock().unwrap().contains(&chat.id));
}

#[tokio::test]
async fn a_failed_preflight_has_nothing_to_close() {
    let s = setup().await;
    s.tailscale.config.lock().unwrap()["TCP"] = json!({ "443": {}, "8443": {}, "10000": {} });
    s.outside.switch(PUBLIC, true).unwrap();
    s.outside.refresh().await;
    assert!(s.outside.status().unwrap().problem.is_some());
    assert!(!s.outside.flag(OPENED));
    s.outside.switch(PUBLIC, false).unwrap();
    s.outside.refresh().await;
    assert!(s.outside.status().unwrap().problem.is_none());
    assert!(s.tailscale.changes.lock().unwrap().is_empty());
}

#[tokio::test]
async fn an_address_closed_in_tailscale_stays_closed() {
    let s = setup().await;
    s.outside.switch(PUBLIC, true).unwrap();
    s.outside.refresh().await;
    assert!(s.outside.status().unwrap().public_url.is_some());
    assert!(s.outside.needs_refresh());
    *s.tailscale.config.lock().unwrap() = json!({});
    s.outside.refresh().await;
    s.outside.refresh().await;
    let status = s.outside.status().unwrap();
    assert!(status.public_url.is_none() && status.problem.is_some());
    assert_eq!(s.tailscale.changes.lock().unwrap().len(), 1);
    s.outside.switch(PUBLIC, false).unwrap();
    s.outside.refresh().await;
    assert!(TcpStream::connect(("127.0.0.1", s.outside.public_port)).await.is_err());
    s.outside.switch(PUBLIC, true).unwrap();
    s.outside.refresh().await;
    assert!(s.outside.status().unwrap().public_url.is_some());
}

#[tokio::test]
async fn quitting_does_not_wait_for_an_address_that_is_still_opening() {
    let s = setup_with(true).await;
    s.outside.switch(PUBLIC, true).unwrap();
    let outside = s.outside.clone();
    let opening = tokio::spawn(async move { outside.refresh().await });
    while s.tailscale.changes.lock().unwrap().is_empty() {
        tokio::task::yield_now().await;
    }
    // A second refresh is already waiting behind the first when the person quits.
    tokio::time::timeout(Duration::from_secs(1), async {
        tokio::join!(biased; s.outside.refresh(), s.outside.quit());
    })
    .await
    .unwrap();
    opening.await.unwrap();
    assert!(!s.outside.flag(OPENED));
    assert_eq!(s.tailscale.changes.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn a_refresh_during_shutdown_cannot_reopen_the_public_address() {
    let s = setup().await;
    s.outside.switch(PUBLIC, true).unwrap();
    s.outside.refresh().await;
    assert!(s.outside.flag(OPENED));
    s.outside.quit().await;
    // The retry loop can still wake up while Grimoire is closing the browsers.
    s.outside.refresh().await;
    s.outside.refresh().await;
    assert!(s.outside.wants_public(), "the preference survives a restart");
    assert!(!s.outside.flag(OPENED));
    assert!(!s.tailscale.config.lock().unwrap()["TCP"].as_object().unwrap().contains_key("8443"));
    assert_eq!(s.tailscale.changes.lock().unwrap().len(), 2, "one open and one close");
}

#[tokio::test]
async fn a_lower_level_counts_from_the_moment_its_given() {
    let s = setup().await;
    let token = s.sign_in(Access::Full).await;
    let mut apps = s.outside.apps().unwrap();
    let old = apps[0].clone();
    apps[0].access = Access::Message;
    s.outside.save_apps(&apps).unwrap();
    // `run` is handed the app as it was when it sent the message.
    let chat = side::create_remote(&s.outside.db, PEER, &old.id, &old.name, "root", "hi").unwrap();
    assert!(s.outside.run(&old, &chat.id, 0, "hi").await.unwrap_err().contains("full access"));
    assert!(s.tool(&token, "send_message", json!({ "familiar": "Root", "message": "hi" })).await.is_err());
}

#[tokio::test]
async fn answers_only_at_its_own_addresses_and_only_while_on() {
    let s = setup().await;
    let token = s.sign_in(Access::Read).await;
    let public = "studio.tail1234.ts.net:8443";
    let ping = r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;
    let to = |port: u16, host: String| { let (s, token) = (&s, &token); async move { s.send_to(port, &host, "POST", "/mcp", Some(token), ping, ping.len()).await.status } };
    let (here, out) = (s.outside.port, s.outside.public_port);
    assert_eq!((to(here, "evil.example".into()).await, to(here, public.into()).await, to(here, s.local()).await), (403, 403, 200));
    assert!(TcpStream::connect(("127.0.0.1", out)).await.is_err());
    assert!(s.tailscale.changes.lock().unwrap().is_empty(), "nothing goes public with the first switch");

    s.outside.switch(PUBLIC, true).unwrap();
    s.outside.refresh().await;
    assert_eq!(s.outside.status().unwrap().public_url.as_deref(), Some("https://studio.tail1234.ts.net:8443/mcp"));
    assert_eq!((to(out, "evil.example".into()).await, to(out, public.into()).await), (403, 200));
    // A request from the internet can't pass for a local one, nor the other way round.
    assert_eq!((to(out, s.local()).await, to(out, format!("127.0.0.1:{out}")).await, to(here, public.into()).await), (403, 403, 403));
    let resource = s.send_to(out, public, "GET", "/.well-known/oauth-protected-resource/mcp", None, "", 0).await.json();
    assert_eq!(resource["resource"], "https://studio.tail1234.ts.net:8443/mcp");

    // Off means off before Tailscale has done anything.
    s.outside.switch(PUBLIC, false).unwrap();
    assert_eq!((to(out, public.into()).await, to(out, s.local()).await, to(here, s.local()).await), (403, 403, 200));
    s.outside.refresh().await;
    assert!(TcpStream::connect(("127.0.0.1", out)).await.is_err());
    assert!(!s.outside.needs_refresh() && !s.tailscale.config.lock().unwrap()["TCP"].as_object().unwrap().contains_key("8443"));
    s.outside.switch(PUBLIC, true).unwrap();
    s.outside.refresh().await;
    s.outside.switch(ON, false).unwrap();
    assert_eq!((to(out, public.into()).await, s.outside.new_code(Access::Read).is_err()), (403, true));
    s.outside.refresh().await;
    assert!(TcpStream::connect(s.local()).await.is_err(), "the port is closed");
    assert!(!s.outside.flag(OPENED));
}

#[tokio::test]
async fn refuses_what_it_does_not_expect() {
    let s = setup().await;
    let token = s.sign_in(Access::Read).await;
    let mcp = |method: &'static str, body: &'static str| { let (s, token) = (&s, &token); async move { s.send(&s.local(), method, "/mcp", Some(token), body).await } };
    assert_eq!((mcp("GET", "").await.status, mcp("DELETE", "").await.status, mcp("POST", "[]").await.status, mcp("POST", "nope").await.status), (405, 405, 400, 400));
    assert_eq!(s.send(&s.local(), "GET", "/", None, "").await.status, 404);
    // A stranger can't make it read more than a form.
    for (path, token, length) in [("/oauth/register", None, FORM_LIMIT + 1), ("/mcp", Some("junk"), FORM_LIMIT + 1), ("/mcp", Some(token.as_str()), CALL_LIMIT + 1)] {
        assert_eq!(s.send_sized(&s.local(), "POST", path, token, "", length).await.status, 413, "{path}");
    }
}
