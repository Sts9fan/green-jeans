//! theta ODM steps run through the real runner on simulated modules.

use mm4_format::method::Parameter;
use mm4_format::{Device, Method, Step, Value, Workspace};
use mm4_runner::sim::{ScriptedHost, SimClock, SimDevices};
use mm4_runner::{EventKind, Outcome, Report, Runner, Variables};
use theta_odm::{Product, SimModule, SimSettings, ThetaDevices};

const CORE: &str = "05fb9ae8-0bef-44ae-939d-9bcda4238c84";
const TEMP: &str = "cb6c17c3-ffbf-49f3-870f-83748f24a4ad";
const SHAKER: &str = "e0f43512-34ad-4cbe-aa2b-20e158dfe3bc";

fn device(name: &str, id: &str, class: &str) -> Device {
    Device {
        name: name.into(),
        id: id.into(),
        class_id: String::new(),
        class_name: class.into(),
        device_type: String::new(),
    }
}

fn workspace() -> Workspace {
    Workspace {
        folder: "ws".into(),
        name: "test".into(),
        devices: vec![
            device("Logic", CORE, "Core"),
            device("thetaTemp-1", TEMP, "theta ODM"),
            device("thetaShake HT 3K-1", SHAKER, "theta ODM"),
        ],
        variables: Vec::new(),
        settings: Vec::new(),
        worktables: Vec::new(),
        methods: Vec::new(),
    }
}

fn step(device: &str, command: &str, params: &[(&str, Value)]) -> Step {
    Step {
        device_id: device.into(),
        command_id: String::new(),
        command_name: command.into(),
        enabled: true,
        estimate_time: None,
        parameters: params
            .iter()
            .map(|(k, v)| Parameter {
                key: (*k).into(),
                value: Some(v.clone()),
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

fn d(v: f64) -> Value {
    Value::Double(v)
}
fn i(v: i32) -> Value {
    Value::Int32(v)
}
fn b(v: bool) -> Value {
    Value::Bool(v)
}

fn module(model: &str) -> Box<SimModule> {
    let product = Product::from_model(model).unwrap_or(Product {
        family: theta_odm::product::Family::Temp,
        model: model.into(),
        max_rpm: None,
    });
    Box::new(SimModule::new(product, SimSettings::default(), 0.0))
}

fn run(m: &Method) -> Report {
    let ws = workspace();
    let mut others = SimDevices::default();
    let mut theta = ThetaDevices::new(&mut others)
        .with_module("thetaTemp-1", module("thetaTemp"))
        .with_module("thetaShake HT 3K-1", module("thetaShake HT 3K"));
    let mut host = ScriptedHost::default();
    let mut clock = SimClock::starting_at(0.0);
    Runner::new(&ws, &mut theta, &mut host).run("t", m, Variables::default(), &mut clock)
}

fn end(r: &Report) -> f64 {
    r.events.last().map(|e| e.at).unwrap_or(-1.0)
}

fn notes(r: &Report) -> Vec<String> {
    r.events
        .iter()
        .filter_map(|e| match &e.kind {
            EventKind::Note { text } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn temperature_timing_matches_our_mm4_log() {
    // theta_bench test1: 50 °C then a 30 s hold took 74.9 s; back to 23 °C took 74.0 s.
    let r = run(&method(vec![
        step(
            TEMP,
            "Temperature",
            &[
                ("_setpointC", d(50.0)),
                ("_mode", i(1)),
                ("_holdSeconds", i(30)),
            ],
        ),
        step(TEMP, "Temperature", &[("_setpointC", d(23.0))]),
    ]));
    assert_eq!(r.outcome, Outcome::Completed);
    let n = notes(&r);
    assert!(
        n.contains(&"[thetaTemp-1.Temperature.thetaTemp-1] Time to complete: 75 s.".to_string()),
        "{n:?}"
    );
    assert!(
        n.contains(&"[thetaTemp-1.Temperature.thetaTemp-1] Time to complete: 74 s.".to_string()),
        "{n:?}"
    );
}

#[test]
fn start_and_keep_going_then_wait() {
    let r = run(&method(vec![
        step(
            TEMP,
            "Temperature",
            &[("_setpointC", d(40.0)), ("_mode", i(2))],
        ),
        step(CORE, "Comment", &[]),
        step(TEMP, "Wait", &[]),
        step(TEMP, "Read telemetry", &[]),
    ]));
    assert_eq!(r.outcome, Outcome::Completed);
    // 17 °C at 0.6 °C/s, within 0.5 °C: 28 s with one-second checks.
    assert_eq!(end(&r), 28.0);
    let temp = r.vars.get("theta_thetaTemp_1_temp_c").map(str::to_owned);
    assert_eq!(temp.as_deref(), Some("39.8"));
    assert_eq!(r.vars.get("theta_thetaTemp_1_temp_state"), Some("heating"));
    assert_eq!(r.vars.get("theta_thetaTemp_1_status"), Some("ok"));
}

#[test]
fn shaking_needs_the_clamp_closed() {
    let shake = || {
        step(
            SHAKER,
            "Shake",
            &[("_rpm", i(2000)), ("_seconds", i(30)), ("_rampS", i(5))],
        )
    };
    let r = run(&method(vec![shake()]));
    assert!(matches!(&r.outcome, Outcome::Failed { error, .. } if error.contains("clamp is open")));
    assert_eq!(r.vars.get("theta_thetaShake_HT_3K_1_status"), Some("error"));

    let r = run(&method(vec![
        step(SHAKER, "Clamp", &[]),
        shake(),
        step(SHAKER, "Make safe", &[]),
    ]));
    assert_eq!(r.outcome, Outcome::Completed);
    // 5 s up, 30 s at speed, 5 s down.
    assert_eq!(end(&r), 40.0);
}

#[test]
fn ranges_and_capabilities_are_checked() {
    let r = run(&method(vec![step(
        TEMP,
        "Shake",
        &[("_rpm", i(1000)), ("_seconds", i(10))],
    )]));
    assert!(matches!(&r.outcome, Outcome::Failed { .. }));

    let r = run(&method(vec![
        step(SHAKER, "Clamp", &[]),
        step(SHAKER, "Shake", &[("_rpm", i(4000)), ("_seconds", i(10))]),
    ]));
    assert!(matches!(&r.outcome, Outcome::Failed { error, .. } if error.contains("200–3000 rpm")));

    let r = run(&method(vec![step(
        TEMP,
        "Temperature",
        &[("_setpointC", d(30.0)), ("_mode", i(7))],
    )]));
    assert!(
        matches!(&r.outcome, Outcome::Failed { error, .. } if error.contains("not supported yet"))
    );
}

#[test]
fn temperature_switches_off_when_the_method_ends() {
    let r = run(&method(vec![step(
        TEMP,
        "Temperature",
        &[
            ("_setpointC", d(30.0)),
            ("_mode", i(2)),
            ("_offAtEnd", b(true)),
        ],
    )]));
    assert!(notes(&r)
        .iter()
        .any(|n| n == "thetaTemp-1: temperature off (method ended)"));

    let r = run(&method(vec![step(
        TEMP,
        "Temperature",
        &[
            ("_setpointC", d(30.0)),
            ("_mode", i(2)),
            ("_offAtEnd", b(false)),
        ],
    )]));
    assert!(!notes(&r).iter().any(|n| n.contains("temperature off")));
}

#[test]
fn other_devices_still_reach_the_fallback() {
    let r = run(&method(vec![step(
        "99999999-0000-0000-0000-000000000000",
        "Aspirate(VVP96)",
        &[],
    )]));
    assert_eq!(r.outcome, Outcome::Completed);
    assert!(notes(&r).iter().any(|n| n.starts_with("VVP96: Aspirate")));
}
