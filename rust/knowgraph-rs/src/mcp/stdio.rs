//! Line-delimited JSON-RPC 2.0 stdio transport for the knowgraph-rs MCP server.

use std::io::{self, BufRead, Write};
use std::sync::Arc;

use crate::mcp::tools::handle_jsonrpc_message;
use crate::store::workspace_store::ServedWorkspace;

/// Process line-delimited JSON-RPC 2.0 frames from `reader`, writing responses to `writer`.
pub fn serve_reader_writer<R: BufRead, W: Write>(
    workspace: &ServedWorkspace,
    reader: R,
    mut writer: W,
) -> io::Result<()> {
    for line_res in reader.lines() {
        let line = line_res?;
        if line.trim().is_empty() {
            continue;
        }
        if let Some(resp) = handle_jsonrpc_message(workspace, &line) {
            let serialized = serde_json::to_string(&resp)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
            writer.write_all(serialized.as_bytes())?;
            writer.write_all(b"\n")?;
            writer.flush()?;
        }
    }
    Ok(())
}

/// Serve the MCP protocol over standard input/output on a blocking worker thread.
pub async fn serve_stdio(workspace: Arc<ServedWorkspace>) -> Result<(), Box<dyn std::error::Error>> {
    tracing::info!("Starting knowgraph-rs MCP server on stdio transport (read-only)");
    tokio::task::spawn_blocking(move || {
        let stdin = io::stdin();
        let stdout = io::stdout();
        let reader = io::BufReader::new(stdin.lock());
        let writer = io::BufWriter::new(stdout.lock());
        serve_reader_writer(&workspace, reader, writer)
    })
    .await??;
    Ok(())
}
