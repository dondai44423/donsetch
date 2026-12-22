//! The page never receives a copy of the network jar. All callers, including
//! module loads, ask for cookies for the actual URL at the point of use.
use crate::state::{cookie_storage_target, now_unix, path_matches, State, StoredCookie};
use wreq::cookie::IntoCookie;

#[derive(Default)]
pub(crate) struct Jar {
    page: String,
    host: String,
    state: State,
    changes: Vec<StoredCookie>,
}

impl Jar {
    pub fn seed(&mut self, page: &str, cookies: Vec<StoredCookie>) {
        self.page = page.to_owned();
        self.host = url::Url::parse(page)
            .ok()
            .and_then(|u| u.host_str().map(str::to_owned))
            .unwrap_or_default();
        self.state.store_cookies(&self.host, "", cookies);
    }

    pub fn header(&self, url: &str) -> Option<String> {
        self.state.cookie_header_for(url, "")
    }

    pub fn document(&mut self, assignment: &str) -> String {
        let Ok(page) = url::Url::parse(&self.page) else {
            return String::new();
        };
        if !assignment.is_empty() {
            if assignment.len() > 4096 || assignment.contains(['\r', '\n', '\0']) {
                return String::new();
            }
            if let Some(c) = assignment.into_cookie() {
                self.accept(&page, crate::http::stored_cookie(&c, &page), true);
            }
            return String::new();
        }
        let mut entries = self.state.spendable(&self.host, "");
        entries.retain(|c| {
            !c.http_only
                && (!c.secure || page.scheme() == "https")
                && path_matches(c.path.as_deref(), page.path())
        });
        entries.sort_by_key(|c| std::cmp::Reverse(c.path.as_deref().unwrap_or("/").len()));
        entries
            .iter()
            .map(|c| format!("{}={}", c.name, c.value))
            .collect::<Vec<_>>()
            .join("; ")
    }

    pub fn receive(&mut self, url: &str, cookies: &[crate::http::SetCookie]) {
        let Ok(url) = url::Url::parse(url) else {
            return;
        };
        for c in cookies {
            self.accept(&url, c.clone(), false);
        }
    }

    fn accept(&mut self, source: &url::Url, mut c: StoredCookie, script: bool) {
        let Some(host) = source.host_str() else {
            return;
        };
        let Some((_, domain)) = cookie_storage_target(host, c.domain.as_deref()) else {
            return;
        };
        if self.changes.len() >= 256
            || c.name.len() + c.value.len() > 4096
            || c.name.is_empty()
            || c.name.contains(['\r', '\n', ';', '='])
            || c.value.contains(['\r', '\n', ';'])
            || (script && c.http_only)
            || !crate::state::cookie_prefix_valid_parts(
                &c.name,
                c.secure,
                c.domain.as_deref(),
                c.path.as_deref(),
            )
        {
            return;
        }
        let secure =
            source.scheme() == "https" || matches!(host, "127.0.0.1" | "localhost" | "[::1]");
        if c.secure && !secure {
            return;
        }
        c.domain = domain;
        if self.state.spendable(host, "").iter().any(|old| {
            old.name == c.name
                && ((old.http_only && script) || (old.secure && (!secure || script && !c.secure)))
        }) {
            return;
        }
        self.state.store_cookies(host, "", vec![c.clone()]);
        // Only the document origin's mutations cross back into its persisted jar.
        // In particular, a third-party host-only cookie must never be rebound.
        if host == self.host {
            self.changes
                .retain(|old| old.name != c.name || old.domain != c.domain || old.path != c.path);
            if c.expires_unix.is_some_and(|t| t <= now_unix()) {
                c.expires_unix = Some(0);
            }
            self.changes.push(c);
        }
    }

    pub fn changes(&self) -> Vec<StoredCookie> {
        self.changes.clone()
    }
}

/// A legacy caller supplying a header cannot prove any script visibility
/// or wider path scope. Restrict it to the original destination.
pub(crate) fn legacy(url: &str, header: Option<&str>) -> Vec<StoredCookie> {
    let Ok(page) = url::Url::parse(url) else {
        return vec![];
    };
    header
        .unwrap_or_default()
        .split(';')
        .filter_map(|part| {
            let (name, value) = part.trim().split_once('=')?;
            Some(StoredCookie {
                name: name.into(),
                value: value.into(),
                domain: None,
                path: Some(page.path().into()),
                expires_unix: None,
                secure: page.scheme() == "https",
                http_only: true,
            })
        })
        .collect()
}
