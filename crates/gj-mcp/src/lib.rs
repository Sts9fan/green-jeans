//! Green Jeans MCP server: tools that let an agent open an MM4 workspace,
//! learn what its commands look like from real methods, build and edit a
//! method step by step, check it the way MM4 does, simulate it, and save it.
//!
//! Model Context Protocol over stdio: JSON-RPC 2.0, one message per line.

#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod tools;

use serde_json::{json, Value as Json};
use std::io::{BufRead, Write};

pub use tools::Session;

/// MCP revisions this server speaks, newest first.
const PROTOCOLS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];
/// Longest request line accepted.
const MAX_LINE: usize = 16 * 1024 * 1024;

const INSTRUCTIONS: &str =
    "Green Jeans builds Method Manager 4 (MM4) methods. A workspace may already be open \
(list_methods tells you); otherwise start with open_workspace \
(the workspace folder, plus its ProgramData folder if you have it). list_commands shows what each \
device can do; describe_command gives a command's parameters, types, usual values and examples, \
learned from real methods, so steps you add are shaped exactly as MM4 writes them. Build with \
new_method or open_method, then add_step / set_params / remove_step. Use check_method (will MM4 \
open it?) and simulate_method (does the logic run?) before save_method. Step positions count from \
0, as MM4's logs do. MM4 flow control: If/Else If/Else/End If, Begin Loop/Loop Until, variables \
as #name#.";

/// Run the server on stdin/stdout until stdin closes.
pub fn serve() -> std::io::Result<()> {
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout().lock();
    let mut session = Session::default();
    session.draft_dir = std::env::var_os("GJ_DRAFT_DIR").map(std::path::PathBuf::from);
    // An app that starts us can open its workspace for the agent.
    if let Some(ws) = std::env::var_os("GJ_WORKSPACE") {
        let split = |v: &str| -> Vec<String> {
            std::env::var_os(v)
                .map(|p| {
                    std::env::split_paths(&p)
                        .map(|p| p.to_string_lossy().into_owned())
                        .collect()
                })
                .unwrap_or_default()
        };
        let args = json!({
            "path": ws.to_string_lossy(),
            "program_data": split("GJ_PROGRAM_DATA"),
            "learn_from": split("GJ_LEARN_FROM"),
        });
        if let Err(e) = session.call("open_workspace", &args) {
            eprintln!("green-jeans: couldn't open {}: {e}", ws.to_string_lossy());
        }
    }
    let mut line = String::new();
    let mut reader = stdin.lock();
    loop {
        line.clear();
        let n = reader.read_line(&mut line)?;
        if n == 0 {
            return Ok(());
        }
        if line.len() > MAX_LINE {
            continue;
        }
        let text = line.trim();
        if text.is_empty() {
            continue;
        }
        if let Some(reply) = handle_line(&mut session, text) {
            writeln!(stdout, "{reply}")?;
            stdout.flush()?;
        }
    }
}

/// Handle one JSON-RPC message; `None` for notifications.
pub fn handle_line(session: &mut Session, text: &str) -> Option<String> {
    let msg: Json = match serde_json::from_str(text) {
        Ok(m) => m,
        Err(e) => {
            return Some(error_reply(
                &Json::Null,
                -32700,
                &format!("parse error: {e}"),
            ))
        }
    };
    let id = msg.get("id").cloned();
    let method = msg.get("method").and_then(Json::as_str).unwrap_or_default();
    let params = msg.get("params").cloned().unwrap_or(Json::Null);
    let Some(id) = id else {
        return None; // notifications (initialized, cancelled) need no reply
    };
    let result = match method {
        "initialize" => {
            let wanted = params
                .get("protocolVersion")
                .and_then(Json::as_str)
                .unwrap_or(PROTOCOLS[0]);
            let version = PROTOCOLS
                .iter()
                .find(|v| **v == wanted)
                .copied()
                .unwrap_or(PROTOCOLS[0]);
            json!({
                "protocolVersion": version,
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "green-jeans", "version": env!("CARGO_PKG_VERSION") },
                "instructions": INSTRUCTIONS,
            })
        }
        "ping" => json!({}),
        "tools/list" => json!({ "tools": tools::list() }),
        "tools/call" => {
            let name = params
                .get("name")
                .and_then(Json::as_str)
                .unwrap_or_default();
            let args = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            // A tool that fails answers with isError, not a protocol error.
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                session.call(name, &args)
            }));
            let (text, is_error) = match outcome {
                Ok(Ok(v)) => (v, false),
                Ok(Err(e)) => (e, true),
                Err(_) => (
                    "internal error in Green Jeans; the session may need open_workspace again"
                        .to_owned(),
                    true,
                ),
            };
            json!({ "content": [{ "type": "text", "text": text }], "isError": is_error })
        }
        other => return Some(error_reply(&id, -32601, &format!("unknown method {other}"))),
    };
    Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }).to_string())
}

fn error_reply(id: &Json, code: i64, message: &str) -> String {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } }).to_string()
}
