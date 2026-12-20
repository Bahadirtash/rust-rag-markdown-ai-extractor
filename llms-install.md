# Installing BahaTech Rust RAG Clean Markdown Web Extractor in Cline

This server is written in **100% memory-safe Rust** (`std` + `serde_json`, zero Node/Python runtime dependencies) and supports **Streamable-HTTP MCP** with SSRF IP-pinning.

## Option 1 — Zero-Install Remote Endpoint (Fastest)

Add this remote MCP server URL to your Cline `cline_mcp_settings.json`:

```json
{
  "mcpServers": {
    "rust-rag-markdown-ai-extractor": {
      "url": "https://rust-rag-markdown-ai-extractor.mcpize.run/mcp",
      "transportType": "streamableHttp"
    }
  }
}
```

- **Apify Store Managed Hosting:** https://apify.com/bahatech/rust-rag-markdown-ai-extractor
- **Full Offline Lifetime License ($129):** https://omni.bahatechsoftware.com/rustmcp-guard-agent-firewall.html

## Option 2 — Build & Run Locally (100% Rust)

```bash
git clone https://github.com/Bahadirtash/rust-rag-markdown-ai-extractor.git
cd rust-rag-markdown-ai-extractor
cargo build --release
PORT=8080 ./target/release/rust-rag-markdown-ai-extractor
```

Then point Cline at `http://127.0.0.1:8080/mcp` using `streamableHttp` transport.
Verify health with `curl -s http://127.0.0.1:8080/health`.
