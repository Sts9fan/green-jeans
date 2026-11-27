//! Method/workspace mismatches on our own data (skipped when it's absent;
//! set GJ_WORKSPACES to point somewhere else).

use mm4_format::catalog::CommandCatalog;
use mm4_format::compat::{self, Level};
use mm4_format::instrument::Instrument;
use mm4_format::{Method, Value, Workspace};
use std::path::PathBuf;

fn dir() -> Option<PathBuf> {
    let d = std::env::var_os("GJ_WORKSPACES")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../../target/MethodManager4/Workspaces")
        });
    d.join("LO491").is_dir().then_some(d)
}

struct Data {
    lo491: Workspace,
    bench: Workspace,
    catalog: CommandCatalog,
}

fn data() -> Option<Data> {
    let d = dir()?;
    let lo491 = Workspace::read(&d.join("LO491")).ok()?;
    let bench = Workspace::read(&d.join("theta_bench")).ok()?;
    let demo = Workspace::read(&d.join("theta_demo")).ok()?;
    let catalog = CommandCatalog::from_workspaces([&lo491, &bench, &demo]);
    Some(Data {
        lo491,
        bench,
        catalog,
    })
}

fn method(ws: &Workspace, name: &str) -> Option<Method> {
    ws.methods
        .iter()
        .find(|m| m.path.to_string_lossy() == name)
        .and_then(|m| m.method.as_ref().ok().cloned())
}

fn errors(f: &[compat::Finding]) -> Vec<&compat::Finding> {
    f.iter().filter(|f| f.level == Level::Error).collect()
}

#[test]
fn lo491_methods_fit_lo491_except_the_96st_one() {
    let Some(d) = data() else {
        return eprintln!("skipped: no workspaces");
    };
    let (inst, _) = Instrument::read(&d.lo491);
    for mf in d.lo491.methods.iter().filter(|m| !m.archived) {
        let Ok(m) = &mf.method else { continue };
        let found = compat::check(m, &d.lo491, &inst, &d.catalog);
        let errs = errors(&found);
        if mf.path.to_string_lossy() == "IMCStips_1mL.met" {
            // Written for a Lynx with a 96ST head (LO491's Lynx.config has only VVP96),
            // with two labware types LO491 doesn't define.
            assert!(
                !errs.is_empty()
                    && errs.iter().all(|f| (f.what == "tool" && f.name == "96ST")
                        || (f.what == "labware"
                            && (f.name == "Waste" || f.name == "96 DeepWell Plate"))),
                "{errs:?}"
            );
        } else if mf.path.to_string_lossy() == "Day 1/D1-6.met" {
            // Its If at step 32 is enabled but the End If at step 52 is disabled:
            // the pattern that makes MM4 stop (check 09).
            assert!(
                errs.len() == 1 && errs[0].what == "block" && errs[0].step == Some(32),
                "{errs:?}"
            );
        } else {
            assert!(errs.is_empty(), "{}: {errs:?}", mf.path.display());
        }
    }
}

#[test]
fn a_lynx_method_in_a_workspace_without_a_lynx() {
    let Some(d) = data() else { return };
    let Some(m) = method(&d.bench, "KA TEST.met") else {
        return;
    };
    let (inst, _) = Instrument::read(&d.bench);
    let found = compat::check(&m, &d.bench, &inst, &d.catalog);
    let devices = found
        .iter()
        .filter(|f| f.level == Level::Error && f.what == "device")
        .count();
    assert_eq!(devices, 5, "{found:?}"); // four steps and the worktable layout
}

#[test]
fn a_different_lynx_id_is_fixed_automatically() {
    let Some(d) = data() else { return };
    let Some(mut m) = method(&d.lo491, "KA Test.met") else {
        return;
    };
    let lynx = "2776287b-aaeb-4fcc-9481-c994542e4ade";
    let other = "11111111-2222-4333-8444-555555555555"; // another instrument's Lynx
    for s in m
        .steps
        .iter_mut()
        .filter(|s| s.device_id.eq_ignore_ascii_case(lynx))
    {
        s.device_id = other.into();
    }
    let (inst, _) = Instrument::read(&d.lo491);
    let before = compat::check(&m, &d.lo491, &inst, &d.catalog);
    assert!(!errors(&before).is_empty());
    assert!(before.iter().any(|f| f.message.contains("fixable")));

    let fixes = compat::automatic_fixes(&m, &d.lo491, &d.catalog);
    assert_eq!(fixes.devices, vec![(other.to_owned(), lynx.to_owned())]);
    let (fixed, changes) = compat::apply(&m, &inst, &fixes);
    assert!(!changes.is_empty());
    assert!(errors(&compat::check(&fixed, &d.lo491, &inst, &d.catalog)).is_empty());
    // The fixed copy is a valid method file.
    assert!(Method::parse(&fixed.to_xml()).is_ok());
}

#[test]
fn a_missing_location_is_reported_and_renamed() {
    let Some(d) = data() else { return };
    let Some(mut m) = method(&d.bench, "KA TEST.met") else {
        return;
    };
    // Check it against LO491, where it has a Lynx, with one location changed.
    for s in &mut m.steps {
        for p in &mut s.parameters {
            if p.key == "_source" {
                p.value = Some(Value::Text("Loc_99".into()));
            }
        }
    }
    let (inst, _) = Instrument::read(&d.lo491);
    let found = compat::check(&m, &d.lo491, &inst, &d.catalog);
    let loc: Vec<_> = errors(&found)
        .into_iter()
        .filter(|f| f.what == "location")
        .collect();
    assert_eq!(loc.len(), 1);
    assert_eq!(loc[0].name, "Loc_99");
    assert!(loc[0].available.iter().any(|a| a == "Loc_07"));

    let fixes = compat::Fixes {
        renames: vec![("Loc_99".into(), "Loc_07".into())],
        ..compat::Fixes::default()
    };
    let (fixed, _) = compat::apply(&m, &inst, &fixes);
    let after = compat::check(&fixed, &d.lo491, &inst, &d.catalog);
    assert!(!after.iter().any(|f| f.what == "location"));
}
