//! Count cards and slots in the same grid. A counter spanning many pages,
//! a spinner in a sidebar and a list of images say nothing about this read.
//! Sites appending on scroll without any slots or item data can escape this
//! check. An unrelated ItemList that repeats the same cards can look partial.

use std::{collections::HashSet, sync::LazyLock};

use ego_tree::iter::Edge;
use regex::Regex;
use scraper::{ElementRef, Html, Node, Selector};
use serde_json::Value;
use url::Url;

use super::{PartialContent, junk};

pub(crate) const LIST_REASON: &str = "the page did not show all its list items";
pub(crate) const EMPTY_REASON: &str = "no search results were readable";

/// Check a browser snapshot for list signals before parsing it.
pub(crate) fn may_have_list(raw: &str, url: &str) -> bool {
    static MARK: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"ItemList|[-_"' ]placeholder[\s"'>-]|skeleton|aria-busy|[Ll]oading(?:\.|…|<)|<li></li>"#)
            .expect("static list markers")
    });
    search(url) || MARK.is_match(raw)
}

fn search(url: &str) -> bool {
    let (path, query) = url.split_once('?').unwrap_or((url, ""));
    path.split('/')
        .any(|s| matches!(s, "search" | "find" | "results") || s == "s" && !query.is_empty())
        || query.split('&').any(|pair| {
            pair.split_once('=').is_some_and(|(key, value)| {
                !value.is_empty()
                    && matches!(key, "q" | "query" | "keyword" | "search" | "search_term")
            })
        })
}

/// Check the full read, never an excerpt. Pass an empty `shown` for a DOM-only
/// check before deciding whether to let the browser render a taller window.
pub(crate) fn unread_list(doc: &Html, url: &str, shown: &str, raw: &str) -> Option<PartialContent> {
    if !may_have_list(raw, url) {
        return None;
    }
    let list = main_list(doc);
    let found = list.count();
    // A separate loading widget must never displace a readable article.
    // Away from search pages require repeated loading labels in the read.
    let empty = found == 0
        && list.pending >= 3
        && (search(url)
            || list.named
                && shown
                    .split_whitespace()
                    .filter(|word| loading(word))
                    .take(3)
                    .count()
                    == 3);
    if empty
        || empty_search(url, shown)
            && !list.has_result(shown)
            && shown.matches(['$', '£', '€', '₴', '₹']).count() <= 2
    {
        return (!genuine_miss(shown)).then_some(PartialContent {
            reason: EMPTY_REASON.into(),
            items_found: 0,
            items_total: None,
        });
    }
    if found == 0 {
        return None;
    }

    // A tall window can fill all but one explicit placeholder. Bare empty
    // siblings are weaker evidence and must be a majority.
    let slots = list.pending >= 3
        || list.pending > 0 && (list.named || list.cards >= 2)
        || list.bare >= 3 && list.bare > found && found >= 2;
    if !(slots || raw.contains("itemListElement") && longer_list(doc, url, &list)) {
        return None;
    }
    Some(PartialContent {
        reason: LIST_REASON.into(),
        items_found: found,
        items_total: slots.then_some(found + list.pending + list.bare),
    })
}

/// When density scoring picked the filters, recover a competing grid only
/// if it contains linked records with product IDs or both titles and prices.
pub(crate) fn result_root<'a>(doc: &'a Html, url: &str, shown: &str) -> Option<ElementRef<'a>> {
    if !empty_search(url, shown) || genuine_miss(shown) {
        return None;
    }
    let list = main_list(doc);
    // Even the smallest fetch window should start with results rather
    // than spending the entire first chunk on the price controls.
    let lead = &shown[..shown.floor_char_boundary(200.min(shown.len()))];
    if list.cards >= 2 && !list.has_result(lead) {
        list.parent
    } else {
        None
    }
}

/// Compare two snapshots of the same listing on the same page.
pub(crate) fn list_size(doc: &Html) -> usize {
    main_list(doc).count()
}

fn genuine_miss(shown: &str) -> bool {
    static MISS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)\b(?:no results|no matching|no products|no items found|nothing found|did not match|couldn't find|0 results)\b")
            .expect("static no-results phrases")
    });
    MISS.is_match(shown)
}

// A positive combination of controls or a failed load on a search route.
// A price, a short page, or the word "filter" alone says nothing about it.
fn empty_search(url: &str, shown: &str) -> bool {
    if !search(url) || shown.is_empty() || shown.len() > 2_500 {
        return false;
    }
    let text = shown.to_ascii_lowercase();
    let error = text.contains("loading")
        && (text.contains("something went wrong") || text.contains("try reloading"));
    let filters = text.contains("filters")
        && (text.contains("no selected filters")
            || text.contains("clear all")
            || text.contains("sort by"));
    static RANGE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)\bprice\b[\s:]*[$£€₴₹]\s*[\d,.]+[\s–—-]+(?:to\s+)?[$£€₴₹]\s*\d")
            .expect("static price range")
    });
    error || filters && RANGE.is_match(&text)
}

#[derive(Default)]
struct List<'a> {
    parent: Option<ElementRef<'a>>,
    loaded: usize,
    pending: usize,
    bare: usize,
    cards: usize,
    named: bool,
}

impl List<'_> {
    // Some grids interleave a row of category links with their products.
    // Use the repeated record shape where it identifies most of the grid.
    fn count(&self) -> usize {
        if self.cards >= 2 && self.cards * 2 > self.loaded {
            self.cards
        } else {
            self.loaded
        }
    }

    fn rank(&self) -> (bool, bool, usize) {
        (
            self.cards >= 2 || self.pending >= 3,
            self.named,
            self.loaded + self.pending + self.bare,
        )
    }

    fn has_result(&self, shown: &str) -> bool {
        let Some(root) = self.parent else {
            return false;
        };
        // Visible linked titles also count on lists without prices or IDs.
        // Keep the stronger card evidence for replacing the selected root.
        let text = fold(shown);
        let required = if self.cards > 0 { 1 } else { 2 };
        root.descendent_elements()
            .filter(|e| {
                e.value().name() == "a" && e.attr("href").is_some()
                    || self.cards > 0 && matches!(e.value().name(), "h2" | "h3")
            })
            .take(128)
            .filter(|e| {
                e.text().any(|name| {
                    let name = fold(name);
                    name.len() >= 4
                        && !matches!(name.as_str(), "price" | "filters" | "loading")
                        && text.contains(&name)
                })
            })
            .take(required)
            .count()
            == required
    }
}

#[derive(Default)]
struct Row<'a> {
    text: bool,
    loading: bool,
    media: bool,
    link: bool,
    title: bool,
    price: bool,
    card: bool,
    record: bool,
    list: List<'a>,
}

impl Row<'_> {
    fn open(el: ElementRef<'_>) -> Option<Self> {
        let tag = el.value().name();
        if matches!(
            tag,
            "head"
                | "nav"
                | "aside"
                | "footer"
                | "header"
                | "dialog"
                | "script"
                | "style"
                | "template"
                | "noscript"
                | "button"
                | "select"
        ) || matches!(
            el.attr("role"),
            Some("navigation" | "complementary" | "dialog" | "banner" | "contentinfo")
        ) || junk::no_box(el.value())
        {
            return None;
        }
        let mut row = Self {
            loading: el.attr("aria-busy") == Some("true"),
            media: matches!(tag, "img" | "svg" | "video" | "canvas"),
            link: tag == "a" && el.attr("href").is_some(),
            title: matches!(tag, "h2" | "h3" | "h4") || el.attr("role") == Some("heading"),
            card: tag == "article",
            record: el.attr("data-listing-id").is_some() || el.attr("data-product-id").is_some(),
            ..Default::default()
        };
        row.list.named = el.attr("role") == Some("grid");
        for value in [
            Some(tag),
            el.attr("class"),
            el.attr("id"),
            el.attr("itemprop"),
            el.attr("data-testid"),
            el.attr("data-qaid"),
            el.attr("data-component-type"),
            el.attr("aria-label"),
        ]
        .into_iter()
        .flatten()
        {
            for word in value.split(|c: char| !c.is_ascii_alphanumeric()) {
                match word {
                    "related" | "recommended" | "recommendations" | "carousel" | "sidebar"
                    | "filters" | "facets" | "refinements" | "pagination" | "menu" => return None,
                    "grid" | "results" | "catalog" | "products" | "listings" => {
                        row.list.named = true
                    }
                    "placeholder" | "skeleton" => row.loading = true,
                    "card" | "tile" | "product" | "result" => row.card = true,
                    "price" => row.price = true,
                    "title" | "name" => row.title = true,
                    _ => {}
                }
            }
        }
        (row.loading || el.attr("aria-hidden") != Some("true")).then_some(row)
    }

    fn add(&mut self, child: &Self, el: ElementRef<'_>) {
        let item = el.value().name() == "li" || el.attr("role") == Some("listitem");
        if child.text {
            if child.card || child.link || child.record || item {
                self.list.loaded += 1;
                if child.link && (child.record || child.title && child.price) {
                    self.list.cards += 1;
                }
            }
        } else if child.loading {
            self.list.pending += 1;
        } else if item && !child.media && !child.link {
            self.list.bare += 1;
        }
        self.text |= child.text;
        self.loading |= child.loading;
        self.media |= child.media;
        self.link |= child.link;
        self.title |= child.title;
        self.price |= child.price;
        self.card |= child.card;
        self.record |= child.record;
    }
}

fn loading(text: &str) -> bool {
    text.trim_end_matches(['.', '…'])
        .eq_ignore_ascii_case("loading")
}

/// Fold text and loading state up once, including through wrappers around a
/// single card. A sibling counts once regardless of how many links it holds.
fn main_list(doc: &Html) -> List<'_> {
    let mut stack = vec![Row::default()];
    let mut ignored = None;
    let mut best = List::default();
    for edge in doc.root_element().traverse() {
        if let Some(id) = ignored {
            if matches!(edge, Edge::Close(node) if node.id() == id) {
                ignored = None;
            }
            continue;
        }
        match edge {
            Edge::Open(node) => {
                if let Some(el) = ElementRef::wrap(node) {
                    match Row::open(el) {
                        Some(row) => stack.push(row),
                        None => ignored = Some(node.id()),
                    }
                } else if let Node::Text(t) = node.value() {
                    let text = t.trim();
                    let row = stack.last_mut().expect("document");
                    if loading(text) {
                        row.loading = true;
                    } else if !text.is_empty() {
                        row.text = true;
                        row.price |= text.contains(['$', '£', '€', '₴', '₹']);
                    }
                }
            }
            Edge::Close(node) => {
                let Some(el) = ElementRef::wrap(node) else {
                    continue;
                };
                let mut row = stack.pop().expect("entered element");
                stack.last_mut().expect("document").add(&row, el);
                let list = &mut row.list;
                if (list.loaded + list.pending + list.bare >= 3 || list.cards > 0)
                    && list.rank() > best.rank()
                {
                    list.parent = Some(el);
                    best = row.list;
                }
            }
        }
    }
    best
}

fn fold(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// Check URLs and names against this grid, never a global result counter.
/// ItemList may itself be capped, so it cannot attest to the total.
fn longer_list(doc: &Html, url: &str, list: &List<'_>) -> bool {
    static DATA: LazyLock<Selector> = LazyLock::new(|| {
        Selector::parse("script[type='application/ld+json']").expect("static selector")
    });
    let (Some(parent), Ok(base)) = (list.parent, Url::parse(url)) else {
        return false;
    };
    let resolve = |link: &str| {
        let mut url = base.join(link).ok()?;
        url.set_fragment(None);
        Some(url)
    };
    let links: HashSet<_> = parent
        .descendent_elements()
        .filter(|el| el.value().name() == "a")
        .filter_map(|el| el.attr("href"))
        .take(2_048)
        .filter_map(resolve)
        .collect();
    let names: HashSet<_> = parent
        .text()
        .take(4_096)
        .filter(|s| s.len() <= 1024)
        .map(fold)
        .collect();
    let found = list.count();
    let mut budget = 512 * 1024;
    for script in doc.select(&DATA) {
        let Some(text) = script.text().next() else {
            continue;
        };
        if text.len() > budget || !text.contains("itemListElement") {
            continue;
        }
        budget -= text.len();
        let Ok(state) = serde_json::from_str::<Value>(text) else {
            continue;
        };
        if any_list(&state, &|entries| {
            if entries.len() < found + 3 {
                return false;
            }
            let mut seen = HashSet::new();
            let mut matched = 0;
            for entry in entries.iter().take(512) {
                let item = entry.get("item").unwrap_or(entry);
                let link = item
                    .as_str()
                    .or_else(|| item.get("url")?.as_str())
                    .or_else(|| item.get("@id")?.as_str())
                    .and_then(resolve);
                let name = item
                    .get("name")
                    .and_then(Value::as_str)
                    .map(fold)
                    .filter(|s| s.len() >= 4);
                if let Some(key) = link.as_ref().map(Url::as_str).or(name.as_deref())
                    && seen.insert(key.to_owned())
                    && (link.is_some_and(|u| links.contains(&u))
                        || name.is_some_and(|n| names.contains(&n)))
                {
                    matched += 1;
                }
            }
            seen.len() >= found.max(matched) + 3 && matched >= 2 && matched * 2 >= found
        }) {
            return true;
        }
    }
    false
}

fn any_list(value: &Value, matches: &impl Fn(&[Value]) -> bool) -> bool {
    if let Some(array) = value.as_array() {
        return array.iter().any(|part| any_list(part, matches));
    }
    if let Some("ItemList" | "https://schema.org/ItemList") =
        value.get("@type").and_then(Value::as_str)
        && let Some(entries) = value.get("itemListElement").and_then(Value::as_array)
        && matches(entries)
    {
        return true;
    }
    ["@graph", "mainEntity"]
        .iter()
        .any(|key| value.get(key).is_some_and(|v| any_list(v, matches)))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const SEARCH: &str = "https://store.test/search?q=moka+pot";
    const FILTERS: &str = "No selected filters. Shipping. Customer reviews. Price $8 $620+";

    fn check(raw: &str, shown: &str) -> Option<PartialContent> {
        unread_list(&Html::parse_document(raw), SEARCH, shown, raw)
    }

    #[test]
    fn a_loaded_tile_can_remain_inside_its_placeholder() {
        // Reduced from the Rozetka capture. Every slot has an item ID, and
        // the outer wrapper stays even after the actual product arrives.
        let grid = |loaded: usize| {
            let slots = (0..60).map(|n| {
                let tile = if n < loaded {
                    format!(r#"<x-tile><a class="tile-title" href="/{n}">Pot {n}</a> 265 ₴</x-tile>"#)
                } else {
                    String::new()
                };
                format!("<x-tile-placeholder><div hidden>{n}</div>{tile}</x-tile-placeholder>")
            }).collect::<String>();
            format!("<main><h1>214 results</h1><div class='grid-container'>{slots}</div></main>")
        };
        for loaded in [10, 49, 59] {
            let raw = grid(loaded);
            let p = check(&raw, "Pot 1").unwrap();
            assert_eq!((p.items_found, p.items_total), (loaded, Some(60)));
            assert_eq!(list_size(&Html::parse_document(&raw)), loaded);
        }
        assert!(check(&grid(60), "Pot 1").is_none());
    }

    #[test]
    fn an_item_list_must_identify_cards_in_the_same_grid() {
        let cards = (1..=10).map(|n| format!(
            "<div><div data-product-id='{n}'><a href='/p/{n}'><span>Кавоварка {n}</span></a></div></div>"
        )).collect::<String>();
        let page = |kind: &str, entries: Vec<Value>| {
            let data = json!({"@graph": [{"@type": kind, "itemListElement": entries}]});
            format!(
                r#"<script type="application/ld+json">{data}</script>
                <main><ul>{}</ul><div>{cards}<div><a href='/category'>Related searches</a></div></div></main>"#,
                "<li>Other category</li>".repeat(20)
            )
        };
        let names = (1..=29)
            .map(|n| {
                json!({"@type": "ListItem", "position": n,
            "item": {"@type": "Product", "name": format!("Кавоварка {n}")}})
            })
            .collect::<Vec<_>>();
        let links = (1..=29)
            .map(|n| json!({"url": format!("https://store.test/p/{n}")}))
            .collect::<Vec<_>>();
        for data in [names.clone(), links.clone()] {
            let p = check(&page("ItemList", data), "").unwrap();
            assert_eq!((p.items_found, p.items_total), (10, None));
        }
        assert!(check(&page("ItemList", links[..10].to_vec()), "").is_none());
        assert!(check(&page("ItemList", links[9..].to_vec()), "").is_none());
        assert!(check(&page("BreadcrumbList", names), "").is_none());
    }

    #[test]
    fn broken_grids_and_filter_only_searches_are_not_results() {
        let error = "Uh oh, something went wrong. Try reloading. Loading...";
        let raw = format!(
            "<main><p>{error}</p><h2>Search results</h2><ul>{}</ul>
            <section class='related'><ul>{}</ul></section></main>",
            "<li><span>Loading...</span></li>".repeat(60),
            "<li>Suggested</li>".repeat(80)
        );
        let p = check(&raw, "Search results Loading...").unwrap();
        assert_eq!(p.reason, EMPTY_REASON);
        assert_eq!(p.items_found, 0);
        assert_eq!(
            check("<p>Loading...</p>", error).unwrap().reason,
            EMPTY_REASON
        );
        let raw = format!("<main>{FILTERS}</main>");
        assert_eq!(check(&raw, FILTERS).unwrap().reason, EMPTY_REASON);
        assert!(check(&raw, &format!("{FILTERS} No results found.")).is_none());
        assert!(
            unread_list(
                &Html::parse_document(&raw),
                "https://store.test/help",
                FILTERS,
                &raw
            )
            .is_none()
        );
    }

    #[test]
    fn recover_dropped_records_but_leave_a_successful_read_alone() {
        let cards = (1..=4).map(|n| format!(
            "<article><h2><a href='/p/{n}'>Coffee maker {n}</a></h2><span>$89</span></article>"
        )).collect::<String>();
        let raw = format!("<main><aside>{FILTERS}</aside><div id='products'>{cards}</div></main>");
        let doc = Html::parse_document(&raw);
        let root = result_root(&doc, SEARCH, FILTERS).unwrap();
        assert_eq!(root.attr("id"), Some("products"));
        let read = format!("{FILTERS} Coffee maker 1 $89");
        assert!(result_root(&doc, SEARCH, &read).is_none());
        assert!(check(&raw, &read).is_none());
        let widget = format!("<main>{FILTERS}<div class='recommendations'>{cards}</div></main>");
        assert!(result_root(&Html::parse_document(&widget), SEARCH, FILTERS).is_none());
    }

    #[test]
    fn loading_widgets_and_unpriced_results_do_not_displace_readable_content() {
        let article = format!(
            "<article>A complete essay</article><div class='grid'>{}</div>",
            "<div class='skeleton'></div>".repeat(8)
        );
        assert!(
            unread_list(
                &Html::parse_document(&article),
                "https://store.test/essay",
                "A complete essay",
                &article
            )
            .is_none()
        );

        let links = "<ul><li><a href='/1'>Glass brewer</a></li><li><a href='/2'>Steel brewer</a></li><li><a href='/3'>Ceramic brewer</a></li></ul>";
        let raw = format!("<main><aside>{FILTERS}</aside>{links}</main>");
        let text = format!("{FILTERS} Glass brewer Steel brewer Ceramic brewer");
        assert!(check(&raw, &text).is_none());
        assert!(check(&raw, FILTERS).is_some());
    }

    #[test]
    fn incomplete_list_evidence_is_local_and_excludes_image_only_rows() {
        let filled = "<li>First post</li><li>Second post</li>";
        let gaps = "<li></li>".repeat(4);
        let raw = format!("<main><ul>{filled}{gaps}</ul></main>");
        assert_eq!(check(&raw, "").unwrap().items_found, 2);
        for extra in [
            "<li><img src='/x'></li>",
            "<li><svg></svg></li>",
            "<li hidden></li>",
        ] {
            assert!(check(&format!("<ul>{filled}{}</ul>", extra.repeat(6)), "").is_none());
        }
        let raw = format!("<main><p>A complete article.</p><nav><ul>{filled}{gaps}</ul></nav>
            <footer><ol>{filled}{gaps}</ol></footer><div class='related'>{filled}{gaps}</div></main>");
        assert!(check(&raw, "A complete article.").is_none());
    }
}
