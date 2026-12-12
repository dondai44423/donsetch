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

#[test]
fn issue_498_content_lane_ignores_photo_gallery_and_stale_gallery_contract_auto_heals() {
    let dir = std::env::temp_dir().join(format!("donsetch-498-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::env::set_var("V5_STATE", dir.join("state.json"));

    let gallery_hits = Arc::new(AtomicUsize::new(0));
    let gh = Arc::clone(&gallery_hits);

    let shell = r#"<!doctype html><html><head><title>Upper Pines Campground Guide</title></head>
<body><main id="app"></main><script src="/app.js"></script></body></html>"#;
    let app_js = r#"
var root = document.getElementById('app');
var h1 = document.createElement('h1');
h1.textContent = 'Upper Pines Campground Guide';
root.appendChild(h1);
for (var i = 0; i < 6; i++) {
  var p = document.createElement('p');
  p.textContent = 'Upper Pines Campground sits at 4,000 feet in Yosemite Valley with 238 reservable sites, food lockers, flush restrooms, and free valley shuttle service. Section ' + i + '.';
  root.appendChild(p);
}
fetch('/ngetty/v3/search/images/creative?phrase=waterfall').then(function (r) { return r.json(); });
"#;
    let getty_json = r#"{"images":[
        {"id":"1","title":"Dramatic sky aerial drone view of Aldeyjarfoss waterfall","display_sizes":[{"uri":"https://cdn.example/1.jpg"}],"referral_destinations":[{"uri":"https://cdn.example/r1"}]},
        {"id":"2","title":"Beautiful Nauyaca Falls waterfall in Costa Rica forest","display_sizes":[{"uri":"https://cdn.example/2.jpg"}],"referral_destinations":[{"uri":"https://cdn.example/r2"}]},
        {"id":"3","title":"Lakshapana Waterfall in Sri Lanka with misty rocks","display_sizes":[{"uri":"https://cdn.example/3.jpg"}],"referral_destinations":[{"uri":"https://cdn.example/r3"}]}
    ]}"#;

    let server = Server::start(move |req| match req.path.as_str() {
        "/s/photos/waterfall" => Reply::ok(shell),
        "/app.js" => Reply::Full {
            status: 200,
            headers: vec![("Content-Type".into(), "text/javascript".into())],
            body: app_js.as_bytes().to_vec(),
        },
        p if p.starts_with("/ngetty/") => {
            gh.fetch_add(1, Ordering::SeqCst);
            Reply::Full {
                status: 200,
                headers: vec![("Content-Type".into(), "application/json".into())],
                body: getty_json.as_bytes().to_vec(),
            }
        }
        _ => Reply::Full {
            status: 404,
            headers: Vec::new(),
            body: b"not found".to_vec(),
        },
    });

    let mut worker = Worker::new(true);
    let url = server.url("/s/photos/waterfall");

    // Read 1: V8 renders the real campground guide; background Getty strip must
    // neither be fused into Read 1 nor mined as a replay contract.
    let first = worker.fetch(&url, &options());
    assert_eq!(first.class, Class::Content, "{:?}", first.failures);
    assert_eq!(first.transport, "program");
    let first_html = first.body.as_deref().unwrap_or("");
    assert!(
        first_html.contains("Upper Pines Campground sits at 4,000 feet"),
        "Read 1 should keep real rendered page, got: {first_html}"
    );
    assert!(
        !first_html.contains("Aldeyjarfoss"),
        "Read 1 must not be polluted with background Getty captions"
    );
    assert!(
        !first
            .evidence
            .iter()
            .any(|e| e.contains("mined replay contract")),
        "background photo gallery must not be mined: {:?}",
        first.evidence
    );

    // Read 2: MUST return the real page again, NEVER `# replay 127.0.0.1`.
    let second = worker.fetch(&url, &options());
    assert_eq!(second.class, Class::Content);
    assert_ne!(
        second.transport, "replay",
        "Read 2 must not replay a background photo gallery"
    );
    assert!(second
        .body
        .as_deref()
        .unwrap_or("")
        .contains("Upper Pines Campground sits at 4,000 feet"));

    // Simulate upgrading from v5.7.3-5.7.6 with a poisoned gallery contract
    // already stored on disk: replay_contract must auto-drop it with ZERO
    // network calls to the gallery endpoint.
    let host = url::Url::parse(&url)
        .unwrap()
        .host_str()
        .unwrap()
        .to_string();
    let poisoned = crate::mine::MinedContract {
        kind: crate::mine::BlueprintKind::Collection,
        host: host.clone(),
        identity: "chrome-local".into(),
        shape: "/s/photos/*".into(),
        method: "GET".into(),
        url: server.url("/ngetty/v3/search/images/creative?phrase={{0}}"),
        array_path: vec!["images".into()],
        item_keys: vec![
            "display_sizes".into(),
            "id".into(),
            "referral_destinations".into(),
            "title".into(),
        ],
        title_field: vec!["title".into()],
        detail_fields: Vec::new(),
        url_field: None,
        min_items: 3,
        ..Default::default()
    };
    let hits_before_heal = gallery_hits.load(Ordering::SeqCst);
    let session = crate::Session::new(true);
    session.learn_contract(poisoned);
    let mut healed_worker = Worker::new(true);
    let healed = healed_worker.fetch(&url, &options());
    assert_eq!(healed.class, Class::Content);
    assert_ne!(
        healed.transport, "replay",
        "stale poisoned gallery contract must auto-heal instead of serving replay"
    );
    assert!(healed
        .body
        .as_deref()
        .unwrap_or("")
        .contains("Upper Pines Campground sits at 4,000 feet"));
    // Gallery was only hit by the V8 page itself during the healed fetch (1 hit),
    // never by replay_contract before the page load (which would be 2 hits).
    assert_eq!(
        gallery_hits.load(Ordering::SeqCst),
        hits_before_heal + 1,
        "stale gallery contract must drop before sending a replay HTTP request"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// An app page with a menu and a content area, each filled from its own
/// request. When the content request fails the page says so at some length:
/// long enough to pass the content floor with nothing a reader came for.
const MENU_SHELL: &str = r#"<!doctype html><html><head><title>Fixture</title></head>
<body><div id="app"><nav id="menu"></nav><div id="content"></div></div><script src="/app.js"></script></body></html>"#;

const MENU_SCRIPT: &str = r#"
function add(parent, tag, text) {
  var element = document.createElement(tag);
  element.textContent = text;
  parent.appendChild(element);
  return element;
}
fetch('/api/menu.json').then(function (response) { return response.json(); }).then(function (data) {
  var menu = document.getElementById('menu');
  data.items.forEach(function (item) { add(menu, 'a', item.title).setAttribute('href', item.slug); });
});
fetch('/api/entries.json').then(function (response) {
  if (!response.ok) { throw new Error('status ' + response.status); }
  return response.json();
}).then(function (data) {
  var root = document.getElementById('content');
  data.entries.forEach(function (entry) {
    var section = add(root, 'section', '');
    add(section, 'h2', entry.title);
    add(section, 'p', entry.body);
  });
}).catch(function () {
  add(document.getElementById('content'), 'p',
    'The entries could not be shown because the service behind this page did not answer in time. ' +
    'The people who look after it have been told about the problem. Reload the page in a few minutes, ' +
    'and if the entries are still missing after that, write to the address printed on your card.');
});
"#;

/// Four menu entries, the first of which is the page itself.
const SHORT_MENU: &str = r#"{"items":[
  {"title":"Project history","slug":"/"},
  {"title":"User manual","slug":"/manual"},
  {"title":"Parts list","slug":"/parts"},
  {"title":"Workshop rules","slug":"/rules"}
]}"#;

/// Eight menu entries with no link to the page itself: only their place in the
/// page's navigation tells them apart.
const LONG_MENU: &str = r#"{"items":[
  {"title":"History of the project and its founders","slug":"/history"},
  {"title":"User manual for the current model","slug":"/manual"},
  {"title":"Parts list with numbers and drawings","slug":"/parts"},
  {"title":"Workshop rules for new participants","slug":"/rules"},
  {"title":"Calendar of open evenings this season","slug":"/calendar"},
  {"title":"Directions to the workshop building","slug":"/directions"},
  {"title":"Questions that visitors often ask us","slug":"/questions"},
  {"title":"Minutes of the yearly general meeting","slug":"/minutes"}
]}"#;

const ENTRIES: &str = r#"{"entries":[
  {"title":"Sharpening the long plane","body":"Set the iron flat on the coarse stone and draw it back in slow, even strokes."},
  {"title":"Drying boards in the loft","body":"Stack the boards with thin strips between them so that air reaches every face."},
  {"title":"Mixing the winter glue","body":"Warm the pot in water, never over the flame, and stir until no grains remain."},
  {"title":"Mending the cracked bench","body":"Cut a butterfly key from harder wood and let it in across the line of the crack."},
  {"title":"Hanging the new door","body":"Plane the hinge side first, then offer the door up with two wedges under it."}
]}"#;

/// `MENU_SHELL` served with `menu`, and with its entries while `working`. The
/// URL names the host `localhost`.
fn menu_site(menu: &'static str, working: bool) -> (Server, String) {
    let json = |status: u16, body: &str| Reply::Full {
        status,
        headers: vec![("Content-Type".into(), "application/json".into())],
        body: body.as_bytes().to_vec(),
    };
    let server = Server::start(move |request| match request.path.as_str() {
        "/" => Reply::ok(MENU_SHELL),
        "/app.js" => Reply::Full {
            status: 200,
            headers: vec![("Content-Type".into(), "text/javascript".into())],
            body: MENU_SCRIPT.as_bytes().to_vec(),
        },
        "/api/menu.json" => json(200, menu),
        "/api/entries.json" if working => json(200, ENTRIES),
        "/api/entries.json" => json(503, "{}"),
        _ => Reply::Full {
            status: 404,
            headers: Vec::new(),
            body: b"not found".to_vec(),
        },
    });
    let url = server.url("/").replace("127.0.0.1", "localhost");
    (server, url)
}

/// A state file of this test's own. The path is process-global; nextest runs
/// each test in its own process, which these tests depend on.
fn own_state(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("donsetch-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::env::set_var("V5_STATE", dir.join("state.json"));
    dir
}

fn mined(outcome: &crate::fetch::Outcome) -> bool {
    outcome
        .evidence
        .iter()
        .any(|line| line.contains("mined replay contract"))
}

/// The document a caller reads; empty when there is none.
fn page(outcome: &crate::fetch::Outcome) -> &str {
    outcome.body.as_deref().unwrap_or_default()
}

#[test]
fn a_menu_beside_failed_content_is_not_mined() {
    let dir = own_state("menu-failed");
    let (_server, url) = menu_site(SHORT_MENU, false);
    let mut worker = Worker::new(true);
    let first = worker.fetch(&url, &options());
    assert_eq!(first.transport, "program", "{:?}", first.attempts);
    assert!(
        page(&first).contains("could not be shown"),
        "{}",
        page(&first)
    );
    assert!(!mined(&first), "{:?}", first.evidence);
    let second = worker.fetch(&url, &options());
    assert_ne!(second.transport, "replay", "{}", page(&second));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_saved_menu_contract_is_dropped_and_the_same_call_reads_the_page() {
    let dir = own_state("menu-saved");
    let (_server, url) = menu_site(SHORT_MENU, true);
    // What an earlier version mined from this page while its content failed.
    crate::Session::new(true).learn_contract(crate::mine::MinedContract {
        host: "localhost".into(),
        identity: "chrome-local".into(),
        shape: "/".into(),
        method: "GET".into(),
        url: "{{doc}}api/menu.json".into(),
        array_path: vec!["items".into()],
        item_keys: vec!["slug".into(), "title".into()],
        title_field: vec!["title".into()],
        min_items: 3,
        ..Default::default()
    });
    let mut worker = Worker::new(true);
    let first = worker.fetch(&url, &options());
    assert_eq!(first.transport, "program", "{}", page(&first));
    assert!(
        page(&first).contains("Drying boards in the loft"),
        "{}",
        page(&first)
    );
    // The replay was sent and answered, and refused for what it answered.
    assert!(
        first.attempts.iter().any(|attempt| {
            attempt.transport == "replay"
                && attempt.status == 200
                && attempt
                    .note
                    .as_deref()
                    .is_some_and(|note| note.contains("navigation"))
        }),
        "{:?}",
        first.attempts
    );
    // The page's own content took the menu's place.
    let second = worker.fetch(&url, &options());
    assert!(
        page(&second).contains("Drying boards in the loft"),
        "{}",
        page(&second)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_long_menu_beside_failed_content_is_not_mined() {
    let dir = own_state("menu-long");
    let (_server, url) = menu_site(LONG_MENU, false);
    let mut worker = Worker::new(true);
    let first = worker.fetch(&url, &options());
    assert_eq!(first.transport, "program", "{:?}", first.attempts);
    assert!(first.text_chars >= 400, "{}", first.text_chars);
    assert!(!mined(&first), "{:?}", first.evidence);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn working_content_beside_a_menu_is_mined_and_replayed() {
    let dir = own_state("menu-working");
    let (_server, url) = menu_site(SHORT_MENU, true);
    let mut worker = Worker::new(true);
    let first = worker.fetch(&url, &options());
    assert_eq!(first.transport, "program", "{:?}", first.attempts);
    assert!(mined(&first), "{:?}", first.evidence);
    let second = worker.fetch(&url, &options());
    assert_eq!(second.transport, "replay", "{:?}", second.attempts);
    assert_eq!(second.items, 5);
    assert!(
        page(&second).contains("Drying boards in the loft"),
        "{}",
        page(&second)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// An app page whose menu is built from plain `div`s and comes from its own
/// request, while the text of the page is in its script. Neither the page's
/// markup nor the menu's response marks it as a menu.
const DIV_MENU_SCRIPT: &str = r#"
function add(parent, tag, text) {
  var element = document.createElement(tag);
  element.textContent = text;
  parent.appendChild(element);
  return element;
}
var app = document.getElementById('app');
var menu = add(app, 'div', '');
var content = add(app, 'div', '');
for (var i = 1; i <= 12; i++) {
  add(content, 'p', 'Paragraph ' + i + ' tells how the old workshop was moved across the river one winter, ' +
    'with every bench, vise and drawer carried over the ice on two sledges by the members themselves.');
}
fetch('/api/menu.json').then(function (response) { return response.json(); }).then(function (data) {
  data.items.forEach(function (item) { add(menu, 'div', item.title); });
});
"#;

const MENU_WITHOUT_THE_PAGE: &str = r#"{"items":[
  {"title":"Project history","slug":"/history"},
  {"title":"User manual","slug":"/manual"},
  {"title":"Parts list","slug":"/parts"},
  {"title":"Workshop rules","slug":"/rules"}
]}"#;

/// The app of `DIV_MENU_SCRIPT` at `/`, `/old`, which redirects to it, and
/// `/down`, which fails. The URL names the host `localhost`.
fn div_menu_site() -> (Server, String) {
    let full = |status: u16, kind: &str, body: &str| Reply::Full {
        status,
        headers: vec![("Content-Type".into(), kind.into())],
        body: body.as_bytes().to_vec(),
    };
    let server = Server::start(move |request| match request.path.as_str() {
        "/" => Reply::ok(SHELL),
        "/old" => Reply::Redirect("/".into()),
        "/app.js" => full(200, "text/javascript", DIV_MENU_SCRIPT),
        "/api/menu.json" => full(200, "application/json", MENU_WITHOUT_THE_PAGE),
        _ => full(503, "text/html", "<html><body>unavailable</body></html>"),
    });
    let url = server.url("/").replace("127.0.0.1", "localhost");
    (server, url)
}

/// A contract for the menu's request, saved for the page at `shape`.
fn saved_menu(base: &str, shape: &str) -> crate::MinedContract {
    crate::MinedContract {
        host: "localhost".into(),
        identity: "chrome-local".into(),
        shape: shape.into(),
        method: "GET".into(),
        url: format!("{base}api/menu.json"),
        array_path: vec!["items".into()],
        item_keys: vec!["title".into()],
        title_field: vec!["title".into()],
        min_items: 3,
        // In the same second as the read that follows it.
        mined_unix: crate::state::now_unix(),
        ..Default::default()
    }
}

/// One read, and with `off` what became of the saved contracts: the page counts
/// as loaded when the engine classified it as content.
fn read(session: &crate::Session, url: &str, off: bool) -> (crate::Outcome, &'static str) {
    let before = session.state();
    let outcome = session.fetch(&crate::Request {
        pace: Duration::ZERO,
        cache: false,
        allow_private: true,
        deadline: Duration::from_secs(8),
        replay_off: off,
        // The identity of `saved_menu`, on every platform.
        identity: Some("chrome-local".into()),
        ..crate::Request::new(url)
    });
    let settled = if off {
        let loaded = outcome.class == Class::Content;
        session.settle_replay_off(&before, url, &outcome.final_url, loaded)
    } else {
        ""
    };
    (outcome, settled)
}

fn route(session: &crate::Session) -> Option<String> {
    session.state().origins["localhost"].route.clone()
}

#[test]
fn off_drops_a_saved_menu_that_auto_keeps_replaying() {
    let (server, url) = div_menu_site();
    let dir = own_state("off-drops");
    let file = dir.join("state.json");
    crate::Session::at(&file).learn_contract(saved_menu(&url, "/"));
    crate::Session::at(&file).learn_contract(saved_menu(&url, "/other"));
    // A contract without a title is written as every earlier version wrote it.
    let raw = std::fs::read_to_string(&file).unwrap();
    assert!(!raw.contains("page_title"), "{raw}");

    let session = crate::Session::at(&file);
    for _ in 0..2 {
        let (replayed, _) = read(&session, &url, false);
        assert_eq!(replayed.transport, "replay", "{:?}", replayed.attempts);
        assert!(page(&replayed).contains("User manual"));
        assert!(page(&replayed).contains(">localhost</h1>"));
    }
    assert_eq!(
        server.hit_count(),
        2,
        "one request each: {:?}",
        server.hits()
    );

    let (outcome, settled) = read(&session, &url, true);
    assert_eq!(outcome.transport, "program", "{:?}", outcome.attempts);
    assert!(page(&outcome).contains("Paragraph 12"));
    assert_eq!(settled, "dropped");
    assert_eq!(route(&session), None);
    let left = &crate::Session::at(&file).state().origins["localhost"].contracts;
    let left: Vec<&str> = left.iter().map(|held| held.shape.as_str()).collect();
    assert_eq!(left, ["/other"], "the contract of another URL stays");

    let (next, _) = read(&session, &url, false);
    assert_eq!(next.transport, "program", "{:?}", next.attempts);
    assert!(page(&next).contains("Paragraph 12"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn off_drops_the_contracts_of_both_addresses_of_a_redirect() {
    let (_server, url) = div_menu_site();
    let session = crate::Session::new(false);
    session.learn_contract(saved_menu(&url, "/"));
    session.learn_contract(saved_menu(&url, "/old"));
    let (outcome, settled) = read(&session, &format!("{url}old"), true);
    assert_eq!(outcome.final_url, url);
    assert_eq!(settled, "dropped");
    assert_eq!(session.contract_count_for_host("localhost"), 0);
}

#[test]
fn off_leaves_contract_and_route_alone_when_the_page_is_not_read() {
    let (_server, url) = div_menu_site();
    let down = format!("{url}down");
    let session = crate::Session::new(false);
    session.learn_contract(saved_menu(&url, "/down"));
    let (outcome, settled) = read(&session, &down, true);
    assert_ne!(outcome.class, Class::Content);
    assert_eq!(settled, "kept");
    assert_eq!(route(&session).as_deref(), Some("replay"));
    assert_eq!(read(&session, &down, false).0.transport, "replay");

    // The engine's verdict is not the last one: a page that it passed can still
    // be refused by the caller, so the read alone does not clear the route.
    session.learn_contract(saved_menu(&url, "/"));
    let before = session.state();
    assert_eq!(
        session
            .fetch(&crate::Request {
                pace: Duration::ZERO,
                allow_private: true,
                replay_off: true,
                ..crate::Request::new(&url)
            })
            .class,
        Class::Content
    );
    assert_eq!(
        session.settle_replay_off(&before, &url, &url, false),
        "kept"
    );
    assert_eq!(route(&session).as_deref(), Some("replay"));
}

#[test]
fn off_keeps_the_contract_that_the_read_saved_and_its_replay_has_the_page_title() {
    let (_server, url) = menu_site(SHORT_MENU, true);
    let session = crate::Session::new(false);
    // The new contract takes the place of the first; the second was saved by
    // another client and is removed.
    for identity in ["chrome-local", "firefox"] {
        session.learn_contract(crate::MinedContract {
            identity: identity.into(),
            mined_unix: 1,
            ..saved_menu(&url, "/")
        });
    }
    let (outcome, settled) = read(&session, &url, true);
    assert!(mined(&outcome), "{:?}", outcome.evidence);
    assert_eq!(settled, "saved");
    let held = session.state().origins["localhost"].contracts.clone();
    assert_eq!(held.len(), 1);
    assert_eq!(held[0].identity, "chrome-local", "the identity that mines");

    let (next, _) = read(&session, &url, false);
    assert_eq!(next.transport, "replay", "{:?}", next.attempts);
    assert!(page(&next).contains("Drying boards in the loft"));
    assert!(page(&next).contains(">Fixture</h1>"), "{}", page(&next));
}
