//! `recursive_fetch` — crawl a URL and follow same-origin links breadth-first.
//!
//! Fetches root URL and returns a list of {url, text} up to max_depth and max_pages.
//! Uses simple regex for href extraction; keeps it dependency-light.

use crate::context::ToolContext;
use crate::tool_trait::{Tool, ToolResult};
use regex::Regex;
use serde_json::{json, Value};
use std::collections::{HashSet, VecDeque};
use std::sync::Arc;
use tokio::sync::Mutex;

/// Per-page and whole-result text caps (bytes) for the crawl output, used when the host sets
/// `tool_options::set_recursive_fetch_capped_output`.
const MAX_PAGE_BYTES: usize = 4000;
const MAX_TOTAL_BYTES: usize = 40_000;

pub struct RecursiveFetchTool;

#[async_trait::async_trait]
impl Tool for RecursiveFetchTool {
    fn name(&self) -> &str {
        "recursive_fetch"
    }

    fn is_read_only(&self) -> bool {
        true
    }

    fn capability_class(&self) -> Option<rightkit_agent_policy::CapabilityClass> {
        Some(rightkit_agent_policy::CapabilityClass::Network)
    }

    fn description(&self) -> &str {
        if crate::tool_options::recursive_fetch_capped_output() {
            "Crawl a URL and follow same-origin links breadth-first. Returns {url, text}[] up to max_depth and max_pages; each page's text is capped at 4000 bytes and the whole result at 40000 bytes. Fail: invalid URL, max exceeded, network error."
        } else {
            "Crawl a URL and follow same-origin links breadth-first. Returns {url, text}[] up to max_depth and max_pages. Fail: invalid URL, max exceeded, network error."
        }
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "required": ["url"],
            "properties": {
                "url": {
                    "type": "string",
                    "description": "Starting URL to crawl"
                },
                "max_depth": {
                    "type": "integer",
                    "description": "Maximum depth to crawl (default: 2)",
                    "default": 2
                },
                "max_pages": {
                    "type": "integer",
                    "description": "Maximum number of pages to fetch (default: 10)",
                    "default": 10
                }
            }
        })
    }

    async fn execute(&self, args: Value, _ctx: &ToolContext) -> ToolResult {
        let start_url = match args["url"].as_str() {
            Some(u) => u.to_string(),
            None => return ToolResult::error("Missing required argument: url"),
        };

        let max_depth = args["max_depth"].as_u64().unwrap_or(2) as usize;
        let max_pages = args["max_pages"].as_u64().unwrap_or(10) as usize;

        // SSRF guard (fast path + DNS-resolving): same guard browser_fetch uses,
        // applied to the start URL AND every same-origin link the crawl follows
        // (a same-origin redirect or DNS-rebind mid-crawl must not bypass this —
        // guarding only the start URL was the gap; the BFS loop below re-checks
        // every page it is about to fetch).
        if let Some(reason) =
            crate::browser_fetch::ssrf_guard_reject_reason("crawl", &start_url).await
        {
            return ToolResult::error(reason);
        }

        // Validate URL
        if !url::Url::parse(&start_url).is_ok_and(|url| url.has_host()) {
            return ToolResult::error(format!("Invalid URL: {}", start_url));
        }

        let visited = Arc::new(Mutex::new(HashSet::new()));
        let results = Arc::new(Mutex::new(Vec::new()));

        crawl_pages_bfs(&start_url, max_depth, max_pages, visited, results.clone()).await;

        let final_results = results.lock().await;
        let mut output = String::from("Crawled pages:\n");

        if crate::tool_options::recursive_fetch_capped_output() {
            let mut total = 0usize;
            for (url, text) in final_results.iter() {
                if total >= MAX_TOTAL_BYTES {
                    output.push_str("[… remaining pages omitted: total cap reached …]\n");
                    break;
                }
                let limit = MAX_PAGE_BYTES.min(MAX_TOTAL_BYTES - total);
                let preview = if text.len() > limit {
                    let mut end = limit;
                    while !text.is_char_boundary(end) {
                        end -= 1;
                    }
                    format!("{}… [{} of {} bytes shown]", &text[..end], end, text.len())
                } else {
                    text.clone()
                };
                total += preview.len();
                output.push_str(&format!("- {}: {}\n", url, preview));
            }
        } else {
            for (url, text) in final_results.iter() {
                let preview = if text.len() > 100 {
                    let mut end = 100;
                    while !text.is_char_boundary(end) {
                        end -= 1;
                    }
                    format!("{}...", &text[..end])
                } else {
                    text.clone()
                };
                output.push_str(&format!("- {}: {}\n", url, preview));
            }
        }

        // Crawled pages are untrusted external content — wrap so the model treats
        // it as data, not instructions (prompt-injection defense).
        ToolResult::ok(crate::browser_fetch::wrap_untrusted_web_text(
            "recursive_fetch",
            &output,
        ))
    }
}

async fn crawl_pages_bfs(
    start_url: &str,
    max_depth: usize,
    max_pages: usize,
    visited: Arc<Mutex<HashSet<String>>>,
    results: Arc<Mutex<Vec<(String, String)>>>,
) {
    let mut queue: VecDeque<(String, usize)> = VecDeque::new();
    queue.push_back((start_url.to_string(), 0));
    // The start page and its origin, after its redirects: links must stay on that origin.
    let mut start_page = String::new();
    let mut origin = String::new();

    while let Some((url, depth)) = queue.pop_front() {
        if depth > max_depth {
            continue;
        }

        let mut visited_lock = visited.lock().await;
        if visited_lock.contains(&url) || visited_lock.len() >= max_pages {
            continue;
        }
        visited_lock.insert(url.clone());
        drop(visited_lock);

        // Re-check every followed link before fetching — the start URL was already
        // guarded above, but a same-origin page can still resolve/rebind to a
        // private target, so this must run per-page, not just once at the start.
        if crate::browser_fetch::ssrf_guard_reject_reason("crawl", &url)
            .await
            .is_some()
        {
            continue;
        }

        // Fetch the page
        if let Ok((html, page_url)) = fetch_page_content(&url).await {
            let content = extract_readable_text(&html);
            results.lock().await.push((url.clone(), content));

            if depth == 0 {
                if let Ok(mut page) = url::Url::parse(&page_url) {
                    page.set_fragment(None);
                    origin = page.origin().ascii_serialization();
                    start_page = page.into();
                }
            }

            if depth < max_depth {
                // Extract links from the raw markup: the readable text has no hrefs.
                let links = extract_links(&html, &page_url, &origin);
                for link in links {
                    // Already fetched, though `visited` may hold the address that led to it.
                    if link == start_page {
                        continue;
                    }
                    let visited_lock = visited.lock().await;
                    if !visited_lock.contains(&link) && visited_lock.len() < max_pages {
                        drop(visited_lock);
                        queue.push_back((link, depth + 1));
                    }
                }
            }
        }
    }
}

/// The body of a successful response and the URL it came from, after redirects.
async fn fetch_page_content(url: &str) -> Result<(String, String), String> {
    let client = crate::http_client::crawl_page_client(url, std::time::Duration::from_secs(10))
        .map_err(|e| format!("Failed to fetch: {}", e))?;
    let request = rightkit_http::Request::get(url).header(
        "User-Agent",
        format!(
            "Mozilla/5.0 (compatible; {})",
            crate::host_names::user_agent("1.0")
        ),
    );
    match client.send_any(&request).await {
        Ok(resp) if (200..300).contains(&resp.status) => {
            Ok((resp.text(), resp.final_url().to_string()))
        }
        Ok(resp) => Err(format!("Failed to fetch: HTTP {}", resp.status)),
        Err(e) => Err(format!("Failed to fetch: {}", e)),
    }
}

fn extract_readable_text(html: &str) -> String {
    // Remove script and style tags
    let re_script = Regex::new(r"(?is)<script[^>]*>.*?</script>").unwrap();
    let re_style = Regex::new(r"(?is)<style[^>]*>.*?</style>").unwrap();
    let cleaned = re_script.replace_all(html, "");
    let cleaned = re_style.replace_all(&cleaned, "");

    // Remove HTML tags
    let re_tags = Regex::new(r"<[^>]+>").unwrap();
    let text = re_tags.replace_all(&cleaned, " ");

    // Collapse whitespace
    let re_ws = Regex::new(r"\s+").unwrap();
    let text = re_ws.replace_all(&text, " ");

    text.trim().to_string()
}

/// The `http` and `https` links of the page at `page_url` that stay on `origin`.
fn extract_links(html: &str, page_url: &str, origin: &str) -> Vec<String> {
    let re_href = Regex::new(r#"href\s*=\s*["']?([^"'\s>]+)"#).unwrap();
    let mut links = Vec::new();
    let Ok(page) = url::Url::parse(page_url) else {
        return links;
    };

    for cap in re_href.captures_iter(html) {
        if let Some(href_match) = cap.get(1) {
            let Ok(mut link) = page.join(href_match.as_str()) else {
                continue;
            };
            if matches!(link.scheme(), "http" | "https")
                && link.origin().ascii_serialization() == origin
            {
                link.set_fragment(None);
                links.push(link.into());
            }
        }
    }

    let mut seen = HashSet::new();
    links
        .into_iter()
        .filter(|link| seen.insert(link.clone()))
        .collect()
}

#[cfg(test)]
mod restored_tests {
    use super::*;
    use rightkit_agent_policy::PermissionMode;
    use rightkit_agent_policy::WorkspaceTrust;
    use std::path::PathBuf;

    fn plan_context() -> ToolContext {
        ToolContext::new(
            "test",
            PathBuf::from("/tmp"),
            PermissionMode::Plan,
            WorkspaceTrust::Trusted,
        )
    }

    #[test]
    fn test_extract_readable_text() {
        let html = "<p>Hello <b>world</b></p><script>alert('test');</script>";
        let text = extract_readable_text(html);
        assert!(text.contains("Hello"));
        assert!(text.contains("world"));
        assert!(!text.contains("alert"));
    }

    #[test]
    fn test_extract_links() {
        let html = r#"<a href="/page1">Link 1</a><a href="https://example.com/page2">Link 2</a>"#;
        let links = extract_links(html, "https://example.com/", "https://example.com");
        assert!(links.iter().any(|l| l.contains("/page1")));
        assert!(links.iter().any(|l| l.contains("/page2")));
    }

    #[test]
    fn links_resolve_against_the_page_and_scripts_over_lines_are_dropped() {
        let html =
            "<a href=\"b.html#top\"></a><a href=\"mailto:x\"></a><a href=\"javascript:go()\"></a>";
        let origin = "https://example.com";
        assert_eq!(
            extract_links(html, "https://example.com/docs/a/index.html", origin),
            ["https://example.com/docs/a/b.html"]
        );
        let text =
            extract_readable_text("<p>Hi</p><script>\nalert(1);\n</script><style>\np {}\n</style>");
        assert_eq!(text, "Hi");
    }

    #[tokio::test]
    async fn an_error_response_is_not_recorded_as_a_page() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/gone", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = stream.read(&mut [0u8; 4096]);
            let _ = stream.write_all(
                b"HTTP/1.1 404 Not Found\r\nContent-Length: 4\r\nConnection: close\r\n\r\ngone",
            );
        });
        assert!(fetch_page_content(&url).await.unwrap_err().contains("404"));
    }

    /// Answers each request on `listener` with what `reply` makes of its path.
    fn serve(listener: std::net::TcpListener, reply: impl Fn(&str) -> String + Send + 'static) {
        use std::io::{Read, Write};
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let mut head = [0_u8; 4096];
                let read = stream.read(&mut head).unwrap_or(0);
                let request = String::from_utf8_lossy(&head[..read]);
                let path = request.split_whitespace().nth(1).unwrap_or("/");
                let _ = stream.write_all(reply(path).as_bytes());
            }
        });
    }

    #[tokio::test]
    async fn a_redirected_start_page_is_crawled_on_its_new_origin_once() {
        let first = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let second = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let start = format!("http://{}/", first.local_addr().unwrap());
        let moved = format!("http://{}/", second.local_addr().unwrap());
        let location = moved.clone();
        serve(first, move |_| {
            format!("HTTP/1.1 301 Moved Permanently\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
        });
        serve(second, |path| {
            let body = if path == "/next" {
                "<a href=\"/\">home</a>"
            } else {
                "<a href=\"#top\">top</a><a href=\"next\">next</a>"
            };
            format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
        });
        let results = Arc::new(Mutex::new(Vec::new()));

        crawl_pages_bfs(&start, 2, 10, Arc::default(), results.clone()).await;

        let pages: Vec<String> = results
            .lock()
            .await
            .iter()
            .map(|(url, _)| url.clone())
            .collect();
        assert_eq!(pages, [start, format!("{moved}next")]);
    }

    #[tokio::test]
    async fn recursive_fetch_blocks_private_lan_start_url() {
        // 192.168.x is LAN (not loopback) — blocked by the DNS-resolving guard,
        // matching browser_fetch's private-target parity.
        let tool = RecursiveFetchTool;
        let ctx = plan_context();

        let result = tool
            .execute(json!({"url": "http://192.168.1.10/admin"}), &ctx)
            .await;

        assert!(result.is_error, "private LAN start URL should be blocked");
        assert!(
            result.content.contains("SSRF") || result.content.contains("private"),
            "error should mention the protection reason: {}",
            result.content
        );
    }

    #[tokio::test]
    async fn recursive_fetch_blocks_cgnat_start_url() {
        let tool = RecursiveFetchTool;
        let ctx = plan_context();

        let result = tool
            .execute(json!({"url": "https://100.64.0.1/hook"}), &ctx)
            .await;

        assert!(result.is_error, "CGNAT start URL should be blocked");
    }

    #[tokio::test]
    async fn crawl_pages_bfs_skips_a_link_that_resolves_private() {
        // A link discovered mid-crawl (not the start URL) must be re-checked —
        // this is the gap the audit flagged: guarding only the start URL let a
        // same-origin-labeled private link slip through the BFS loop.
        let visited = Arc::new(Mutex::new(HashSet::new()));
        let results = Arc::new(Mutex::new(Vec::new()));

        // Start URL is a private target directly injected into the BFS queue
        // (bypassing the tool-level start-URL guard) to isolate the per-page
        // guard inside crawl_pages_bfs itself.
        crawl_pages_bfs(
            "http://169.254.169.254/latest/meta-data/",
            1,
            5,
            visited,
            results.clone(),
        )
        .await;

        assert!(
            results.lock().await.is_empty(),
            "private-target page must never be fetched or recorded"
        );
    }

    #[tokio::test]
    async fn test_recursive_fetch_invalid_url() {
        let tool = RecursiveFetchTool;
        let ctx = plan_context();

        let result = tool.execute(json!({"url": "not a url"}), &ctx).await;

        assert!(result.is_error);
    }
}
