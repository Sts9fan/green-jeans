//! Green Jeans desktop app.
//!
//! `green-jeans [WORKSPACE] [--program-data DIR] [--method PATH] [--step N]
//! [--fix-heads] [--view steps|text|worktable] [--lynx COMPONENT] [--mm4 HOST[:PORT]]
//! [--screenshot OUT.bmp]`: open a workspace (and a method and step) at start;
//! `--screenshot` saves an image of the window and closes, for checking the UI.

#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod agent;
mod app;
mod lynx;
mod mm4panel;
mod model;
mod theme;
mod worktable;

/// What to open at start, from the command line.
#[derive(Default)]
pub struct Start {
    pub workspace: Option<String>,
    pub program_data: Option<String>,
    pub method: Option<String>,
    pub step: Option<usize>,
    pub screenshot: Option<std::path::PathBuf>,
    /// Run one prompt through Claude Code with green-jeans, print what
    /// happens, and exit (no window).
    pub agent_run: Option<String>,
    /// Open with the agent panel showing.
    pub show_agent: bool,
    /// Open the missing-heads window for the method at start.
    pub fix_heads: bool,
    /// Start on this view: steps, text or worktable.
    pub view: Option<String>,
    /// Start in the Lynx builder (with this component picked, if given).
    pub lynx: Option<String>,
    /// Show the MM4 status panel for HOST[:PORT] and check it.
    pub mm4: Option<String>,
}

fn parse_args() -> Start {
    let mut s = Start::default();
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--program-data" => s.program_data = args.next(),
            "--method" => s.method = args.next(),
            "--step" => s.step = args.next().and_then(|n| n.parse().ok()),
            "--screenshot" => s.screenshot = args.next().map(Into::into),
            "--agent-run" => s.agent_run = args.next(),
            "--agent" => s.show_agent = true,
            "--fix-heads" => s.fix_heads = true,
            "--view" => s.view = args.next(),
            "--lynx" => s.lynx = Some(args.next().unwrap_or_default()),
            "--mm4" => s.mm4 = args.next(),
            _ => s.workspace = Some(a),
        }
    }
    s
}

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("Green Jeans")
            .with_inner_size([1400.0, 860.0]),
        ..Default::default()
    };
    let start = parse_args();
    if let Some(prompt) = &start.agent_run {
        if let Err(e) = agent_run(&start, prompt) {
            eprintln!("green-jeans: {e}");
            std::process::exit(1);
        }
        return Ok(());
    }
    eframe::run_native(
        "Green Jeans",
        options,
        Box::new(move |cc| {
            theme::apply(&cc.egui_ctx);
            Ok(Box::new(app::GreenJeans::new(start)))
        }),
    )
}

/// `--agent-run`: the agent panel without the window, for testing and scripts.
/// Only green-jeans tools are allowed; anything else the agent asks for is refused.
fn agent_run(start: &Start, prompt: &str) -> Result<(), String> {
    use agent::{Agent, FromAgent, McpSetup};
    let ws = std::path::PathBuf::from(
        start
            .workspace
            .as_deref()
            .ok_or("give the workspace folder")?,
    );
    let program =
        agent::find_program("claude-agent-acp").ok_or("claude-agent-acp isn't installed")?;
    let gj = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(|d| d.join("gj")))
        .filter(|p| p.is_file())
        .or_else(|| agent::find_program("gj"))
        .ok_or("gj isn't installed")?;
    let draft_dir = std::env::temp_dir().join(format!("green-jeans-drafts-{}", std::process::id()));
    let setup = McpSetup {
        gj,
        workspace: ws.clone(),
        program_data: start.program_data.as_ref().map(Into::into),
        learn_from: ws.parent().map(std::path::Path::to_path_buf),
        draft_dir: draft_dir.clone(),
    };
    let agent = Agent::start(&program, &[], &ws, &setup, || {})?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(900);
    let mut sent = false;
    let mut text = String::new();
    loop {
        if std::time::Instant::now() > deadline {
            return Err("timed out".into());
        }
        let Ok(e) = agent.events.recv_timeout(std::time::Duration::from_secs(1)) else {
            continue;
        };
        match e {
            FromAgent::Ready { agent: name } => {
                println!("[ready] {name}");
                if !sent {
                    agent.prompt(prompt)?;
                    sent = true;
                }
            }
            FromAgent::Text(t) => text.push_str(&t),
            FromAgent::Thought(_) => {}
            FromAgent::Tool { title, status, .. } => {
                if !title.is_empty() || !status.is_empty() {
                    println!("[tool] {title} {status}");
                }
            }
            FromAgent::Permission {
                request,
                title,
                options,
            } => {
                let ours = title.contains("green-jeans") || title.contains("green_jeans");
                let wanted = if ours { "allow_once" } else { "reject_once" };
                let pick = options
                    .iter()
                    .find(|o| o.2 == wanted)
                    .or_else(|| options.first());
                println!(
                    "[permission] {title} -> {}",
                    if ours { "allowed" } else { "refused" }
                );
                agent.answer(&request, pick.map(|o| o.0.as_str()))?;
            }
            FromAgent::TurnEnded(reason) => {
                println!("[agent]\n{text}\n[turn ended: {reason}]");
                break;
            }
            FromAgent::Error(e) => println!("[error] {e}"),
            FromAgent::Exited(tail) => return Err(format!("the agent exited: {tail}")),
        }
    }
    let mut drafts: Vec<_> = std::fs::read_dir(&draft_dir)
        .map(|r| {
            r.flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|x| x == "met"))
                .collect()
        })
        .unwrap_or_default();
    drafts.sort();
    for d in drafts {
        println!("[draft] {}", d.display());
    }
    Ok(())
}
