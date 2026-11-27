//! Each rule in notes/runner-semantics.md, on small hand-made methods.

use mm4_format::method::Parameter;
use mm4_format::{Method, Step, Value, Workspace};
use mm4_runner::sim::{ScriptedHost, SimClock, SimDevices};
use mm4_runner::{EventKind, Outcome, Report, Runner, Variables};

const START: f64 = 1_792_413_947.0; // 10/19/2026 12:45:47

fn step(command: &str, params: &[(&str, &str)]) -> Step {
    Step {
        device_id: "05fb9ae8-0bef-44ae-939d-9bcda4238c84".into(),
        command_id: String::new(),
        command_name: command.into(),
        enabled: true,
        estimate_time: None,
        parameters: params
            .iter()
            .map(|(k, v)| Parameter {
                key: (*k).into(),
                value: Some(Value::Text((*v).into())),
            })
            .collect(),
        other: Vec::new(),
    }
}

fn method(steps: Vec<Step>) -> Method {
    Method {
        name: String::new(),
        description: String::new(),
        steps,
        worktable_resource_maps: Vec::new(),
        sub_method_only: false,
        user_permission: false,
        plate_index: None,
        plate_name: String::new(),
        schedule_id: String::new(),
        uses_links: None,
        has_complete_worktable: None,
        email: None,
        other: Vec::new(),
    }
}

fn workspace(methods: Vec<(&str, Method)>) -> Workspace {
    Workspace {
        folder: "ws".into(),
        name: "test".into(),
        devices: Vec::new(),
        variables: vec![("wsVar".into(), "from workspace".into())],
        settings: Vec::new(),
        worktables: Vec::new(),
        methods: methods
            .into_iter()
            .map(|(p, m)| mm4_format::workspace::MethodFile {
                path: p.into(),
                archived: false,
                method: Ok(m),
            })
            .collect(),
    }
}

fn run_in(ws: &Workspace, m: &Method, host: &mut ScriptedHost) -> (Report, Vec<String>) {
    let mut devices = SimDevices::default();
    let mut clock = SimClock::starting_at(START);
    let report =
        Runner::new(ws, &mut devices, host).run("test", m, Variables::default(), &mut clock);
    (report, devices.calls)
}

fn run(m: &Method) -> Report {
    run_in(&workspace(Vec::new()), m, &mut ScriptedHost::default()).0
}

fn var<'r>(r: &'r Report, name: &str) -> Option<&'r str> {
    r.vars.get(name)
}

fn expr(value: &str, var: &str, clear: bool) -> Step {
    step(
        "Expression",
        &[
            ("Expression", value),
            ("AssignToVariable", var),
            ("ClearVariable", if clear { "True" } else { "False" }),
        ],
    )
}

fn cond(command: &str, var: &str, op: &str, value: &str) -> Step {
    step(
        command,
        &[
            ("VariableName", var),
            ("VariableValue", value),
            ("Operator", op),
            ("UseValueVariable", "False"),
        ],
    )
}

#[test]
fn expressions_set_and_add() {
    let r = run(&method(vec![
        expr("1", "tipCount", true),
        expr("1", "tipCount", false),
        expr("1", "tipCount", false),
        expr("(#tipCount#*8.5)+15", "vol", true),
        expr("1", "fresh", false),
    ]));
    assert_eq!(r.outcome, Outcome::Completed);
    assert_eq!(var(&r, "tipCount"), Some("3"));
    assert_eq!(var(&r, "vol"), Some("40.5"));
    assert_eq!(var(&r, "fresh"), Some("1"));
}

#[test]
fn string_builder_formats() {
    let r = run(&method(vec![
        expr("7", "tipCount", true),
        step(
            "String Builder",
            &[
                ("Expression", "300NF_#tipCount,D2#"),
                ("AssignToVariable", "tipBox"),
            ],
        ),
        step(
            "String Builder",
            &[("Expression", "#wsVar#!"), ("AssignToVariable", "w")],
        ),
    ]));
    assert_eq!(var(&r, "tipBox"), Some("300NF_07"));
    assert_eq!(var(&r, "w"), Some("from workspace!"));
}

#[test]
fn if_else_if_else_picks_one_branch() {
    for (input, expected) in [("PCR1", "a"), ("exo", "b"), ("other", "c")] {
        let mut host = ScriptedHost::default();
        host.answer("step", input);
        let m = method(vec![
            step(
                "User Input",
                &[("VariableName", "step"), ("UserPrompt", "Which step?")],
            ),
            cond("If", "step", "Matches", "PCR1"),
            step(
                "String Builder",
                &[("Expression", "a"), ("AssignToVariable", "out")],
            ),
            cond("Else If", "step", "Matches", "EXO"),
            step(
                "String Builder",
                &[("Expression", "b"), ("AssignToVariable", "out")],
            ),
            step("Else", &[]),
            step(
                "String Builder",
                &[("Expression", "c"), ("AssignToVariable", "out")],
            ),
            step("End If", &[]),
        ]);
        let (r, _) = run_in(&workspace(Vec::new()), &m, &mut host);
        assert_eq!(var(&r, "out"), Some(expected), "{input}");
    }
}

#[test]
fn begins_with_and_numbers() {
    let m = method(vec![
        step(
            "String Builder",
            &[("Expression", "Yes"), ("AssignToVariable", "bool")],
        ),
        expr("9", "n", true),
        cond("If", "bool", "BeginsWith", "y"),
        step(
            "String Builder",
            &[("Expression", "yes"), ("AssignToVariable", "a")],
        ),
        step("End If", &[]),
        // 9 > 15 as text would be true; as numbers it's false.
        cond("If", "n", ">", "15"),
        step(
            "String Builder",
            &[("Expression", "big"), ("AssignToVariable", "b")],
        ),
        step("End If", &[]),
    ]);
    let r = run(&m);
    assert_eq!(var(&r, "a"), Some("yes"));
    assert_eq!(var(&r, "b"), None);
}

#[test]
fn loop_runs_until_condition_with_counter_from_one() {
    // Begin Loop loopCounter = 1 … Loop Until loopCounter > plateNum: plateNum passes.
    let r = run(&method(vec![
        expr("3", "plateNum", true),
        expr("0", "passes", true),
        step(
            "Begin Loop",
            &[("VariableName", "loopCounter"), ("VariableValue", "1")],
        ),
        expr("1", "passes", false),
        step(
            "Loop Until",
            &[
                ("VariableName", "loopCounter"),
                ("Operator", ">"),
                ("UseValueVariable", "True"),
                ("ValueVariable", "plateNum"),
                ("StepSize", "1"),
            ],
        ),
    ]));
    assert_eq!(r.outcome, Outcome::Completed);
    assert_eq!(var(&r, "passes"), Some("3"));
    assert_eq!(var(&r, "loopCounter"), Some("4"));
}

#[test]
fn break_leaves_the_loop() {
    let r = run(&method(vec![
        step(
            "Begin Loop",
            &[("VariableName", "i"), ("VariableValue", "0")],
        ),
        cond("If", "i", "==", "2"),
        step("Break", &[]),
        step("End If", &[]),
        expr("1", "seen", false),
        cond("Loop Until", "i", "==", "10"),
        step(
            "String Builder",
            &[("Expression", "after"), ("AssignToVariable", "done")],
        ),
    ]));
    assert_eq!(var(&r, "seen"), Some("2"));
    assert_eq!(var(&r, "done"), Some("after"));
}

#[test]
fn go_to_step_counts_from_zero() {
    // 0: counter=0  1: counter+=1  2: If counter<3  3: Go To 1  4: End If
    let r = run(&method(vec![
        expr("0", "counter", true),
        expr("1", "counter", false),
        cond("If", "counter", "<", "3"),
        step("Go To Step", &[("TargetStep", "1")]),
        step("End If", &[]),
    ]));
    assert_eq!(r.outcome, Outcome::Completed);
    assert_eq!(var(&r, "counter"), Some("3"));
}

#[test]
fn list_parser_and_builder() {
    let r = run(&method(vec![
        step(
            "String Builder",
            &[
                ("Expression", ",Loc_19,Loc_20,Loc_25"),
                ("AssignToVariable", "locList"),
            ],
        ),
        expr("1", "loopCounter", true),
        step(
            "ListParser",
            &[
                ("ListVariable", "locList"),
                ("Delimiter", ","),
                ("ParsingOption", "0"),
                ("ListIndex", "0"),
                ("SelectionVariableName", "loopCounter"),
                ("OutputVariable", "activePlate"),
            ],
        ),
        step(
            "ListParser",
            &[
                ("ListVariable", "locList"),
                ("Delimiter", ","),
                ("ParsingOption", "3"),
                ("OutputVariable", "count"),
            ],
        ),
        step(
            "ListBuilder",
            &[
                ("ListVariable", "times"),
                ("Delimiter", ","),
                ("NewElement", "a"),
                ("Action", "0"),
            ],
        ),
        step(
            "ListBuilder",
            &[
                ("ListVariable", "times"),
                ("Delimiter", ","),
                ("NewElement", "b"),
                ("Action", "0"),
            ],
        ),
    ]));
    assert_eq!(r.outcome, Outcome::Completed);
    assert_eq!(var(&r, "activePlate"), Some("Loc_19"));
    assert_eq!(var(&r, "count"), Some("4"));
    assert_eq!(var(&r, "times"), Some("a,b"));
}

#[test]
fn wait_and_timestamps_use_the_clock() {
    let r = run(&method(vec![
        step("TimeStamp", &[("VariableName", "timeStamp")]),
        step("Wait", &[("Duration", "900")]),
        step(
            "Wait",
            &[("Duration", "1000"), ("TimestampVariable", "timeStamp")],
        ),
    ]));
    // As MM4 stores it (check 06, 27 Nov 2026).
    assert_eq!(
        var(&r, "timeStamp"),
        Some("TimeStamp;10/19/2026 12:45:47.000")
    );
    // 900 s, then only 100 s more to reach 1000 s after the stamp.
    let end = r.events.last().map(|e| e.at);
    assert_eq!(end, Some(1000.0));
}

#[test]
fn stop_exit_and_abort_end_the_method() {
    let r = run(&method(vec![step("Stop", &[]), expr("1", "x", true)]));
    assert_eq!(r.outcome, Outcome::Stopped { position: 0 });
    assert_eq!(var(&r, "x"), None);

    let r = run(&method(vec![
        step("Exit method", &[]),
        expr("1", "x", true),
    ]));
    assert_eq!(r.outcome, Outcome::Completed);
    assert_eq!(var(&r, "x"), None);

    let r = run(&method(vec![step(
        "Abort Method",
        &[("Message", "Not enough tips")],
    )]));
    assert_eq!(
        r.outcome,
        Outcome::Aborted {
            position: 0,
            message: "Not enough tips".into()
        }
    );
}

#[test]
fn device_steps_go_to_devices_and_disabled_steps_are_skipped() {
    let mut off = step("Dispense(VVP96)", &[]);
    off.enabled = false;
    let mut timed = step("Aspirate(VVP96)", &[("A01.volume", "100")]);
    timed.estimate_time = Some(12.0);
    let m = method(vec![timed, off, step("Method Shake On(BioShake_Q1)", &[])]);
    let (r, calls) = run_in(&workspace(Vec::new()), &m, &mut ScriptedHost::default());
    assert_eq!(r.outcome, Outcome::Completed);
    assert_eq!(
        calls,
        vec!["VVP96: Aspirate", "BioShake_Q1: Method Shake On"]
    );
    assert_eq!(r.events.last().map(|e| e.at), Some(12.0));
    let started: Vec<usize> = r
        .events
        .iter()
        .filter_map(|e| match e.kind {
            EventKind::CommandStarted { position, .. } => Some(position),
            _ => None,
        })
        .collect();
    assert_eq!(started, vec![0, 2]);
}

#[test]
fn run_sub_runs_another_method_with_shared_variables() {
    let sub = method(vec![expr("5", "fromSub", true)]);
    let ws = workspace(vec![("Pooling Methods/Mix Samples.met", sub)]);
    let main = method(vec![
        step(
            "Run Sub",
            &[
                ("Filename", "Pooling Methods\\Mix Samples.met"),
                ("WaitForExecution", "True"),
            ],
        ),
        expr("#fromSub#+1", "after", true),
    ]);
    let (r, _) = run_in(&ws, &main, &mut ScriptedHost::default());
    assert_eq!(r.outcome, Outcome::Completed);
    assert_eq!(var(&r, "after"), Some("6"));
}

#[test]
fn failures_are_reported_not_panics() {
    // Unknown variable.
    let r = run(&method(vec![expr("#nope#+1", "x", true)]));
    assert!(matches!(r.outcome, Outcome::Failed { position: 0, .. }));
    // Broken block structure.
    let r = run(&method(vec![cond("If", "x", "==", "1")]));
    assert!(matches!(r.outcome, Outcome::Failed { .. }));
    // A method that loops forever hits the step limit.
    let r = run(&method(vec![step("Go To Step", &[("TargetStep", "0")])]));
    assert!(matches!(&r.outcome, Outcome::Failed { error, .. } if error.contains("loop forever")));
    // Go To past the end.
    let r = run(&method(vec![step("Go To Step", &[("TargetStep", "5")])]));
    assert!(matches!(r.outcome, Outcome::Failed { .. }));
    // Unsupported variants say so.
    let r = run(&method(vec![step(
        "ListBuilder",
        &[("ListVariable", "l"), ("Delimiter", ","), ("Action", "2")],
    )]));
    assert!(
        matches!(&r.outcome, Outcome::Failed { error, .. } if error.contains("not supported yet"))
    );
    // Missing answer.
    let r = run(&method(vec![step(
        "User Input",
        &[("VariableName", "q"), ("UserPrompt", "?")],
    )]));
    assert!(matches!(r.outcome, Outcome::Failed { .. }));
}

#[test]
fn a_device_command_named_wait_goes_to_the_device() {
    let mut ws = workspace(Vec::new());
    ws.devices = vec![
        mm4_format::Device {
            name: "Logic".into(),
            id: "05fb9ae8-0bef-44ae-939d-9bcda4238c84".into(),
            class_id: String::new(),
            class_name: "Core".into(),
            device_type: String::new(),
        },
        mm4_format::Device {
            name: "thetaTemp-1".into(),
            id: "CB6C17C3-FFBF-49F3-870F-83748F24A4AD".into(),
            class_id: String::new(),
            class_name: "theta ODM".into(),
            device_type: String::new(),
        },
    ];
    let mut theta_wait = step("Wait", &[]);
    theta_wait.device_id = "cb6c17c3-ffbf-49f3-870f-83748f24a4ad".into();
    let m = method(vec![theta_wait, step("Wait", &[("Duration", "5")])]);
    let (r, calls) = run_in(&ws, &m, &mut ScriptedHost::default());
    assert_eq!(r.outcome, Outcome::Completed);
    assert_eq!(calls, vec!["thetaTemp-1: Wait"]);
    assert_eq!(r.events.last().map(|e| e.at), Some(5.0));
}

#[test]
fn list_builder_inserts_like_mm4() {
    // MM4 check 08: "a,b", insert X at position 1 -> "a,X,b".
    let r = run(&method(vec![
        step(
            "String Builder",
            &[("Expression", "a,b"), ("AssignToVariable", "l")],
        ),
        step(
            "ListBuilder",
            &[
                ("ListVariable", "l"),
                ("Delimiter", ","),
                ("NewElement", "X"),
                ("InsertIndex", "1"),
                ("Action", "1"),
            ],
        ),
    ]));
    assert_eq!(r.outcome, Outcome::Completed);
    assert_eq!(var(&r, "l"), Some("a,X,b"));
}

#[test]
fn write_to_output_with_a_variable_writes_only_the_value() {
    // In every MM4 check log the Output text is dropped when a variable is given.
    let r = run(&method(vec![
        step(
            "String Builder",
            &[("Expression", "passes=3"), ("AssignToVariable", "result")],
        ),
        step(
            "Write To Output",
            &[("OutputVariable", "result"), ("Output", "GJ01 loop:")],
        ),
        step("Write To Output", &[("Output", "plain text")]),
    ]));
    let outputs: Vec<String> = r
        .events
        .iter()
        .filter_map(|e| match &e.kind {
            EventKind::Output { text } => Some(text.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(outputs, vec!["passes=3", "plain text"]);
}
