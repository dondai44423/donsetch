//! The mined request contract, through the encounter: a shell's first run
//! mines the request that assembled its content, the next fetch replays it as
//! plain HTTP, and an answer that breaks the contract falls back to the lane
//! and mines a fresh one.

use crate::envelope::Limits;
use crate::fetch::{Options, Worker};
use crate::testkit::{Reply, Server};
use crate::Class;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

const SHELL: &str = r#"<!doctype html><html><head><title>Fixture</title></head>
<body><div id="app"></div><script src="/app.js"></script></body></html>"#;

const SCRIPT: &str = r#"
fetch('/api/items').then(function (response) { return response.json(); }).then(function (data) {
  var root = document.getElementById('app');
  data.items.forEach(function (item) {
    var article = document.createElement('article');
    var link = document.createElement('a');
    link.setAttribute('href', item.url);
    link.textContent = item.title;
    article.appendChild(link);
    var body = document.createElement('p');
    body.textContent = item.body;
    article.appendChild(body);
    root.appendChild(article);
  });
});
"#;

fn items() -> String {
    r#"{"items":[
      {"title":"The first story a reader came for","url":"https://example.com/one","body":"A paragraph of real text that the page shows to a reader, long enough to count."},
      {"title":"The second story a reader came for","url":"https://example.com/two","body":"Another paragraph of real text in the list, long enough to count."},
      {"title":"The third story a reader came for","url":"https://example.com/three","body":"A third paragraph of real text in the list, long enough to count."}
    ]}"#
    .to_string()
}

fn options() -> Options {
    Options {
        capture_body: true,
        arrival: false,
        max_tries: 3,
        deadline: Duration::from_secs(8),
        contract: Some(crate::Contract::generic()),
        persist: true,
        identity: None,
        pace_ms: 0,
        engine: Limits::from_env(),
        content: Limits::content(),
        proxy: None,
        cache: false,
        revalidate: false,
        policy: Default::default(),
        // The fixture origin is loopback; the test explicitly opts in.
        allow_private: true,
    }
}

#[test]
fn a_shell_run_mines_a_contract_and_the_next_fetch_replays_it() {
    // The state path is process-global; nextest runs each test in its own
    // process, which this test depends on.
    let dir = std::env::temp_dir().join(format!("donsetch-replay-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::env::set_var("V5_STATE", dir.join("state.json"));

    let api_calls = Arc::new(AtomicUsize::new(0));
    let calls = Arc::clone(&api_calls);
    let server = Server::start(move |request| match request.path.as_str() {
        "/" => Reply::ok(SHELL),
        "/app.js" => Reply::Full {
            status: 200,
            headers: vec![("Content-Type".into(), "text/javascript".into())],
            body: SCRIPT.as_bytes().to_vec(),
        },
        "/api/items" => {
            let call = calls.fetch_add(1, Ordering::SeqCst) + 1;
            if call == 2 {
                // The contract's second call is a 403: the replay must drop the
                // contract, and the lane behind it must mine a fresh one.
                Reply::Full {
                    status: 403,
                    headers: vec![("Content-Type".into(), "text/plain".into())],
                    body: b"refused".to_vec(),
                }
            } else {
                Reply::Full {
                    status: 200,
                    headers: vec![("Content-Type".into(), "application/json".into())],
                    body: items().into_bytes(),
                }
            }
        }
        _ => Reply::Full {
            status: 404,
            headers: Vec::new(),
            body: b"not found".to_vec(),
        },
    });

    let mut worker = Worker::new(true);
    let url = server.url("/");
    let first = worker.fetch(&url, &options());
    assert_eq!(first.class, Class::Content, "{:?}", first.failures);
    assert_eq!(first.transport, "program", "{:?}", first.attempts);
    assert!(
        first
            .evidence
            .iter()
            .any(|line| line.contains("mined replay contract")),
        "{:?}",
        first.evidence
    );

    // The replay is 403: the lane takes over, the contract is replaced.
    let second = worker.fetch(&url, &options());
    assert_eq!(second.class, Class::Content, "{:?}", second.failures);
    assert_eq!(second.transport, "program", "{:?}", second.attempts);
    assert!(
        second
            .attempts
            .iter()
            .any(|attempt| attempt.transport == "replay" && attempt.status == 403),
        "{:?}",
        second.attempts
    );
    assert!(
        second
            .evidence
            .iter()
            .any(|line| line.contains("mined replay contract")),
        "{:?}",
        second.evidence
    );

    // The fresh contract answers: plain HTTP, the app's own request, no lane.
    let third = worker.fetch(&url, &options());
    assert_eq!(third.transport, "replay", "{:?}", third.attempts);
    assert!(third.items >= 3, "{}", third.body_text);
    assert!(third.failures.is_empty());
    assert!(
        third.sample[0].contains("first story"),
        "{:?}",
        third.sample
    );
    assert_eq!(
        third.body.as_deref(),
        Some(third.body_text.as_str()),
        "capture_body must populate Outcome.body on replay"
    );

    // A non-generic caller contract requires DOM verification and must not be
    // short-circuited by generic item replay.
    let mut strict = options();
    let mut custom = crate::Contract::generic();
    custom.text_contains = Some(vec!["nonexistent-sentinel-token".into()]);
    strict.contract = Some(custom);
    let fourth = worker.fetch(&url, &strict);
    assert_ne!(
        fourth.transport, "replay",
        "explicit caller contract must run through DOM verification, not replay"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn isolated_cookie_and_contract_proofs_reject_spa_shells_and_never_pollute_live_jar() {
    use crate::state::StoredCookie;
    use crate::testkit::{Reply, Server};
    use crate::Session;

    let items_json = r#"{"items":[
        {"title":"Ceramic Pour-Over Dripper","url":"https://shop.test/p/1","price":"$28"},
        {"title":"Stoneware Coffee Mug","url":"https://shop.test/p/2","price":"$18"},
        {"title":"Hand-Forged Kettle","url":"https://shop.test/p/3","price":"$64"}
    ]}"#;
    let shell_html = "<!doctype html><html><head><title>App</title></head>\
                      <body><div id=\"root\"></div><script src=\"/app.js\"></script></body></html>";
    let article_html = format!(
        "<!doctype html><html><head><title>Real Article</title></head><body><main><h1>Real Article</h1><p>{}</p></main></body></html>",
        "Substantial journalism sentence verifying cookie clearance worked properly. ".repeat(12)
    );
    let server = Server::start(move |req| match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/shell") => Reply::ok(shell_html),
        ("GET", "/article") => {
            let has_clear = req.header("cookie").is_some_and(|c| c.contains("clear=ok"));
            if has_clear {
                Reply::ok(article_html.as_str())
            } else {
                Reply::Full {
                    status: 403,
                    headers: vec![("content-type".into(), "text/html".into())],
                    body: b"<html><body>Access Denied</body></html>".to_vec(),
                }
            }
        }
        ("POST", "/graphql") => {
            let has_clear = req.header("cookie").is_some_and(|c| c.contains("clear=ok"));
            let has_slug = String::from_utf8_lossy(&req.body).contains("\"slug\":\"mugs\"");
            if has_clear && has_slug {
                Reply::Full {
                    status: 200,
                    headers: vec![("content-type".into(), "application/json".into())],
                    body: items_json.as_bytes().to_vec(),
                }
            } else {
                Reply::Full {
                    status: 403,
                    headers: vec![("content-type".into(), "application/json".into())],
                    body: b"{\"error\":\"forbidden\"}".to_vec(),
                }
            }
        }
        _ => Reply::Full {
            status: 404,
            headers: vec![],
            body: Vec::new(),
        },
    });

    let session = Session::new(false);
    let candidate = vec![StoredCookie {
        name: "clear".into(),
        value: "ok".into(),
        domain: None,
        path: Some("/".into()),
        expires_unix: None,
        secure: false,
        http_only: true,
    }];

    // 1. HTTP 200 SPA shell must FAIL cookie proof and leave live jar untouched.
    let shell_proof = session.prove_cookies(
        &server.url("/shell"),
        "127.0.0.1",
        "chrome-local",
        &candidate,
        true,
        Duration::from_secs(3),
    );
    assert!(
        !shell_proof.ok,
        "an unhydrated 200 SPA shell must never pass cookie proof"
    );
    assert!(
        session.cookie_names("127.0.0.1", "chrome-local").is_empty(),
        "isolated cookie proof must never pollute live session jar"
    );

    // 2. Real content with valid clearance cookie PASSES isolated proof, still without mutating live jar.
    let ok_proof = session.prove_cookies(
        &server.url("/article"),
        "127.0.0.1",
        "chrome-local",
        &candidate,
        true,
        Duration::from_secs(3),
    );
    assert!(ok_proof.ok, "valid clearance cookie should pass proof");
    assert!(
        session.cookie_names("127.0.0.1", "chrome-local").is_empty(),
        "live jar stays untouched until caller commits"
    );

    // 3. Cookie-gated POST GraphQL contract passes isolated prove_contract when candidate cookies are staged.
    let doc_url = server.url("/category/mugs");
    let rendered_html = "<html><body><ul>\
        <li><a href=\"https://shop.test/p/1\">Ceramic Pour-Over Dripper</a></li>\
        <li><a href=\"https://shop.test/p/2\">Stoneware Coffee Mug</a></li>\
        <li><a href=\"https://shop.test/p/3\">Hand-Forged Kettle</a></li>\
    </ul></body></html>";
    let contract = crate::mine::mine(
        rendered_html,
        &doc_url,
        "chrome-local",
        &[crate::engine::TranscriptEntry {
            method: "POST".into(),
            url: server.url("/graphql"),
            status: 200,
            bytes: items_json.len(),
            kind: "xhr".into(),
            body: Some(items_json.into()),
            request_headers: vec![("content-type".into(), "application/json".into())],
            request_body: Some(crate::base64(br#"{"query":"items","slug":"mugs"}"#)),
        }],
    )
    .expect("POST GraphQL contract mined");

    // Without candidate cookies, the cookie-gated GraphQL endpoint rejects.
    let without_cookies =
        session.prove_contract(&doc_url, &contract, &[], true, Duration::from_secs(3));
    assert!(!without_cookies.ok);

    // With candidate cookies staged on the isolated worker, proof succeeds AND reports sent_cookie=true.
    let with_cookies = session.prove_contract(
        &doc_url,
        &contract,
        &candidate,
        true,
        Duration::from_secs(3),
    );
    assert!(
        with_cookies.ok,
        "cookie-gated POST contract must pass proof"
    );
    assert!(with_cookies.sent_cookie);
    assert!(
        session.cookie_names("127.0.0.1", "chrome-local").is_empty(),
        "prove_contract must never pollute live jar"
    );
}
