//! Talking to a coding agent over ACP (Agent Client Protocol: JSON-RPC 2.0,
//! one message per line on the agent's stdin/stdout). The agent gets Green
//! Jeans' MCP server (`gj mcp`) with the workspace already open.

use serde_json::{json, Value as Json};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};

/// Longest message line accepted from an agent.
const MAX_LINE: usize = 32 * 1024 * 1024;

/// What the agent did, for the panel to show.
#[derive(Debug, Clone)]
pub enum FromAgent {
    Ready {
        agent: String,
    },
    Text(String),
    Thought(String),
    Tool {
        id: String,
        title: String,
        status: String,
    },
    Permission {
        request: Json,
        title: String,
        options: Vec<(String, String, String)>,
    },
    TurnEnded(String),
    Error(String),
    Exited(String),
}

/// Agents we know how to start, if installed: (label, program, args).
pub const KNOWN: [(&str, &str, &[&str]); 4] = [
    ("Claude Code", "claude-agent-acp", &[]),
    ("Codex", "codex-acp", &[]),
    ("Gemini CLI", "gemini", &["--experimental-acp"]),
    ("OpenCode", "opencode", &["acp"]),
];

/// Folders a desktop app's PATH often misses.
fn search_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        dirs.push(home.join(".local/bin"));
        dirs.push(home.join(".cargo/bin"));
        dirs.push(home.join(".npm-global/bin"));
    }
    dirs.push("/opt/homebrew/bin".into());
    dirs.push("/usr/local/bin".into());
    dirs
}

/// The full path of a program, searching the usual install folders.
pub fn find_program(name: &str) -> Option<PathBuf> {
    if name.contains('/') {
        let p = PathBuf::from(name);
        return p.is_file().then_some(p);
    }
    search_dirs()
        .into_iter()
        .map(|d| d.join(name))
        .find(|p| p.is_file())
}

/// A running agent session.
pub struct Agent {
    stdin: Arc<Mutex<ChildStdin>>,
    session: Arc<Mutex<Option<String>>>,
    next_id: Arc<AtomicU64>,
    child: Child,
    pub events: Receiver<FromAgent>,
}

fn send(stdin: &Arc<Mutex<ChildStdin>>, msg: &Json) -> Result<(), String> {
    let mut w = stdin
        .lock()
        .map_err(|_| "agent connection is broken".to_owned())?;
    writeln!(w, "{msg}")
        .and_then(|()| w.flush())
        .map_err(|e| format!("agent stopped listening: {e}"))
}

/// Text from a content block or a list of them.
fn text_of(content: &Json) -> String {
    match content {
        Json::Array(items) => items.iter().map(text_of).collect(),
        Json::Object(_) => content
            .get("text")
            .and_then(Json::as_str)
            .map(str::to_owned)
            .or_else(|| content.get("content").map(text_of))
            .unwrap_or_default(),
        _ => String::new(),
    }
}

/// What the green-jeans MCP server needs to open the workspace for the agent.
pub struct McpSetup {
    pub gj: PathBuf,
    pub workspace: PathBuf,
    pub program_data: Option<PathBuf>,
    pub learn_from: Option<PathBuf>,
    pub draft_dir: PathBuf,
}

impl Agent {
    /// Start `program args…` in `cwd`, set up a session with green-jeans,
    /// and report everything through `events`; `wake` repaints the window.
    pub fn start(
        program: &Path,
        args: &[String],
        cwd: &Path,
        mcp: &McpSetup,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Result<Agent, String> {
        let path = std::env::join_paths(search_dirs()).map_err(|e| e.to_string())?;
        let mut child = Command::new(program)
            .args(args)
            .current_dir(cwd)
            .env("PATH", &path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("couldn't start {}: {e}", program.display()))?;
        let stdin = Arc::new(Mutex::new(child.stdin.take().ok_or("no stdin")?));
        let stdout = child.stdout.take().ok_or("no stdout")?;
        let stderr = child.stderr.take().ok_or("no stderr")?;
        let (tx, events) = channel();
        let session = Arc::new(Mutex::new(None));
        let next_id = Arc::new(AtomicU64::new(10));
        let wake = Arc::new(wake);

        // The agent's own error output, kept for when it exits.
        let last_err = Arc::new(Mutex::new(Vec::<String>::new()));
        {
            let last_err = Arc::clone(&last_err);
            std::thread::spawn(move || {
                for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                    if let Ok(mut l) = last_err.lock() {
                        l.push(line);
                        let n = l.len();
                        if n > 20 {
                            l.drain(..n - 20);
                        }
                    }
                }
            });
        }

        let mut env = vec![
            json!({ "name": "GJ_WORKSPACE", "value": mcp.workspace.to_string_lossy() }),
            json!({ "name": "GJ_DRAFT_DIR", "value": mcp.draft_dir.to_string_lossy() }),
        ];
        if let Some(pd) = &mcp.program_data {
            env.push(json!({ "name": "GJ_PROGRAM_DATA", "value": pd.to_string_lossy() }));
        }
        if let Some(lf) = &mcp.learn_from {
            env.push(json!({ "name": "GJ_LEARN_FROM", "value": lf.to_string_lossy() }));
        }
        let new_session = json!({
            "jsonrpc": "2.0", "id": 2, "method": "session/new",
            "params": {
                "cwd": cwd.to_string_lossy(),
                "mcpServers": [{ "name": "green-jeans", "command": mcp.gj.to_string_lossy(), "args": ["mcp"], "env": env }],
            }
        });

        {
            let stdin = Arc::clone(&stdin);
            let session = Arc::clone(&session);
            let tx: Sender<FromAgent> = tx;
            let wake = Arc::clone(&wake);
            let agent_name = program
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            std::thread::spawn(move || {
                let emit = |e: FromAgent| {
                    let _ = tx.send(e);
                    wake();
                };
                let mut reader = BufReader::new(stdout);
                let mut line = String::new();
                loop {
                    line.clear();
                    match reader.read_line(&mut line) {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {}
                    }
                    if line.len() > MAX_LINE {
                        continue;
                    }
                    let Ok(msg) = serde_json::from_str::<Json>(line.trim()) else {
                        continue;
                    };
                    let method = msg.get("method").and_then(Json::as_str);
                    let id = msg.get("id").cloned();
                    match (method, id) {
                        // Responses to our requests.
                        (None, Some(id)) => {
                            if let Some(err) = msg.get("error") {
                                let m =
                                    err.get("message").and_then(Json::as_str).unwrap_or("error");
                                emit(FromAgent::Error(format!(
                                    "{m} ({})",
                                    err.get("data").map(Json::to_string).unwrap_or_default()
                                )));
                                continue;
                            }
                            let result = msg.get("result").cloned().unwrap_or(Json::Null);
                            match id.as_u64() {
                                Some(1) => {
                                    if let Err(e) = send(&stdin, &new_session) {
                                        emit(FromAgent::Error(e));
                                    }
                                }
                                Some(2) => {
                                    let sid = result
                                        .get("sessionId")
                                        .and_then(Json::as_str)
                                        .map(str::to_owned);
                                    if let Ok(mut s) = session.lock() {
                                        s.clone_from(&sid);
                                    }
                                    emit(FromAgent::Ready {
                                        agent: agent_name.clone(),
                                    });
                                }
                                _ => {
                                    if let Some(reason) =
                                        result.get("stopReason").and_then(Json::as_str)
                                    {
                                        emit(FromAgent::TurnEnded(reason.to_owned()));
                                    }
                                }
                            }
                        }
                        (Some("session/update"), None) => {
                            let u = msg
                                .get("params")
                                .and_then(|p| p.get("update"))
                                .cloned()
                                .unwrap_or(Json::Null);
                            match u.get("sessionUpdate").and_then(Json::as_str) {
                                Some("agent_message_chunk") => emit(FromAgent::Text(text_of(
                                    u.get("content").unwrap_or(&Json::Null),
                                ))),
                                Some("agent_thought_chunk") => emit(FromAgent::Thought(text_of(
                                    u.get("content").unwrap_or(&Json::Null),
                                ))),
                                Some("tool_call") | Some("tool_call_update") => {
                                    let id = u
                                        .get("toolCallId")
                                        .and_then(Json::as_str)
                                        .unwrap_or_default()
                                        .to_owned();
                                    let title = u
                                        .get("title")
                                        .and_then(Json::as_str)
                                        .unwrap_or_default()
                                        .to_owned();
                                    let status = u
                                        .get("status")
                                        .and_then(Json::as_str)
                                        .unwrap_or_default()
                                        .to_owned();
                                    emit(FromAgent::Tool { id, title, status });
                                }
                                _ => {}
                            }
                        }
                        (Some("session/request_permission"), Some(id)) => {
                            let p = msg.get("params").cloned().unwrap_or(Json::Null);
                            let title = p
                                .get("title")
                                .and_then(Json::as_str)
                                .or_else(|| {
                                    p.get("toolCall")
                                        .and_then(|t| t.get("title"))
                                        .and_then(Json::as_str)
                                })
                                .unwrap_or("The agent asks to use a tool")
                                .to_owned();
                            let options = p
                                .get("options")
                                .and_then(Json::as_array)
                                .map(|o| {
                                    o.iter()
                                        .map(|o| {
                                            let s = |k: &str| {
                                                o.get(k)
                                                    .and_then(Json::as_str)
                                                    .unwrap_or_default()
                                                    .to_owned()
                                            };
                                            (s("optionId"), s("name"), s("kind"))
                                        })
                                        .collect()
                                })
                                .unwrap_or_default();
                            emit(FromAgent::Permission {
                                request: id,
                                title,
                                options,
                            });
                        }
                        (Some(other), Some(id)) => {
                            // We offer no files or terminals: say so.
                            let _ = send(
                                &stdin,
                                &json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32601, "message": format!("{other} is not supported by Green Jeans") } }),
                            );
                        }
                        _ => {}
                    }
                }
                let tail = last_err.lock().map(|l| l.join("\n")).unwrap_or_default();
                emit(FromAgent::Exited(tail));
            });
        }

        send(
            &stdin,
            &json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
                "protocolVersion": 1,
                "clientCapabilities": { "fs": { "readTextFile": false, "writeTextFile": false }, "terminal": false },
                "clientInfo": { "name": "green-jeans", "version": env!("CARGO_PKG_VERSION") },
            }}),
        )?;
        Ok(Agent {
            stdin,
            session,
            next_id,
            child,
            events,
        })
    }

    fn session_id(&self) -> Result<String, String> {
        self.session
            .lock()
            .ok()
            .and_then(|s| s.clone())
            .ok_or_else(|| "the agent isn't ready yet".to_owned())
    }

    pub fn prompt(&self, text: &str) -> Result<(), String> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        send(
            &self.stdin,
            &json!({ "jsonrpc": "2.0", "id": id, "method": "session/prompt", "params": {
                "sessionId": self.session_id()?,
                "prompt": [{ "type": "text", "text": text }],
            }}),
        )
    }

    /// Answer a permission request: an option id, or None to cancel it.
    pub fn answer(&self, request: &Json, option: Option<&str>) -> Result<(), String> {
        let outcome = match option {
            Some(o) => json!({ "outcome": "selected", "optionId": o }),
            None => json!({ "outcome": "cancelled" }),
        };
        send(
            &self.stdin,
            &json!({ "jsonrpc": "2.0", "id": request, "result": { "outcome": outcome } }),
        )
    }

    pub fn cancel(&self) -> Result<(), String> {
        send(
            &self.stdin,
            &json!({ "jsonrpc": "2.0", "method": "session/cancel", "params": { "sessionId": self.session_id()? } }),
        )
    }
}

impl Drop for Agent {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
