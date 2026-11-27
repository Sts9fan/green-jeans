//! The MCP conversation an agent has with gj mcp.

use gj_mcp::{handle_line, Session};
use serde_json::{json, Value};

fn call(s: &mut Session, id: u64, method: &str, params: Value) -> Value {
    let line =
        json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }).to_string();
    let reply = handle_line(s, &line).unwrap_or_default();
    serde_json::from_str(&reply).unwrap_or(Value::Null)
}

fn tool(s: &mut Session, name: &str, args: Value) -> (String, bool) {
    let r = call(
        s,
        9,
        "tools/call",
        json!({ "name": name, "arguments": args }),
    );
    let text = r["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    (text, r["result"]["isError"].as_bool().unwrap_or(true))
}

#[test]
fn speaks_mcp() {
    let mut s = Session::default();
    let r = call(
        &mut s,
        1,
        "initialize",
        json!({ "protocolVersion": "2025-03-26" }),
    );
    assert_eq!(r["result"]["protocolVersion"], "2025-03-26");
    assert_eq!(r["result"]["serverInfo"]["name"], "green-jeans");
    // Notifications get no reply.
    assert!(handle_line(
        &mut s,
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#
    )
    .is_none());
    let tools = call(&mut s, 2, "tools/list", json!({}));
    let names: Vec<&str> = tools["result"]["tools"]
        .as_array()
        .map(|t| t.iter().filter_map(|t| t["name"].as_str()).collect())
        .unwrap_or_default();
    assert!(names.contains(&"add_step") && names.contains(&"save_method"));
    // Errors are tool results, not crashes.
    let (text, err) = tool(&mut s, "list_methods", json!({}));
    assert!(err && text.contains("open_workspace"));
    let r = call(&mut s, 3, "no/such", json!({}));
    assert_eq!(r["error"]["code"], -32601);
    assert!(handle_line(&mut s, "{not json").is_some_and(|r| r.contains("-32700")));
}

#[test]
fn builds_checks_simulates_and_saves_a_method() {
    let src = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../target/MethodManager4/Workspaces/theta_bench");
    if !src.is_dir() {
        return eprintln!("skipped: no workspaces");
    }
    // Work on a throwaway copy of the workspace.
    let ws = std::env::temp_dir().join(format!("gj-mcp-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&ws);
    copy(&src, &ws);
    let learn = src
        .parent()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut s = Session::default();
    let (text, err) = tool(
        &mut s,
        "open_workspace",
        json!({ "path": ws, "learn_from": [learn] }),
    );
    assert!(!err, "{text}");
    let m = json!("t");
    assert!(!tool(&mut s, "new_method", json!({ "name": "t" })).1);
    let add = |s: &mut Session, cmd: &str, params: Value| {
        tool(
            s,
            "add_step",
            json!({ "method": m, "device": "Logic", "command": cmd, "params": params }),
        )
    };
    assert!(
        !add(
            &mut s,
            "Expression",
            json!({ "Expression": "2+3", "AssignToVariable": "x", "ClearVariable": "True" })
        )
        .1
    );
    assert!(!add(&mut s, "Write To Output", json!({ "OutputVariable": "x" })).1);
    let (text, err) = add(&mut s, "Expression", json!({ "Expresion": "1" }));
    assert!(err && text.contains("no parameter"), "{text}");
    let (text, _) = tool(&mut s, "check_method", json!({ "method": m }));
    assert!(text.starts_with("MM4 should open"), "{text}");
    let (text, _) = tool(&mut s, "simulate_method", json!({ "method": m }));
    assert!(
        text.contains("output: 5") && text.contains("Completed"),
        "{text}"
    );
    let (text, err) = tool(&mut s, "save_method", json!({ "method": m }));
    assert!(!err, "{text}");
    assert!(ws.join("Methods/t.met").is_file());
    assert!(
        tool(&mut s, "save_method", json!({ "method": m })).1,
        "must not overwrite silently"
    );
    let (_, err) = tool(
        &mut s,
        "save_method",
        json!({ "method": m, "path": "../escape.met" }),
    );
    assert!(err);
    let _ = std::fs::remove_dir_all(&ws);
}

fn copy(from: &std::path::Path, to: &std::path::Path) {
    let _ = std::fs::create_dir_all(to);
    for e in std::fs::read_dir(from).into_iter().flatten().flatten() {
        let p = e.path();
        let t = to.join(e.file_name());
        if p.is_dir() {
            copy(&p, &t);
        } else {
            let _ = std::fs::copy(&p, &t);
        }
    }
}
