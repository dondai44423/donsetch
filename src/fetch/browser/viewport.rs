//! One more read of a visibly unfinished list on the same leased page.
//! A temporary viewport can expose lazy rows to the site's own observers.
//! The lane still takes the snapshot. No scrolling or new navigation.

use std::sync::Arc;
use std::time::Duration;

use scraper::Html;
use serde_json::{Value, json};
use tokio::time::timeout;

use super::{cdp, lane, render, store, trace::btrace};
use crate::browser::cdp::Cdp;
use crate::extract::listings;

fn readable(page: &render::Rendered) -> bool {
    page.walled.is_none()
        && page.read_chars > 0
        && page.http_status.is_none_or(|s| (200..300).contains(&s))
}

/// Preserve the first read unless the same document produces more actual rows.
pub(super) async fn improve(
    pool: &lane::Pool,
    lease: &lane::Lease<'_>,
    page: &mut render::Rendered,
) {
    let Some(url) = page.final_url.as_deref() else {
        return;
    };
    if !readable(page) || !listings::may_have_list(&page.html, url) {
        return;
    }
    // Move the buffer into the parser without a copy. Keep ownership here
    // too, in case the optional read's budget expires during a large parse.
    let first = Arc::new(std::mem::take(&mut page.html));
    let attempt = try_larger(pool, lease, url, Arc::clone(&first));
    match timeout(Duration::from_secs(3), attempt).await {
        Ok(Ok(Some(next))) => {
            page.html = next.html;
            page.read_chars = next.read_chars;
            return;
        }
        Ok(Ok(None)) => {}
        Ok(Err(error)) => btrace!("render: keeping partial list ({error})"),
        Err(_) => btrace!("render: taller viewport timed out, keeping partial list"),
    }
    page.html = Arc::unwrap_or_clone(first);
}

async fn try_larger(
    pool: &lane::Pool,
    lease: &lane::Lease<'_>,
    url: &str,
    first: Arc<String>,
) -> Result<Option<render::Rendered>, String> {
    let base = url.to_owned();
    let partial = tokio::task::spawn_blocking(move || {
        listings::unread_list(&Html::parse_document(&first), &base, "", &first)
    })
    .await
    .map_err(|e| e.to_string())?;
    let Some(partial) = partial.filter(|item| item.items_found > 0) else {
        return Ok(None);
    };
    let before = partial.items_found;
    btrace!("render: trying a taller viewport for {before} loaded items");
    let next = reread(pool, lease, url).await?;
    if !readable(&next) || next.final_url.as_deref() != Some(url) {
        return Err("no usable second snapshot of the same page".into());
    }
    let (next, after) = tokio::task::spawn_blocking(move || {
        let after = listings::list_size(&Html::parse_document(&next.html));
        (next, after)
    })
    .await
    .map_err(|e| e.to_string())?;
    btrace!("render: taller viewport returned {after} loaded items");
    Ok((after > before).then_some(next))
}

// Keep the lane's layout width. Bound both height and area even when the
// page claims millions of pixels or the display is unusually wide.
fn dimensions(metrics: &Value) -> Option<(u64, u64)> {
    let viewport = &metrics["cssLayoutViewport"];
    let width = viewport["clientWidth"].as_u64().filter(|&n| n > 0)?;
    let current = viewport["clientHeight"].as_u64().filter(|&n| n > 0)?;
    let content = metrics["cssContentSize"]["height"].as_f64()?.ceil() as u64;
    // A list may append new rows without reserving any space for them.
    let height = content
        .max(current.saturating_mul(3))
        .clamp(4096, 10_000)
        .min(18_000_000 / width);
    (height > current).then_some((width, height))
}

// A URL alone cannot distinguish a refresh during the second snapshot.
async fn document_id(tab: &Cdp, url: &str) -> Result<String, String> {
    let frame = tab
        .call(None, "Page.getFrameTree", json!({}))
        .await
        .map_err(|e| e.to_string())?;
    let main = &frame["frameTree"]["frame"];
    if main["url"].as_str() != Some(store::canonical_url(url)) {
        return Err("lane changed document".into());
    }
    main["loaderId"]
        .as_str()
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| "no main document identity".into())
}

async fn reread(
    pool: &lane::Pool,
    lease: &lane::Lease<'_>,
    url: &str,
) -> Result<render::Rendered, String> {
    let home = lease.home();
    let port = match pool.worker_port(lease.id()) {
        Some(port) => port,
        None => cdp::port(&home).await.ok_or("missing lane port")?,
    };
    let socket = cdp::page_socket(port).await?;
    if !socket.starts_with(&format!("ws://127.0.0.1:{port}/devtools/page/")) {
        return Err("unexpected lane socket".into());
    }
    // Dedicated attachment, never the passive harvest sensor. Disconnecting
    // removes the session's override even if our future is cancelled.
    let tab = Cdp::connect(&socket).await.map_err(|e| e.to_string())?;
    let document = document_id(&tab, url).await?;
    let metrics = tab
        .call(None, "Page.getLayoutMetrics", json!({}))
        .await
        .map_err(|e| e.to_string())?;
    let (width, height) = dimensions(&metrics).ok_or("no larger viewport within limits")?;
    tab.call(
        None,
        "Emulation.setDeviceMetricsOverride",
        json!({
            "width": width, "height": height, "deviceScaleFactor": 0, "mobile": false,
        }),
    )
    .await
    .map_err(|e| e.to_string())?;

    let result = pool
        .run_render_plan(lease, &render::list_plan(), Duration::from_secs(2))
        .await;
    // Clear explicitly before parsing even when the lane failed to read.
    tab.call(None, "Emulation.clearDeviceMetricsOverride", json!({}))
        .await
        .map_err(|e| e.to_string())?;
    let next = render::read_in_lane(&result?, &home).await?;
    if document_id(&tab, url).await? != document {
        return Err("lane reloaded during the list read".into());
    }
    Ok(next)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tall_list_read_preserves_width_and_bounds_the_surface() {
        let metrics = |width: u64, height: u64, content: u64| {
            json!({
                "cssLayoutViewport": {"clientWidth": width, "clientHeight": height},
                "cssContentSize": {"height": content}
            })
        };
        assert_eq!(dimensions(&metrics(1280, 800, 800)), Some((1280, 4096)));
        assert_eq!(dimensions(&metrics(1280, 800, 6000)), Some((1280, 6000)));
        assert_eq!(
            dimensions(&metrics(1280, 800, u64::MAX)),
            Some((1280, 10_000))
        );
        assert_eq!(dimensions(&metrics(4000, 800, 7000)), Some((4000, 4500)));
        assert_eq!(dimensions(&metrics(4000, 5000, 7000)), None);
        assert_eq!(dimensions(&metrics(0, 800, 7000)), None);
    }
}
