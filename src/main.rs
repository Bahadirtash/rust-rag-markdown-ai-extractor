mod guard;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

const EVENT_NAME: &str = "rag_page_extracted";

fn sha256_hex(b: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(b);
    h.finalize().iter().map(|x| format!("{:02x}", x)).collect()
}

fn strip_block_case_insensitive(html: &str, tag: &str) -> String {
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while !rest.is_empty() {
        let low = rest.to_ascii_lowercase();
        if let Some(s) = low.find(&open) {
            out.push_str(&rest[..s]);
            if let Some(e) = low[s..].find(&close) {
                rest = &rest[s + e + close.len()..];
            } else {
                break;
            }
        } else {
            out.push_str(rest);
            break;
        }
    }
    out
}

pub fn html_to_clean_markdown(url: &str, html: &str, max_chars: usize) -> Value {
    let low = html.to_ascii_lowercase();
    let json_ld_found = low.contains("application/ld+json");

    let mut title = String::new();
    if let Some(s) = low.find("<title") {
        if let Some(gt) = low[s..].find('>') {
            let st = s + gt + 1;
            if let Some(end) = low[st..].find("</title>") {
                title = html[st..st + end].split_whitespace().collect::<Vec<_>>().join(" ");
            }
        }
    }

    let mut meta_desc = String::new();
    if let Some(m) = low.find("name=\"description\"") {
        let win_start = m.saturating_sub(120);
        let win_end = (m + 260).min(html.len());
        let slice = &html[win_start..win_end];
        let slow = slice.to_ascii_lowercase();
        if let Some(c) = slow.find("content=\"") {
            let after = &slice[c + 9..];
            if let Some(q) = after.find('"') {
                meta_desc = after[..q].split_whitespace().collect::<Vec<_>>().join(" ");
            }
        }
    }

    let mut cleaned = strip_block_case_insensitive(html, "script");
    cleaned = strip_block_case_insensitive(&cleaned, "style");
    cleaned = strip_block_case_insensitive(&cleaned, "noscript");
    cleaned = strip_block_case_insensitive(&cleaned, "svg");
    cleaned = strip_block_case_insensitive(&cleaned, "nav");
    cleaned = strip_block_case_insensitive(&cleaned, "footer");

    // Convert structural headings, paragraphs, list items to Markdown markers before tag stripping
    let replacements = [
        ("<h1", "\n\n# <h1"),
        ("<h2", "\n\n## <h2"),
        ("<h3", "\n\n### <h3"),
        ("<li", "\n- <li"),
        ("<p", "\n\n<p"),
        ("<br", "\n<br"),
        ("</tr", "\n</tr"),
    ];
    for (pat, rep) in replacements {
        cleaned = cleaned.replace(pat, rep);
    }

    let mut text = String::with_capacity(cleaned.len() / 2);
    let mut in_tag = false;
    for ch in cleaned.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => {
                in_tag = false;
                text.push(' ');
            }
            _ if !in_tag => text.push(ch),
            _ => {}
        }
    }

    let decoded = text
        .replace("&amp;", "&")
        .replace("&nbsp;", " ")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">");

    let mut lines_out = Vec::new();
    if !title.is_empty() {
        lines_out.push(format!("# {title}"));
    }
    for line in decoded.lines() {
        let norm = line.split_whitespace().collect::<Vec<_>>().join(" ");
        if !norm.is_empty() {
            lines_out.push(norm);
        }
    }
    let full_md = lines_out.join("\n");
    let md: String = full_md.chars().take(max_chars.clamp(500, 100_000)).collect();
    let word_count = md.split_whitespace().count();
    let est_tokens = ((md.len() as f64) / 3.8).ceil() as usize;
    let hash = sha256_hex(md.as_bytes());

    json!({
        "url": url,
        "title": title,
        "metaDescription": meta_desc,
        "markdown": md,
        "wordCount": word_count,
        "estimatedTokens": est_tokens,
        "jsonLdFound": json_ld_found,
        "sha256Hash": hash
    })
}

pub fn fetch_and_extract(raw_url: &str, max_chars: usize) -> Value {
    let url = if raw_url.trim().starts_with("http://") || raw_url.trim().starts_with("https://") {
        raw_url.trim().to_string()
    } else {
        format!("https://{}", raw_url.trim())
    };
    let html = guard::safe_curl(&url, "Mozilla/5.0 (compatible; BahaTechRustRAG/1.0)", 10, false, false);
    html_to_clean_markdown(&url, &html, max_chars)
}

fn charge_apify_events(count: usize) {
    if count == 0 {
        return;
    }
    let (Ok(token), Ok(run_id)) = (std::env::var("APIFY_TOKEN"), std::env::var("APIFY_ACTOR_RUN_ID")) else {
        return;
    };
    let ns = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
    let idem = &sha256_hex(format!("{run_id}:{ns}").as_bytes())[..32];
    let body = json!({ "eventName": EVENT_NAME, "count": count }).to_string();
    let cfg = format!(
        "header = \"Authorization: Bearer {}\"\nheader = \"idempotency-key: {idem}\"\nheader = \"Content-Type: application/json\"\n",
        token.replace('"', "")
    );
    let url = format!("https://api.apify.com/v2/actor-runs/{run_id}/charge");
    if let Ok(mut child) = Command::new("/usr/bin/curl")
        .args(["-sS", "--max-time", "8", "-X", "POST", "-K", "-", "-d", &body, &url])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
    {
        if let Some(mut sin) = child.stdin.take() {
            let _ = sin.write_all(cfg.as_bytes());
        }
        let _ = child.wait();
    }
}

fn run_batch_actor() -> bool {
    if std::env::var("APIFY_META_ORIGIN").unwrap_or_default().eq_ignore_ascii_case("STANDBY") {
        return false;
    }
    let (Ok(ds_id), Ok(kvs_id), Ok(token)) = (
        std::env::var("APIFY_DEFAULT_DATASET_ID"),
        std::env::var("APIFY_DEFAULT_KEY_VALUE_STORE_ID"),
        std::env::var("APIFY_TOKEN"),
    ) else {
        return false;
    };
    let auth = format!("header = \"Authorization: Bearer {}\"\n", token.replace('"', ""));
    let in_url = format!("https://api.apify.com/v2/key-value-stores/{kvs_id}/records/INPUT");
    let mut input_val = Value::Null;
    if let Ok(mut c) = Command::new("/usr/bin/curl")
        .args(["-sS", "--max-time", "8", "-K", "-", &in_url])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
    {
        if let Some(mut s) = c.stdin.take() {
            let _ = s.write_all(auth.as_bytes());
        }
        if let Ok(o) = c.wait_with_output() {
            input_val = serde_json::from_slice(&o.stdout).unwrap_or(Value::Null);
        }
    }

    let max_chars = input_val.get("maxCharsPerPage").and_then(|v| v.as_u64()).unwrap_or(20000) as usize;
    let mut urls: Vec<String> = input_val
        .get("urls")
        .and_then(|a| a.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(|s| s.trim().to_string()))
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default();
    if urls.is_empty() {
        urls.push("https://omni.bahatechsoftware.com".into());
    }

    let rows: Vec<Value> = urls.iter().take(200).map(|u| fetch_and_extract(u, max_chars)).collect();
    let payload = serde_json::to_string(&rows).unwrap_or_else(|_| "[]".into());
    let ds_url = format!("https://api.apify.com/v2/datasets/{ds_id}/items");
    if let Ok(mut c) = Command::new("/usr/bin/curl")
        .args(["-sS", "--max-time", "15", "-X", "POST", "-K", "-", "-H", "Content-Type: application/json", "-d", &payload, &ds_url])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
    {
        if let Some(mut s) = c.stdin.take() {
            let _ = s.write_all(auth.as_bytes());
        }
        let _ = c.wait();
    }
    charge_apify_events(rows.len());
    println!("✅ Extracted {} RAG Markdown page(s) into dataset {ds_id}", rows.len());
    true
}

fn handle_http(mut stream: TcpStream) {
    let mut reader = BufReader::new(&stream);
    let mut first = String::new();
    if reader.read_line(&mut first).unwrap_or(0) == 0 {
        return;
    }
    let mut parts = first.trim().split_whitespace();
    let method = parts.next().unwrap_or("");
    let path = parts.next().unwrap_or("/");
    let mut content_len = 0usize;
    let mut gw_secret = String::new();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        if line.to_ascii_lowercase().starts_with("x-mcpize-proxy-secret:") {
            gw_secret = line.splitn(2, ':').nth(1).unwrap_or("").trim().to_string();
        }
        if line.to_ascii_lowercase().starts_with("content-length:") {
            content_len = line.split(':').nth(1).unwrap_or("0").trim().parse().unwrap_or(0);
        }
    }
    let mut body = vec![0u8; content_len.min(512 * 1024)];
    if content_len > 0 {
        let _ = reader.read_exact(&mut body);
    }

    if method == "POST" && path.starts_with("/mcp") && !guard::gateway_allows(&gw_secret) {
        let msg = "{\"error\":\"unauthorized gateway\"}";
        let _ = stream.write_all(format!("HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", msg.len(), msg).as_bytes());
        return;
    }
    let resp_json = if method == "POST" && path.starts_with("/mcp") {
        let req: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        let id = req.get("id").cloned().unwrap_or(json!(1));
        match req.get("method").and_then(|m| m.as_str()).unwrap_or("") {
            "initialize" => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "protocolVersion": "2024-11-05",
                    "capabilities": { "tools": {} },
                    "serverInfo": { "name": "rust-rag-markdown-ai-extractor", "version": "1.0.0" }
                }
            }),
            "tools/list" => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "tools": [{
                        "name": "fetch_clean_markdown_rag",
                        "description": "Convert any URL into noise-stripped LLM Markdown with token count estimate and SHA-256 deduplication hash in 128MB pure Rust.",
                        "inputSchema": {
                            "type": "object",
                            "properties": {
                                "url": { "type": "string" },
                                "maxCharsPerPage": { "type": "integer" }
                            },
                            "required": ["url"]
                        }
                    }]
                }
            }),
            "tools/call" => {
                let args = req.pointer("/params/arguments").cloned().unwrap_or(json!({}));
                let url = args.get("url").and_then(|s| s.as_str()).unwrap_or("https://omni.bahatechsoftware.com");
                let max_c = args.get("maxCharsPerPage").and_then(|v| v.as_u64()).unwrap_or(20000) as usize;
                let res = fetch_and_extract(url, max_c);
                charge_apify_events(1);
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": { "content": [{ "type": "text", "text": serde_json::to_string_pretty(&res).unwrap_or_default() }] }
                })
            }
            _ => json!({ "jsonrpc": "2.0", "id": id, "result": {} }),
        }
    } else {
        json!({ "status": "ok", "actor": "rust-rag-markdown-ai-extractor", "runtime": "100% Pure Rust", "mcp": "/mcp" })
    };

    let out = serde_json::to_string(&resp_json).unwrap_or_else(|_| "{}".into());
    let http = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        out.len(),
        out
    );
    let _ = stream.write_all(http.as_bytes());
}

fn main() {
    if run_batch_actor() {
        return;
    }
    let port = std::env::var("ACTOR_WEB_SERVER_PORT")
        .or_else(|_| std::env::var("PORT"))
        .unwrap_or_else(|_| "8080".into());
    let listener = TcpListener::bind(format!("0.0.0.0:{port}")).expect("bind port");
    for s in listener.incoming().flatten() {
        handle_http(s);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_scripts_nav_and_builds_clean_rag_markdown() {
        let html = r#"<html><head><title>Rust RAG Test</title><meta name="description" content="Fast RAG"><script>alert(1)</script></head><body><nav>Menu</nav><h2>Overview</h2><p>Pure Rust extraction.</p><footer>Copyright</footer></body></html>"#;
        let v = html_to_clean_markdown("https://example.com", html, 5000);
        let md = v["markdown"].as_str().unwrap();
        assert!(md.contains("# Rust RAG Test"));
        assert!(md.contains("Pure Rust extraction."));
        assert!(!md.contains("alert(1)"));
        assert!(!md.contains("Menu"));
    }
}
