//! `gj make-checks`: small MM4 methods that each test one rule the runner
//! assumes. Run them in MM4, then compare MM4's results with ours.

use mm4_format::catalog::CommandCatalog;
use mm4_format::method::{EmailSettings, Parameter, Secret};
use mm4_format::{Method, Step, Value, Workspace};
use mm4_runner::sim::{ScriptedHost, SimClock, SimDevices};
use mm4_runner::time::parse_timestamp;
use mm4_runner::{EventKind, Outcome, Runner, Variables};
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(clap::Args)]
pub struct Args {
    /// The workspace the checks will run in (its Core device id is used).
    workspace: PathBuf,
    /// Folder to write the check methods into.
    #[arg(long)]
    out: PathBuf,
    /// Write only this check (by number, e.g. 1).
    #[arg(long)]
    only: Option<usize>,
    /// Workspaces whose methods supply MM4's command ids (default: the
    /// workspace's parent folder, i.e. every workspace next to it).
    #[arg(long = "learn-from")]
    learn_from: Vec<PathBuf>,
}

/// One parameter value.
enum P {
    S(&'static str),
    B(bool),
    I(i32),
    D(f64),
    Null,
}

struct Builder<'c> {
    core: String,
    catalog: &'c CommandCatalog,
    /// Commands the catalog has no id for.
    missing: Vec<String>,
    steps: Vec<Step>,
}

impl Builder<'_> {
    /// MM4's id for a Core command, learned from existing methods.
    fn id(&mut self, command: &str) -> String {
        match self.catalog.id("Core", command) {
            Some(id) => id.to_owned(),
            None => {
                self.missing.push(command.to_owned());
                String::new()
            }
        }
    }

    fn add(&mut self, command: &str, params: &[(&str, P)], vid: bool) -> &mut Self {
        let id = self.id(command);
        let mut parameters: Vec<Parameter> = params
            .iter()
            .map(|(k, v)| Parameter {
                key: (*k).into(),
                value: match v {
                    P::S(s) => Some(Value::Text((*s).into())),
                    P::B(b) => Some(Value::Bool(*b)),
                    P::I(i) => Some(Value::Int32(*i)),
                    P::D(d) => Some(Value::Double(*d)),
                    P::Null => None,
                },
            })
            .collect();
        if vid {
            parameters.push(Parameter {
                key: "VID".into(),
                value: Some(Value::Guid(id.clone())),
            });
        }
        self.steps.push(Step {
            device_id: self.core.clone(),
            command_id: id,
            command_name: command.into(),
            enabled: true,
            estimate_time: None,
            parameters,
            other: Vec::new(),
        });
        self
    }

    fn disable_last(&mut self) -> &mut Self {
        if let Some(s) = self.steps.last_mut() {
            s.enabled = false;
        }
        self
    }

    fn expr(&mut self, var: &'static str, e: &'static str, clear: bool) -> &mut Self {
        self.add(
            "Expression",
            &[
                ("Expression", P::S(e)),
                ("AssignToVariable", P::S(var)),
                ("ClearVariable", P::B(clear)),
            ],
            true,
        )
    }

    fn text(&mut self, var: &'static str, t: &'static str) -> &mut Self {
        self.add(
            "String Builder",
            &[
                ("Expression", P::S(t)),
                ("AssignToVariable", P::S(var)),
                ("ClearVariable", P::B(true)),
            ],
            true,
        )
    }

    fn cond(
        &mut self,
        command: &str,
        var: &'static str,
        op: &'static str,
        value: &'static str,
    ) -> &mut Self {
        let mut params = vec![
            ("VariableName", P::S(var)),
            ("VariableValue", P::S(value)),
            ("Operator", P::S(op)),
            ("UseValueVariable", P::B(false)),
            ("ValueVariable", P::S("")),
        ];
        if command == "Else If" {
            params.push(("GotoLabel", P::Null));
        }
        self.add(command, &params, true)
    }

    fn plain(&mut self, command: &str) -> &mut Self {
        self.add(command, &[], true)
    }

    fn begin_loop(&mut self, var: &'static str, start: &'static str) -> &mut Self {
        self.add(
            "Begin Loop",
            &[
                ("VariableName", P::S(var)),
                ("VariableValue", P::S(start)),
                ("VariableValueVariable", P::S("")),
            ],
            true,
        )
    }

    fn loop_until(
        &mut self,
        var: &'static str,
        op: &'static str,
        value: &'static str,
    ) -> &mut Self {
        self.add(
            "Loop Until",
            &[
                ("VariableName", P::S(var)),
                ("VariableValue", P::S(value)),
                ("Operator", P::S(op)),
                ("UseValueVariable", P::B(false)),
                ("ValueVariable", P::S("")),
                ("StepSize", P::I(1)),
            ],
            true,
        )
    }

    fn go_to(&mut self, target: i32) -> &mut Self {
        self.add(
            "Go To Step",
            &[
                ("TargetStep", P::I(target)),
                ("TargetStepVariable", P::S("")),
            ],
            false,
        )
    }

    fn timestamp(&mut self, var: &'static str) -> &mut Self {
        self.add(
            "TimeStamp",
            &[
                ("VariableName", P::S(var)),
                ("UseCustomFormat", P::B(false)),
                ("CustomFormat", P::Null),
                ("CustomFormatVar", P::Null),
            ],
            true,
        )
    }

    fn wait(&mut self, seconds: f64, since: &'static str) -> &mut Self {
        self.add(
            "Wait",
            &[
                ("Duration", P::D(seconds)),
                ("DurationVariable", P::S("")),
                ("TimestampVariable", P::S(since)),
            ],
            true,
        )
    }

    fn list_parse(
        &mut self,
        list: &'static str,
        option: i32,
        index: i32,
        sel: &'static str,
        out: &'static str,
    ) -> &mut Self {
        self.add(
            "ListParser",
            &[
                ("ListVariable", P::S(list)),
                ("Delimiter", P::S(",")),
                ("ParsingOption", P::I(option)),
                ("BeginsWith", P::S("")),
                ("ListIndex", P::I(index)),
                ("SelectionVariableName", P::S(sel)),
                ("OutputVariable", P::S(out)),
                ("FailMethodOnError", P::B(false)),
            ],
            false,
        )
    }

    /// Write `#result#` to the log under this check's label.
    fn report(&mut self, label: &'static str, result: &'static str) -> &mut Self {
        self.text("result", result).add(
            "Write To Output",
            &[
                ("OutputVariable", P::S("result")),
                ("Output", P::S(label)),
                ("ShowAsError", P::B(false)),
            ],
            true,
        )
    }
}

struct Check {
    file: &'static str,
    question: &'static str,
    method: Method,
}

/// A method with the root settings MM4 1.4.9557 writes for a new method
/// (as in theta_bench's "theta 6", saved by that version).
fn method(steps: Vec<Step>, description: &str) -> Method {
    Method {
        name: String::new(),
        description: description.into(),
        steps,
        worktable_resource_maps: Vec::new(),
        sub_method_only: false,
        user_permission: false,
        plate_index: Some(-1),
        plate_name: String::new(),
        schedule_id: String::new(),
        uses_links: Some(false),
        has_complete_worktable: Some(false),
        email: Some(EmailSettings {
            send: false,
            use_global_settings: true,
            sender: String::new(),
            smtp_server: String::new(),
            smtp_port: Some(587),
            smtp_user: String::new(),
            smtp_password: Secret::default(),
            smtp_enable_ssl: true,
            recipients: String::new(),
            in_test_mode: false,
            on_start: false,
            on_pause_or_error: false,
            on_finish: false,
        }),
        other: Vec::new(),
    }
}

fn checks(core: &str, catalog: &CommandCatalog) -> Result<Vec<Check>, String> {
    let mut out = Vec::new();
    let mut missing = Vec::new();
    let mut add = |file: &'static str, question: &'static str, build: &dyn Fn(&mut Builder)| {
        let mut b = Builder {
            core: core.into(),
            catalog,
            missing: Vec::new(),
            steps: Vec::new(),
        };
        build(&mut b);
        missing.extend(b.missing);
        out.push(Check {
            file,
            question,
            method: method(b.steps, question),
        });
    };

    add(
        "GJ check 01 loop counting.met",
        "Loop from 1 until counter > 3: how many passes, and the counter after?",
        &|b| {
            b.expr("passes", "0", true)
                .begin_loop("i", "1")
                .expr("passes", "1", false)
                .loop_until("i", ">", "3")
                .report("GJ01 loop:", "passes=#passes# i=#i#");
        },
    );
    add(
        "GJ check 02 matches case.met",
        "Do Matches and BeginsWith ignore case?",
        &|b| {
            b.text("s", "Yes")
                .text("m", "case-sensitive")
                .text("bw", "case-sensitive")
                .cond("If", "s", "Matches", "yes")
                .text("m", "ignores case")
                .plain("End If")
                .cond("If", "s", "BeginsWith", "y")
                .text("bw", "ignores case")
                .plain("End If")
                .report("GJ02 case:", "Matches #m#, BeginsWith #bw#");
        },
    );
    add(
        "GJ check 03 go to step numbering.met",
        "Go To Step 4: is 4 counted from 0 or from 1?",
        &|b| {
            // 0 a, 1 b, 2 Go To 4, 3 a = ran, 4 b = ran
            b.text("a", "skipped")
                .text("b", "skipped")
                .go_to(4)
                .text("a", "ran")
                .text("b", "ran")
                .report("GJ03 goto:", "position 3 #a#, position 4 #b#");
        },
    );
    add(
        "GJ check 04 expression adds.met",
        "Expression with Clear Variable off: does it add?",
        &|b| {
            b.expr("t", "1", true)
                .expr("t", "1", false)
                .expr("t", "5", false)
                .report("GJ04 add:", "t=#t#");
        },
    );
    add(
        "GJ check 05 number display.met",
        "How are calculated numbers shown?",
        &|b| {
            b.expr("x", "113*1.13", true)
                .expr("y", "10/4", true)
                .expr("z", "2/3", true)
                .expr("w", "(4*8.5)+15", true)
                .report(
                    "GJ05 numbers:",
                    "113*1.13=#x# 10/4=#y# 2/3=#z# (4*8.5)+15=#w#",
                );
        },
    );
    add(
        "GJ check 06 timestamp format.met",
        "What does TimeStamp store?",
        &|b| {
            b.timestamp("ts").report("GJ06 timestamp:", "#ts#");
        },
    );
    add(
        "GJ check 07 list parser.met",
        "ListParser: counting from 0 or 1, and what does option 3 count?",
        &|b| {
            b.text("l", ",a,b,c")
                .expr("i", "1", true)
                .list_parse("l", 0, 0, "i", "e")
                .list_parse("l", 0, 2, "", "e2")
                .list_parse("l", 3, 0, "", "n")
                .report(
                    "GJ07 list:",
                    "element(i=1)=#e# element(ListIndex 2)=#e2# count=#n#",
                );
        },
    );
    add(
        "GJ check 08 list builder action 1.met",
        "What does ListBuilder action 1 do?",
        &|b| {
            b.text("l", "a,b")
                .add(
                    "ListBuilder",
                    &[
                        ("ListVariable", P::S("l")),
                        ("Delimiter", P::S(",")),
                        ("NewElement", P::S("X")),
                        ("NewElementVariable", P::S("")),
                        ("InsertIndex", P::I(1)),
                        ("InsertIndexVariable", P::S("")),
                        ("Action", P::I(1)),
                    ],
                    true,
                )
                .report("GJ08 listbuilder:", "#l#");
        },
    );
    add(
        "GJ check 09 disabled End If.met",
        "An If whose End If is disabled: where does the block end?",
        &|b| {
            b.expr("x", "0", true)
                .text("y", "not run")
                .cond("If", "x", "==", "1")
                .text("y", "if body ran")
                .plain("End If")
                .disable_last()
                .text("z", "after End If ran")
                .report("GJ09 disabled End If:", "y=#y# z=#z#");
        },
    );
    add(
        "GJ check 10 disabled If pair.met",
        "An If and its End If both disabled: does the body run?",
        &|b| {
            b.expr("x", "0", true)
                .text("y", "not run")
                .cond("If", "x", "==", "1")
                .disable_last()
                .text("y", "body ran")
                .plain("End If")
                .disable_last()
                .report("GJ10 disabled pair:", "y=#y#");
        },
    );
    add(
        "GJ check 11 unset variable.met",
        "Using a variable that was never set: error, or empty?",
        &|b| {
            b.report("GJ11 unset:", "[#neverSet#]");
        },
    );
    add(
        "GJ check 12 wait since timestamp.met",
        "Wait 10 s since a time stamp, after already waiting 5 s: 5 s more or 10?",
        &|b| {
            b.timestamp("t0")
                .wait(5.0, "")
                .wait(10.0, "t0")
                .timestamp("t1")
                .report("GJ12 wait:", "start #t0# end #t1#");
        },
    );
    add(
        "GJ check 13 break.met",
        "Break inside a loop: does it leave the loop?",
        &|b| {
            b.expr("seen", "0", true)
                .begin_loop("i", "0")
                .cond("If", "i", "==", "2")
                .plain("Break")
                .plain("End If")
                .expr("seen", "1", false)
                .loop_until("i", "==", "10")
                .report("GJ13 break:", "seen=#seen# i=#i#");
        },
    );
    add(
        "GJ check 14 number compare.met",
        "Is 9 > 15 compared as numbers or as text?",
        &|b| {
            b.expr("n", "9", true)
                .text("r", "as numbers (9 is not > 15)")
                .cond("If", "n", ">", "15")
                .text("r", "as text (\"9\" > \"15\")")
                .plain("End If")
                .report("GJ14 compare:", "#r#");
        },
    );
    if !missing.is_empty() {
        missing.sort();
        missing.dedup();
        return Err(format!(
            "no MM4 command id known for: {} (no existing method uses them)",
            missing.join(", ")
        ));
    }
    Ok(out)
}

/// What our runner says each check writes, or how it fails.
fn predict(ws: &Workspace, check: &Check) -> String {
    let mut devices = SimDevices::default();
    let mut host = ScriptedHost::default();
    let mut clock = SimClock::starting_at(parse_timestamp("01/05/2026 09:00:00").unwrap_or(0.0));
    let report = Runner::new(ws, &mut devices, &mut host).run(
        check.file,
        &check.method,
        Variables::default(),
        &mut clock,
    );
    let outputs: Vec<String> = report
        .events
        .iter()
        .filter_map(|e| match &e.kind {
            EventKind::Output { text } => Some(text.clone()),
            _ => None,
        })
        .collect();
    match report.outcome {
        Outcome::Completed => outputs.join("; "),
        Outcome::Failed { position, error } => format!("fails at step {position}: {error}"),
        other => format!("{other:?}"),
    }
}

pub fn make(args: &Args) -> Result<ExitCode, Box<dyn std::error::Error>> {
    let ws = Workspace::read(&args.workspace)?;
    let core = ws
        .devices
        .iter()
        .find(|d| d.class_name == "Core")
        .ok_or_else(|| format!("{} has no Core device", ws.name))?;
    let mut folders = Vec::new();
    let sources = if args.learn_from.is_empty() {
        vec![args
            .workspace
            .parent()
            .map(PathBuf::from)
            .unwrap_or_else(|| args.workspace.clone())]
    } else {
        args.learn_from.clone()
    };
    for f in &sources {
        crate::find_workspaces(f, 0, &mut folders)?;
    }
    let learned: Vec<Workspace> = folders
        .iter()
        .filter_map(|f| Workspace::read(f).ok())
        .collect();
    let catalog = CommandCatalog::from_workspaces(&learned);
    println!(
        "learned {} command ids from {} workspaces",
        catalog.len(),
        learned.len()
    );
    std::fs::create_dir_all(&args.out)?;
    let mut table =
        String::from("| Check | Question | gj predicts | MM4 says |\n|---|---|---|---|\n");
    for (n, check) in checks(&core.id, &catalog)?.into_iter().enumerate() {
        if args.only.is_some_and(|only| only != n + 1) {
            continue;
        }
        // Each check must be readable by our own reader before MM4 sees it.
        let bytes = check.method.to_bytes();
        Method::parse(&mm4_format::text::decode(&bytes)?)?;
        std::fs::write(args.out.join(check.file), &bytes)?;
        let prediction = predict(&ws, &check).replace('|', "\\|");
        table.push_str(&format!(
            "| {} | {} | {} | |\n",
            check.file.trim_end_matches(".met"),
            check.question,
            prediction
        ));
        println!("wrote {}", check.file);
    }
    let readme = format!(
        "# MM4 checks for the Green Jeans runner\n\n\
         Each method tests one rule the runner assumes (see notes/runner-semantics.md).\n\
         They use only MM4's own commands: no hardware moves.\n\n\
         ## Running them\n\n\
         1. Copy the `.met` files into `C:\\MethodManager4\\Workspaces\\{ws}\\Methods` in the VM.\n\
         2. Open the {ws} workspace and run each check in Test mode.\n\
         3. Each one writes a line starting `GJ` to the output. Note it in the table, or\n\
            send the new `.log` files from the workspace's `Output` folder.\n\n\
         Check 11 may stop with an error: that is the answer to its question.\n\n\
         ## Results\n\n{table}",
        ws = ws.name
    );
    std::fs::write(args.out.join("README.md"), readme)?;
    println!("wrote README.md with gj's predictions");
    Ok(ExitCode::SUCCESS)
}
