//! The content lane against local pages and a local server, fully offline.
//!
//! Every test gives the engine a page the engine did not write and asserts what
//! came back: the document the page's own program assembled, the wire tap of
//! the requests it made, and the honest stop reason when it assembles nothing.

use crate::engine::{content_within_via_policy, Content, MintError};
use crate::envelope::Limits;
use crate::identity::{self, Identity};
use crate::testkit::{Reply, Server};
use std::time::Duration;

fn chrome() -> &'static Identity {
    identity::lookup("chrome").expect("chrome identity")
}

fn lane_limits(wall_ms: u64) -> Limits {
    Limits {
        wall: Duration::from_millis(wall_ms),
        ..Limits::content()
    }
}

/// One content run against a local server, serialised with the engine tests so
/// a timing assertion is the run's own.
fn render_with(
    limits: &Limits,
    server: &Server,
    html: &str,
    target: usize,
) -> Result<Content, MintError> {
    let _turn = crate::engine_tests::serial();
    let url = format!("http://{}/", server.addr);
    content_within_via_policy(limits, &url, html, chrome(), None, None, target, true)
}

fn render(server: &Server, html: &str, target: usize) -> Result<Content, MintError> {
    render_with(&lane_limits(5_000), server, html, target)
}

/// A page whose visible text is long enough to pass a 200-character contract.
fn filler() -> String {
    "The page's own program assembled this text after the document arrived. ".repeat(4)
}

#[test]
fn a_shell_app_renders_its_own_data() {
    let server = Server::start(|request| match request.path.as_str() {
        "/app.js" => Reply::ok(
            r#"(function () {
  var root = document.getElementById("root");
  var list = document.createElement("ul");
  root.appendChild(list);
  fetch("/api/items").then(function (response) { return response.json(); }).then(function (items) {
    items.forEach(function (item) {
      var li = document.createElement("li");
      li.textContent = item.name;
      li.className = "item";
      list.appendChild(li);
    });
  });
})();"#,
        ),
        "/api/items" => {
            Reply::ok(r#"[{"name":"Alpha Widget"},{"name":"Beta Widget"},{"name":"Gamma Widget"}]"#)
        }
        _ => Reply::ok("shell"),
    });
    let html = r#"<html><head><script src="/app.js"></script></head><body><div id="root"></div></body></html>"#;
    let content = render(&server, html, 30).expect("the content run should finish");
    assert_eq!(content.stop, "content", "logs: {:?}", content.logs);
    assert!(
        content.document.contains("Alpha Widget"),
        "the document should carry the app's own items: {}",
        content.document
    );
    assert!(content.document.contains("class=\"item\""));
    let api = content
        .transcript
        .iter()
        .find(|entry| entry.url.ends_with("/api/items"))
        .expect("the app's own API call should be on the tap");
    assert_eq!(api.status, 200);
    assert!(
        api.body
            .as_deref()
            .unwrap_or_default()
            .contains("Beta Widget"),
        "the JSON body should be kept for mining"
    );
    assert!(content.text_chars >= 30);
}

#[test]
fn scripts_run_in_document_order() {
    let server = Server::start(|request| {
        match request.path.as_str() {
        "/one.js" => Reply::ok("window.__order = (window.__order || []).concat('one');"),
        "/two.js" => Reply::ok(
            "window.__order = (window.__order || []).concat('two'); document.body.textContent = window.__order.join(' ');",
        ),
        _ => Reply::ok("ok"),
    }
    });
    let html = r#"<html><head><script src="/one.js"></script><script>window.__order = (window.__order || []).concat('inline');</script></head><body><script src="/two.js"></script></body></html>"#;
    let content = render(&server, html, 3).expect("content run");
    assert_eq!(content.stop, "content", "logs: {:?}", content.logs);
    assert!(
        content.document.contains("one inline two"),
        "scripts must execute in document order: {}",
        content.document
    );
}

#[test]
fn inner_html_parses_and_selectors_match() {
    let server = Server::start(|request| match request.path.as_str() {
        "/dom.js" => Reply::ok(
            r#"(function () {
  var root = document.getElementById("root");
  root.innerHTML = '<div class="panel"><span data-kind="x">Hello</span><span class="skip">Bye</span></div>';
  var span = document.querySelector('.panel span[data-kind="x"]');
  span.textContent = span.textContent + " " + span.dataset.kind;
  var all = document.querySelectorAll("div.panel > span");
  document.body.setAttribute("data-count", String(all.length));
  document.body.appendChild(document.createTextNode(" " + document.body.getAttribute("data-count")));
})();"#,
        ),
        _ => Reply::ok("ok"),
    });
    let html = r#"<html><head><script src="/dom.js"></script></head><body><div id="root"></div></body></html>"#;
    let content = render(&server, html, 3).expect("content run");
    assert_eq!(content.stop, "content", "logs: {:?}", content.logs);
    assert!(
        content.document.contains("Hello x"),
        "innerHTML content must be live and selectable: {}",
        content.document
    );
    assert!(
        content.document.contains("data-count=\"2\""),
        "the child combinator must match both spans: {}",
        content.document
    );
}

#[test]
fn a_quiet_page_stops_as_quiescent() {
    let server = Server::start(|_| Reply::ok("ok"));
    let html = r#"<html><head><script>window.__loaded = true;</script></head><body><div id="root"></div></body></html>"#;
    let content = render(&server, html, 200).expect("content run");
    assert_eq!(content.stop, "quiescent", "logs: {:?}", content.logs);
    assert!(content.text_chars < 200);
}

#[test]
fn the_wall_clock_bounds_a_spinning_program() {
    let server = Server::start(|_| Reply::ok("ok"));
    let html = r#"<html><head><script>while (true) {}</script></head><body></body></html>"#;
    let limits = lane_limits(800);
    let outcome = render_with(&limits, &server, html, 200);
    assert!(
        matches!(outcome, Err(MintError::WallClock { .. })),
        "a spinning program must be terminated: {outcome:?}"
    );
}

#[test]
fn lazy_loaders_load_when_observed() {
    let server = Server::start(|request| match request.path.as_str() {
        "/lazy.js" => Reply::ok(
            r#"(function () {
  var sentinel = document.getElementById("sentinel");
  var observer = new IntersectionObserver(function (entries) {
    if (!entries[0].isIntersecting) return;
    var article = document.createElement("article");
    article.textContent = "Lazy loaded article body appeared.";
    document.getElementById("root").appendChild(article);
    observer.disconnect();
  });
  observer.observe(sentinel);
})();"#,
        ),
        _ => Reply::ok("ok"),
    });
    let html = r#"<html><head><script src="/lazy.js"></script></head><body><div id="root"><div id="sentinel"></div></div></body></html>"#;
    let content = render(&server, html, 20).expect("content run");
    assert_eq!(content.stop, "content", "logs: {:?}", content.logs);
    assert!(content
        .document
        .contains("Lazy loaded article body appeared."));
}

#[test]
fn media_queries_answer_from_the_identity_viewport() {
    let server = Server::start(|request| match request.path.as_str() {
        "/media.js" => Reply::ok(
            r#"document.body.textContent = matchMedia("(min-width: 768px)").matches ? "desktop layout" : "mobile layout";"#,
        ),
        _ => Reply::ok("ok"),
    });
    let html = r#"<html><head><script src="/media.js"></script></head><body></body></html>"#;
    let content = render(&server, html, 3).expect("content run");
    assert_eq!(content.stop, "content", "logs: {:?}", content.logs);
    assert!(content.document.contains("desktop layout"));
}

#[test]
fn serialization_keeps_attributes_void_elements_and_escaping() {
    let server = Server::start(|request| match request.path.as_str() {
        "/build.js" => Reply::ok(
            r#"(function () {
  var root = document.getElementById("root");
  root.setAttribute("data-x", 'a"b&c');
  var img = document.createElement("img");
  img.setAttribute("src", "/p.png");
  root.appendChild(img);
  var p = document.createElement("p");
  p.appendChild(document.createTextNode("a < b & c"));
  root.appendChild(p);
})();"#,
        ),
        _ => Reply::ok("ok"),
    });
    let html = r#"<html><head><script src="/build.js"></script></head><body><div id="root"></div></body></html>"#;
    let content = render(&server, html, 3).expect("content run");
    assert!(
        content.document.contains("<img src=\"/p.png\">"),
        "{}",
        content.document
    );
    assert!(
        content.document.contains("a &lt; b &amp; c"),
        "{}",
        content.document
    );
    assert!(
        content.document.contains("data-x=\"a&quot;b&amp;c\""),
        "{}",
        content.document
    );
}

#[test]
fn noscript_content_serializes_as_raw_text_not_escaped_markup() {
    let server = Server::start(|_| Reply::ok("ok"));
    let html = r#"<html><head><script>
  var p = document.createElement("p");
  p.textContent = "a < b & c";
  document.body.appendChild(p);
</script></head><body><noscript><iframe src="https://www.googletagmanager.com/ns.html?id=GTM-TEST"></iframe></noscript><noscript>NOPE.</noscript></body></html>"#;
    let content = render(&server, html, 3).expect("content run");
    assert_eq!(content.stop, "content", "logs: {:?}", content.logs);
    assert!(
        content.document.contains(
            r#"<noscript><iframe src="https://www.googletagmanager.com/ns.html?id=GTM-TEST"></iframe></noscript>"#
        ),
        "noscript children must stay raw HTML: {}",
        content.document
    );
    assert!(
        content.document.contains("<noscript>NOPE.</noscript>"),
        "noscript text must still arrive: {}",
        content.document
    );
    assert!(
        content.document.contains("a &lt; b &amp; c"),
        "normal text must still be escaped: {}",
        content.document
    );
}

#[test]
fn timers_and_document_events_drive_rendering() {
    let server = Server::start(|request| match request.path.as_str() {
        "/timer.js" => Reply::ok(
            r#"document.addEventListener("DOMContentLoaded", function () {
  setTimeout(function () {
    var node = document.createElement("p");
    node.textContent = "rendered after a timer";
    document.getElementById("root").appendChild(node);
  }, 25);
});"#,
        ),
        _ => Reply::ok("ok"),
    });
    let html = r#"<html><head><script src="/timer.js"></script></head><body><div id="root"></div></body></html>"#;
    let content = render(&server, html, 5).expect("content run");
    assert_eq!(content.stop, "content", "logs: {:?}", content.logs);
    assert!(content.document.contains("rendered after a timer"));
}

#[test]
fn a_router_push_state_is_not_a_navigation() {
    let server = Server::start(|request| match request.path.as_str() {
        "/router.js" => Reply::ok(
            r#"history.pushState({ page: 1 }, "", "/somewhere-else");
document.body.textContent = "routed without a document load";"#,
        ),
        _ => Reply::ok("ok"),
    });
    let html = r#"<html><head><script src="/router.js"></script></head><body></body></html>"#;
    let content = render(&server, html, 3).expect("content run");
    assert_eq!(content.stop, "content", "logs: {:?}", content.logs);
    assert!(
        content.navigate.is_none(),
        "a router's pushState must not read as a document navigation: {:?}",
        content.navigate
    );
    assert!(content.visited.ends_with("/somewhere-else"));
}

#[test]
fn modules_run_after_classic_scripts_with_all_binding_forms() {
    let server = Server::start(|request| {
        match request.path.as_str() {
        "/classic.js" => Reply::ok("window.__classicRan = true;"),
        "/dep.js" => Reply::ok(
            "export const named = 'named-value';\nexport default 'default-value';\nexport function helper() { return 'helper-value'; }",
        ),
        "/entry.js" => Reply::ok(
            "import def, { named, helper } from './dep.js';\nimport * as ns from './dep.js';\nif (!window.__classicRan) throw new Error('module ran before the classic script');\ndocument.body.textContent = [def, named, helper(), ns.named].join(' ');",
        ),
        _ => Reply::ok("ok"),
    }
    });
    let html = r#"<html><head><script src="/classic.js"></script><script type="module" src="/entry.js"></script></head><body></body></html>"#;
    let content = render(&server, html, 10).expect("content run");
    assert_eq!(content.stop, "content", "logs: {:?}", content.logs);
    assert!(
        content
            .document
            .contains("default-value named-value helper-value named-value"),
        "all binding forms must arrive: {}",
        content.document
    );
}

#[test]
fn module_reexports_and_export_star_work() {
    let server = Server::start(|request| match request.path.as_str() {
        "/base.js" => {
            Reply::ok("export const a = 'A';\nexport const b = 'B';\nexport default 'D';")
        }
        "/mid.js" => {
            Reply::ok("export { a as alpha } from './base.js';\nexport * from './base.js';")
        }
        "/entry.js" => Reply::ok(
            "import { alpha, b } from './mid.js';\ndocument.body.textContent = alpha + b;",
        ),
        _ => Reply::ok("ok"),
    });
    let html =
        r#"<html><head><script type="module" src="/entry.js"></script></head><body></body></html>"#;
    let content = render(&server, html, 2).expect("content run");
    assert_eq!(content.stop, "content", "logs: {:?}", content.logs);
    assert!(content.document.contains("AB"), "{}", content.document);
}

#[test]
fn module_import_meta_and_dynamic_import_work() {
    let server = Server::start(|request| {
        match request.path.as_str() {
        "/part.js" => Reply::ok("export const value = 'lazy-value';"),
        "/entry.js" => Reply::ok(
            "const here = import.meta.url;\nimport('./part.js').then(function (m) { document.body.textContent = here + ' ' + m.value; });",
        ),
        _ => Reply::ok("ok"),
    }
    });
    let html =
        r#"<html><head><script type="module" src="/entry.js"></script></head><body></body></html>"#;
    let content = render(&server, html, 10).expect("content run");
    assert_eq!(content.stop, "content", "logs: {:?}", content.logs);
    assert!(
        content.document.contains("entry.js lazy-value"),
        "import.meta.url and the dynamic import must both resolve: {}",
        content.document
    );
}

#[test]
fn module_cycles_complete_without_hanging() {
    let server = Server::start(|request| {
        match request.path.as_str() {
        "/a.js" => Reply::ok(
            "import { bName } from './b.js';\nexport function aName() { return 'a'; }\nexport function joined() { return aName() + '-' + bName(); }",
        ),
        "/b.js" => Reply::ok("import { aName } from './a.js';\nexport function bName() { return 'b' + typeof aName; }"),
        "/entry.js" => Reply::ok("import { joined } from './a.js';\ndocument.body.textContent = 'joined:' + typeof joined;"),
        _ => Reply::ok("ok"),
    }
    });
    let html =
        r#"<html><head><script type="module" src="/entry.js"></script></head><body></body></html>"#;
    let content = render(&server, html, 5).expect("content run");
    assert_eq!(content.stop, "content", "logs: {:?}", content.logs);
    assert!(
        content.document.contains("joined:function"),
        "{}",
        content.document
    );
}

#[test]
fn a_module_the_transform_cannot_parse_is_named_and_skipped() {
    let server = Server::start(|request| match request.path.as_str() {
        "/broken.js" => {
            Reply::ok("import { 'x' as y } from './dep.js';\ndocument.body.textContent = 'never';")
        }
        "/entry.js" => {
            Reply::ok("import './broken.js';\ndocument.body.textContent = 'after broken';")
        }
        _ => Reply::ok("ok"),
    });
    let html =
        r#"<html><head><script type="module" src="/entry.js"></script></head><body></body></html>"#;
    let content = render(&server, html, 5).expect("content run");
    assert_eq!(content.stop, "content", "logs: {:?}", content.logs);
    assert!(
        content.document.contains("after broken"),
        "{}",
        content.document
    );
    assert!(
        content
            .logs
            .iter()
            .any(|line| line.contains("module") && line.contains("broken.js")),
        "the skipped module must be named in the log: {:?}",
        content.logs
    );
}

#[test]
fn the_encounter_takes_the_content_lane_on_a_shell() {
    let server = Server::start(|request| {
        match request.path.as_str() {
        "/" => Reply::ok(
            r#"<html><head><title>Shell</title><script>window.__a = 1;</script><script>window.__b = 2;</script><script src="/app.js"></script></head><body><div id="root">Loading</div></body></html>"#,
        ),
        "/app.js" => Reply::ok(
            "document.getElementById('root').textContent = 'Lane Rendered Item. ' + 'The page owns this paragraph and assembled it after the document arrived. '.repeat(4);",
        ),
        _ => Reply::ok("ok"),
    }
    });
    let _turn = crate::engine_tests::serial();
    let mut worker = crate::fetch::Worker::new(false);
    let options = crate::fetch::Options {
        capture_body: true,
        max_tries: 1,
        persist: false,
        cache: false,
        content: crate::envelope::Limits {
            wall: Duration::from_millis(5_000),
            ..crate::envelope::Limits::content()
        },
        allow_private: true,
        ..Default::default()
    };
    let url = format!("http://{}/", server.addr);
    let outcome = worker.fetch(&url, &options);
    assert_eq!(
        outcome.class,
        crate::classify::Class::Content,
        "evidence: {:?}",
        outcome.evidence
    );
    assert_eq!(outcome.transport, "program");
    assert!(
        outcome.text_chars >= 200,
        "text chars: {}",
        outcome.text_chars
    );
    assert!(
        outcome
            .body
            .as_deref()
            .unwrap_or_default()
            .contains("Lane Rendered Item"),
        "the produced document must be the caller's body"
    );
    assert!(
        outcome
            .attempts
            .iter()
            .any(|attempt| attempt.transport == "program"),
        "the lane must be a recorded attempt: {:?}",
        outcome.attempts
    );
}

#[test]
fn the_body_fill_of_a_real_page_crosses_the_contract() {
    // The stop rule is the contract, not the clock: a page that assembles more
    // than the target ends the run as content before its budget.
    let server = Server::start(|request| match request.path.as_str() {
        "/fill.js" => {
            let text = filler();
            Reply::ok(format!("document.body.textContent = {text:?};"))
        }
        _ => Reply::ok("ok"),
    });
    let html = r#"<html><head><script src="/fill.js"></script></head><body></body></html>"#;
    let content = render(&server, html, 200).expect("content run");
    assert_eq!(content.stop, "content");
    assert!(content.text_chars >= 200);
    assert!(content.ms < 4_000.0, "text arrived in {:.0} ms", content.ms);
}

#[test]
fn native_es_modules_dynamic_import_meta_resolve_and_streaming_suspense_hydrate() {
    let text = filler();
    let server = Server::start(move |request| match request.path.as_str() {
        "/entry.mjs" => Reply::ok(
            r#"
            const chunkUrl = import.meta.resolve('./lazy.mjs');
            import(chunkUrl).then((m) => m.mount());
            "#,
        ),
        "/lazy.mjs" => Reply::ok(format!(
            r#"
            export function mount() {{
                const sheet = new CSSStyleSheet();
                sheet.replaceSync('p {{ color: black; }}');
                document.adoptedStyleSheets = [sheet];
                const tpl = document.getElementById('B:0');
                const hidden = document.getElementById('S:0');
                if (tpl && hidden && tpl.previousSibling && tpl.previousSibling.nodeType === 8) {{
                    const frag = document.createElement('section');
                    while (hidden.firstChild) frag.appendChild(hidden.firstChild);
                    tpl.parentNode.replaceChild(frag, tpl);
                    hidden.remove();
                }}
                const extra = document.createElement('p');
                extra.textContent = {text:?};
                document.body.appendChild(extra);
            }}
            "#
        )),
        _ => Reply::ok("ok"),
    });
    let html = r#"<!doctype html><html><head><script type="module" src="/entry.mjs"></script></head>
        <body><!--$?--><template id="B:0"></template><p>Loading...</p><!--/$-->
        <div hidden id="S:0"><h1>Streamed Heading</h1></div></body></html>"#;
    let content = render(&server, html, 200).expect("esm + suspense content run");
    assert_eq!(content.stop, "content");
    assert!(content.document.contains("Streamed Heading"));
    assert!(content.text_chars >= 200);
}

/// DOMPurify's own `lookupGetter`, as 3.x ships it: the getter (or method) for
/// `prop` found on `object` or up its prototype chain, else a function that
/// returns null. Shared by the two tests below.
const LOOKUP_GETTER: &str = r#"
function lookupGetter(object, prop) {
  while (object !== null) {
    var desc = Object.getOwnPropertyDescriptor(object, prop);
    if (desc) {
      if (desc.get) return function (node) { return desc.get.call(node); };
      if (typeof desc.value === "function") return function (node) { return desc.value.call(node); };
    }
    object = Object.getPrototypeOf(object);
  }
  return function () { return null; };
}
"#;

#[test]
fn node_identity_and_tree_links_are_prototype_getters() {
    let script = format!(
        r#"{LOOKUP_GETTER}
(function () {{
  var out = [];
  ["nodeType", "nodeName", "ownerDocument", "parentNode", "childNodes"].forEach(function (prop) {{
    var desc = Object.getOwnPropertyDescriptor(Node.prototype, prop);
    out.push(prop + "=" + (desc && typeof desc.get === "function" ? "getter" : "missing"));
  }});
  var div = document.createElement("div");
  var text = document.createTextNode("x");
  div.appendChild(text);
  out.push(lookupGetter(Node.prototype, "nodeName")(div) + "/" + lookupGetter(Node.prototype, "nodeType")(div));
  out.push(lookupGetter(Node.prototype, "nodeName")(text) + "/" + lookupGetter(Node.prototype, "nodeType")(text));
  out.push("parent=" + (lookupGetter(Element.prototype, "parentNode")(text) === div));
  out.push("children=" + lookupGetter(Element.prototype, "childNodes")(div).length);
  out.push("owner=" + (lookupGetter(Node.prototype, "ownerDocument")(div) === document));
  // As in Chrome: no own copies on the instance, and no setter for the identity.
  out.push("own=" + ["nodeType", "nodeName", "parentNode", "childNodes"].filter(function (p) {{
    return Object.prototype.hasOwnProperty.call(div, p);
  }}).join(","));
  out.push("setter=" + ["nodeType", "nodeName"].filter(function (p) {{
    return Object.getOwnPropertyDescriptor(Node.prototype, p).set !== undefined;
  }}).join(","));
  document.getElementById("root").textContent = out.join(" ");
}})();"#
    );
    let server = Server::start(move |request| match request.path.as_str() {
        "/repro.js" => Reply::ok(script.clone()),
        _ => Reply::ok("ok"),
    });
    let html = r#"<html><head></head><body><div id="root"></div><script src="/repro.js"></script></body></html>"#;
    let content = render(&server, html, 20).expect("content run");
    assert!(
        content.document.contains(
            "nodeType=getter nodeName=getter ownerDocument=getter parentNode=getter childNodes=getter \
             DIV/1 #text/3 parent=true children=1 owner=true own= setter="
        ),
        "Node.prototype must carry the accessors a library looks up: {} logs: {:?}",
        content.document,
        content.logs
    );
}

#[test]
fn a_dompurify_style_sanitize_walk_keeps_the_content() {
    // The walk DOMPurify 3 runs over untrusted HTML, cut to what touched the
    // host: names via the `Node.prototype` getter (`.toLowerCase()` threw when it
    // was missing, which an app's error boundary turned into a "404" page), and
    // a node whose `parentNode` getter reads null dropped as detached.
    let script = format!(
        r#"{LOOKUP_GETTER}
(function () {{
  var getNodeName = lookupGetter(Node.prototype, "nodeName");
  var getNodeType = lookupGetter(Node.prototype, "nodeType");
  var getParentNode = lookupGetter(Element.prototype, "parentNode");
  var holder = document.createElement("div");
  holder.innerHTML = '<p>First <b>bold</b> line</p><script>bad()</' + 'script><p>Second line</p>';
  var walker = document.createNodeIterator(holder, NodeFilter.SHOW_ELEMENT | NodeFilter.SHOW_TEXT, null);
  var drop = [], node;
  while ((node = walker.nextNode())) {{
    var name = getNodeName(node).toLowerCase();
    if (node !== holder && getParentNode(node) === null) drop.push(node);
    else if (getNodeType(node) === 1 && name === "script") drop.push(node);
  }}
  drop.forEach(function (n) {{ n.remove(); }});
  document.getElementById("root").innerHTML = holder.innerHTML;
}})();"#
    );
    let server = Server::start(move |request| match request.path.as_str() {
        "/repro.js" => Reply::ok(script.clone()),
        _ => Reply::ok("ok"),
    });
    let html = r#"<html><head></head><body><div id="root"></div><script src="/repro.js"></script></body></html>"#;
    let content = render(&server, html, 20).expect("content run");
    assert!(
        content
            .document
            .contains("<p>First <b>bold</b> line</p><p>Second line</p>"),
        "the sanitized markup must keep every allowed node: {} logs: {:?}",
        content.document,
        content.logs
    );
    // Negative: the walk still removes what it is meant to.
    assert!(!content.document.contains("bad()"), "{}", content.document);
}
