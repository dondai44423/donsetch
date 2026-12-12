//! `web_fetch`'s `replay_contract`, end to end: the real binary over MCP stdio
//! and the CLI, against an app on loopback whose saved API requests are put in
//! the state file first. Checked on what the caller receives.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use crate::fetch_views::{Session, hermetic};

const MENU: &str = r#"{"items":[
  {"title":"Project history","slug":"/history"},
  {"title":"Workshop manual","slug":"/manual"},
  {"title":"Parts with drawings","slug":"/parts"}
]}"#;

/// A menu of common words only, which the content check refuses.
const LINKS: &str = r#"{"links":[{"title":"Home"},{"title":"Documentation"},{"title":"Contact"}]}"#;

const ENTRIES: &str = r#"{"entries":[
  {"title":"Sharpening the long plane","body":"Set the iron flat on the coarse stone and draw it back in slow, even strokes."},
  {"title":"Drying boards in the loft","body":"Stack the boards with thin strips between them so that air reaches every face."},
  {"title":"Mixing the winter glue","body":"Warm the pot in water, never over the flame, and stir until no grains remain."}
]}"#;

/// What a removed fragment is answered with, long enough to be replayed.
const GONE: &str = "<div><h1>Page not found</h1><p>The entry you are looking for was moved or removed. Use the list of all entries to find another one, or write to the members of the workshop.</p></div>";

/// A page that needs no script, with what `ENTRIES` holds as its content.
const NOTES: &str = r#"<html><head><title>Workshop notes</title></head><body><main>
<h1>Workshop notes</h1>
<section><h2>Sharpening the long plane</h2><p>Set the iron flat on the coarse stone and draw it back in slow, even strokes.</p></section>
<section><h2>Drying boards in the loft</h2><p>Stack the boards with thin strips between them so that air reaches every face.</p></section>
<section><h2>Mixing the winter glue</h2><p>Warm the pot in water, never over the flame, and stir until no grains remain.</p></section>
</main></body></html>"#;

/// The same content, filled in by a script from the API.
const APP: &str = r#"<html><head><title>Workshop app</title></head><body><main id="app"></main><script>
fetch('/api/entries.json').then(function (response) { return response.json(); }).then(function (data) {
  data.entries.forEach(function (entry) {
    var section = document.createElement('section');
    [['h2', entry.title], ['p', entry.body]].forEach(function (part) {
      var element = document.createElement(part[0]);
      element.textContent = part[1];
      section.appendChild(element);
    });
    document.getElementById('app').appendChild(section);
  });
});
</script></body></html>"#;

const NOTE: &str = "*[rebuilt from a saved API request; the page itself was not loaded. If this looks wrong or incomplete, read again with replay_contract=\"off\" to load the page]*";

/// `/app*` and `/login` are `APP`, `/members` redirects to `/login`, `/down`
/// fails, every other page is `NOTES`. Returns the
/// base URL, on `localhost`, and the paths asked for.
fn site() -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&seen);
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let log = Arc::clone(&log);
            std::thread::spawn(move || {
                let mut stream = stream;
                let mut buf = [0u8; 8192];
                let n = stream.read(&mut buf).unwrap_or(0);
                let head = String::from_utf8_lossy(&buf[..n]);
                let path = head.split_whitespace().nth(1).unwrap_or("/").to_string();
                // This list is different in every response.
                let visits = log.lock().unwrap().len();
                let visits = format!(
                    r#"{{"visits":[{{"title":"Evening number {visits} at the bench"}},{{"title":"Open doors in spring"}},{{"title":"Repairs in autumn"}}]}}"#
                );
                let (status, kind, body) = match path.as_str() {
                    "/api/menu.json" => ("200 OK", "application/json", MENU),
                    "/api/links.json" => ("200 OK", "application/json", LINKS),
                    "/api/visits.json" => ("200 OK", "application/json", visits.as_str()),
                    "/api/entries.json" => ("200 OK", "application/json", ENTRIES),
                    "/api/gone.html" => ("200 OK", "text/html", GONE),
                    "/down" => ("503 Service Unavailable", "text/html", "unavailable"),
                    "/members" => ("302 Found\r\nLocation: /login", "text/html", ""),
                    "/login" => ("200 OK", "text/html", APP),
                    path if path.starts_with("/app") => ("200 OK", "text/html", APP),
                    _ => ("200 OK", "text/html", NOTES),
                };
                log.lock().unwrap().push(path);
                let _ = stream.write_all(
                    format!(
                        "HTTP/1.1 {status}\r\nContent-Type: {kind}; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                    .as_bytes(),
                );
            });
        }
    });
    (format!("http://localhost:{port}"), seen)
}

/// A cache root whose state has one contract for each `(page, array)`: `items`
/// is the menu's request, `entries` that of the content, and any other name that
/// of `/api/<name>.json`.
fn state_with(tag: &str, base: &str, saved: &[(&str, &str)]) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("donsetch-replay-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("v5")).unwrap();
    let session = donsetch_fetch::Session::at(dir.join("v5").join("state.json"));
    for (page, array) in saved {
        let (file, details) = match *array {
            "items" => ("menu", vec![]),
            "entries" => ("entries", vec![vec!["body".to_string()]]),
            other => (other, vec![]),
        };
        session.learn_contract(donsetch_fetch::MinedContract {
            host: "localhost".into(),
            identity: "chrome-local".into(),
            shape: page.to_string(),
            method: "GET".into(),
            url: format!("{base}/api/{file}.json"),
            array_path: vec![array.to_string()],
            item_keys: vec!["title".into()],
            title_field: vec!["title".into()],
            detail_fields: details,
            min_items: 3,
            mined_unix: 1_700_000_000,
            ..Default::default()
        });
    }
    dir
}

fn cli(dir: &Path, args: &[&str]) -> (String, String) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_donsetch"));
    command.arg("fetch").args(args);
    hermetic(&mut command, dir);
    let out = command.output().expect("the CLI runs");
    (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn a_replay_is_marked_and_off_loads_the_page_and_drops_the_contract() {
    let (base, seen) = site();
    let dir = state_with("mcp", &base, &[("/notes", "items")]);
    let notes = format!("{base}/notes");
    let mut session = Session::open(&dir);

    let (meta, text) = session.fetch(json!({"url": notes}));
    assert_eq!(
        meta,
        json!({"ok": true, "url": notes, "content_ok": true, "content_kind": "Page",
            "read_status": "content", "transport": "replay", "replay_contract": "used",
            "changed": "new"}),
        "{meta}"
    );
    assert!(
        text.trim_start()
            .starts_with(&format!("{NOTE}\n\n# localhost\n{notes}\n\n")),
        "{text}"
    );
    assert!(text.contains("Parts with drawings"), "{text}");
    assert!(!text.contains("# replay"), "{text}");

    // The note is on every replay, and the same replay is not a change.
    let (meta, text) = session.fetch(json!({"url": notes, "replay_contract": "auto"}));
    assert_eq!(meta["transport"], "replay", "{meta}");
    assert_eq!(meta["changed"], "unchanged", "{meta}");
    assert!(text.trim_start().starts_with(NOTE), "{text}");
    assert_eq!(
        *seen.lock().unwrap(),
        ["/api/menu.json", "/api/menu.json"],
        "a replay is its one request"
    );

    let (meta, text) = session.fetch(json!({"url": notes, "replay_contract": "off"}));
    assert_eq!(meta["replay_contract"], "dropped", "{meta}");
    assert_eq!(meta["content_complete"], true, "{meta}");
    assert_eq!(meta.get("transport"), None, "{meta}");
    // A page and a replay are never compared.
    assert_eq!(meta["changed"], "new", "{meta}");
    assert!(
        text.trim_start()
            .starts_with(&format!("# Workshop notes\n{notes}")),
        "{text}"
    );
    assert!(text.contains("Drying boards in the loft"), "{text}");

    let (meta, text) = session.fetch(json!({"url": notes}));
    assert_eq!(meta["content_complete"], true, "{meta}");
    assert_eq!(meta["changed"], "unchanged", "{meta}");
    for field in ["transport", "replay_contract"] {
        assert_eq!(
            meta.get(field),
            None,
            "an ordinary answer is as it was: {meta}"
        );
    }
    assert!(!text.contains("rebuilt from"), "{text}");
    assert!(text.contains("Drying boards in the loft"), "{text}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn off_reports_every_other_outcome() {
    let (base, _) = site();
    let dir = state_with(
        "outcomes",
        &base,
        &[
            ("/notes", "entries"),
            ("/down", "items"),
            ("/members", "items"),
            ("/app/one", "items"),
        ],
    );
    let mut session = Session::open(&dir);
    let mut off = |path: &str| {
        session
            .fetch(json!({"url": format!("{base}{path}"), "replay_contract": "off"}))
            .0
    };
    // The request of the page's own content is dropped too: nothing is compared.
    assert_eq!(off("/notes")["replay_contract"], "dropped");
    assert_eq!(off("/plain")["replay_contract"], "none");
    // `/members` ends on a page that the engine reads but the product refuses.
    for path in ["/down", "/members"] {
        let failed = off(path);
        assert_eq!(failed["ok"], false, "{failed}");
        assert_eq!(failed["replay_contract"], "kept", "{failed}");
    }
    let app = off("/app/one");
    assert_eq!(app["ok"], true, "{app}");
    assert_eq!(app["replay_contract"], "saved", "{app}");
    assert_eq!(off("/app/two")["replay_contract"], "saved");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_batch_marks_only_the_members_that_were_replayed() {
    let (base, _) = site();
    let dir = state_with("batch", &base, &[("/notes", "items")]);
    let mut session = Session::open(&dir);
    let urls = [format!("{base}/notes"), format!("{base}/plain")];
    let (meta, text) = session.fetch(json!({"url": urls}));
    let rows = meta["results"].as_array().expect("rows");
    assert_eq!(rows[0]["transport"], "replay", "{meta}");
    assert_eq!(rows[0]["replay_contract"], "used", "{meta}");
    assert_eq!(rows[0].get("content_complete"), None, "{meta}");
    assert_eq!(rows[1].get("replay_contract"), None, "{meta}");
    assert_eq!(rows[1]["content_complete"], true, "{meta}");
    assert_eq!(text.matches("rebuilt from").count(), 1, "{text}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_term_missing_from_a_replay_is_unverified_and_the_history_keeps_the_replay() {
    let (base, _) = site();
    let dir = state_with("probe", &base, &[("/visits", "visits")]);
    let visits = format!("{base}/visits");
    let mut session = Session::open(&dir);

    let terms = ["glue", "Open doors in spring"];
    let (meta, text) = session.fetch(json!({"url": visits, "must_contain": terms}));
    assert_eq!(meta["transport"], "replay", "{meta}");
    assert_eq!(meta["must_contain"]["verdict"], "unverified", "{meta}");
    assert_eq!(meta["must_contain"]["found"], 1, "{meta}");
    assert!(text.contains("the page was not loaded"), "{text}");
    let (meta, _) = session.fetch(json!({"url": visits, "must_contain": "Open doors in spring"}));
    assert_eq!(meta["must_contain"]["verdict"], "match", "{meta}");

    // The probes stored the replayed text, so a later replay is compared with it.
    let (meta, text) = session.fetch(json!({"url": visits}));
    assert_eq!(meta["read_status"], "content", "{meta}");
    assert!(meta["changed_sections"].is_string(), "{meta}");
    assert!(
        text.contains("differs vs donsetch read") && text.contains("this read: replay"),
        "{text}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn words_missing_from_a_replay_are_not_reported_as_missing_from_the_page() {
    let (base, _) = site();
    let dir = state_with("words", &base, &[("/notes", "items")]);
    let notes = format!("{base}/notes");
    let mut session = Session::open(&dir);
    for view in ["focus", "must_contain"] {
        let (meta, text) = session.fetch(json!({"url": notes, view: "workshop zebra"}));
        assert_eq!(meta["transport"], "replay", "{meta}");
        assert!(
            text.contains("not in the replayed data: \"zebra\""),
            "{text}"
        );
        assert!(!text.contains("not on the page"), "{text}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_redirect_to_a_sign_in_page_keeps_its_own_next_action() {
    let (base, seen) = site();
    let dir = state_with("login", &base, &[("/login", "items")]);
    let (meta, _) = Session::open(&dir).fetch(json!({"url": format!("{base}/members")}));
    assert_eq!(meta["verdict"], "AuthWall", "{meta}");
    assert_eq!(meta["transport"], "replay", "{meta}");
    assert!(
        seen.lock()
            .unwrap()
            .iter()
            .any(|path| path == "/api/menu.json"),
        "{meta}"
    );
    let action = meta["next_action"].as_str().expect("next_action");
    assert!(action.contains("signed-in session"), "{action}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_replay_that_is_not_content_fails_with_the_way_to_load_the_page() {
    let (base, _) = site();
    let dir = state_with("failed", &base, &[("/notes", "links")]);
    let notes = format!("{base}/notes");
    let mut session = Session::open(&dir);

    let (meta, text) = session.fetch(json!({"url": notes}));
    assert_eq!(meta["ok"], false, "{meta}");
    assert_eq!(meta["transport"], "replay", "{meta}");
    assert_eq!(meta["replay_contract"], "used", "{meta}");
    let action = meta["next_action"].as_str().expect("next_action");
    assert!(action.contains("replay_contract=\"off\""), "{action}");
    assert!(
        text.trim_end()
            .ends_with(&format!("\n\nNext action: {action}")),
        "{text}"
    );
    assert_eq!(text.matches("Next action:").count(), 1, "{text}");

    // In a batch the failed replay has the same fields, another failure neither.
    let (meta, _) = session.fetch(json!({"url": [notes, format!("{base}/down")]}));
    let [failed, down] = [&meta["results"][0], &meta["results"][1]];
    assert_eq!(failed["ok"], false, "{meta}");
    assert_eq!(failed["transport"], "replay", "{meta}");
    assert_eq!(failed["replay_contract"], "used", "{meta}");
    assert_eq!(down["ok"], false, "{meta}");
    for field in ["transport", "replay_contract"] {
        assert_eq!(down.get(field), None, "{meta}");
    }

    let (_, err) = cli(&dir, &[&notes]);
    assert!(err.contains("--replay-contract off"), "{err}");

    // Following the action gives the page.
    let (meta, _) = session.fetch(json!({"url": notes, "replay_contract": "off"}));
    assert_eq!(meta["ok"], true, "{meta}");
    assert_eq!(meta["replay_contract"], "dropped", "{meta}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_replay_is_judged_by_its_data_and_not_by_the_title_put_over_it() {
    let (base, _) = site();
    let dir = state_with("titles", &base, &[("/gone", "items"), ("/notes", "items")]);
    let store = donsetch_fetch::Session::at(dir.join("v5").join("state.json"));
    let saved = store.state().origins["localhost"].contracts.clone();
    let of = |shape: &str| {
        let found = saved.iter().find(|contract| contract.shape == shape);
        (**found.expect("saved by state_with")).clone()
    };
    store.learn_contract(donsetch_fetch::MinedContract {
        page_title: Some("Login | Workshop".into()),
        ..of("/notes")
    });
    store.learn_contract(donsetch_fetch::MinedContract {
        kind: donsetch_fetch::mine::BlueprintKind::HtmlFragment,
        url: format!("{base}/api/gone.html"),
        ..of("/gone")
    });
    let mut session = Session::open(&dir);

    let (meta, text) = session.fetch(json!({"url": format!("{base}/notes"), "since_last": true}));
    assert_eq!(meta["ok"], true, "{meta}");
    assert_eq!(meta["transport"], "replay", "{meta}");
    assert!(text.contains("\n\n# Login | Workshop\n"), "{text}");
    assert!(text.contains("no earlier replay of this URL"), "{text}");

    // The first verdict check refuses this one, before its text is extracted.
    let (meta, _) = session.fetch(json!({"url": format!("{base}/gone")}));
    assert_eq!(meta["verdict"], "SoftNotFound", "{meta}");
    assert_eq!(meta["transport"], "replay", "{meta}");
    assert_eq!(meta["replay_contract"], "used", "{meta}");
    let action = meta["next_action"].as_str().expect("next_action");
    assert!(action.contains("replay_contract=\"off\""), "{action}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_cli_names_the_replay_and_takes_the_flag() {
    let (base, _) = site();
    let dir = state_with("cli", &base, &[("/notes", "items")]);
    let notes = format!("{base}/notes");

    let (out, err) = cli(&dir, &[&notes]);
    let note = NOTE.replace("replay_contract=\"off\"", "--replay-contract off");
    assert!(
        out.starts_with(&format!("{note}\n\n# localhost\n{notes}\n\n")),
        "{out}"
    );
    assert!(err.contains("fetch: replay · ContentOk"), "{err}");

    let (out, _) = cli(&dir, &[&notes, "--json"]);
    let envelope: Value = serde_json::from_str(&out).expect("json");
    assert_eq!(envelope["meta"]["replay_contract"], "used", "{envelope}");

    let (out, err) = cli(&dir, &[&notes, "--replay-contract", "off"]);
    assert!(out.starts_with("# Workshop notes\n"), "{out}");
    assert!(
        err.contains("fetch: local · ContentOk · replay contract: dropped"),
        "{err}"
    );

    let (out, err) = cli(&dir, &[&notes]);
    assert!(out.contains("Drying boards in the loft"), "{out}");
    assert!(
        err.trim_end().ends_with("fetch: local · ContentOk"),
        "{err}"
    );

    let (_, err) = cli(&dir, &[&notes, "--replay-contract", "skip"]);
    assert!(
        err.contains("auto"),
        "an unknown value names the valid ones: {err}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
