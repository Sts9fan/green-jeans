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

/// LO491 as MM4 sees it on its own PC: the workspace plus its ProgramData
/// (where the DDX tip boxes are defined).
fn lo491_instrument(d: &Data) -> Option<Instrument> {
    Some(Instrument::read_with(&d.lo491, &[program_data()?]).0)
}

#[test]
fn lo491_methods_fit_lo491_except_the_96st_one() {
    let Some(d) = data() else {
        return eprintln!("skipped: no workspaces");
    };
    let Some(inst) = lo491_instrument(&d) else {
        return;
    };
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
                            && (f.name == "Waste" || f.name == "96 DeepWell Plate"))
                        || f.what == "uses labware"),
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
    let Some(inst) = lo491_instrument(&d) else {
        return;
    };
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

fn program_data() -> Option<PathBuf> {
    let d = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../target/1.4.9557.23773 Q1.26/LO491");
    d.join("DDX.TipboxType.config").is_file().then_some(d)
}

#[test]
fn labware_is_matched_by_id_as_mm4_does() {
    // MM4 refused IMCStips_1mL (27 Nov 2026) for exactly these three, by id.
    let Some(d) = data() else { return };
    let Some(m) = method(&d.lo491, "IMCStips_1mL.met") else {
        return;
    };
    let (inst, _) = Instrument::read(&d.lo491);
    let found = compat::check(&m, &d.lo491, &inst, &d.catalog);
    let mut missing: Vec<&str> = found
        .iter()
        .filter(|f| f.what == "labware" && f.level == Level::Error)
        .map(|f| f.name.as_str())
        .collect();
    missing.sort_unstable();
    assert_eq!(missing, vec!["96 DeepWell Plate", "DDX-96-1250F", "Waste"]);
    // The steps that use them are marked: Load/Eject Tips use the tip box.
    let tips: Vec<Option<usize>> = found
        .iter()
        .filter(|f| f.what == "uses labware" && f.name == "IMCStips")
        .map(|f| f.step)
        .collect();
    assert_eq!(tips, vec![Some(8), Some(77)]);

    // With LO491's ProgramData (DDX tip boxes) only the other two remain.
    let Some(pd) = program_data() else { return };
    let (inst, _) = Instrument::read_with(&d.lo491, &[pd]);
    let found = compat::check(&m, &d.lo491, &inst, &d.catalog);
    assert!(!found.iter().any(|f| f.name == "DDX-96-1250F"));
    assert!(found.iter().any(|f| f.name == "Waste"));
}

#[test]
fn a_labware_swap_uses_the_workspace_definition() {
    let Some(d) = data() else { return };
    let Some(m) = method(&d.lo491, "IMCStips_1mL.met") else {
        return;
    };
    let (inst, _) = Instrument::read(&d.lo491);
    let fixes = compat::Fixes {
        labware: vec![("Waste".into(), "Tip Waste".into())],
        ..compat::Fixes::default()
    };
    let (fixed, changes) = compat::apply(&m, &inst, &fixes);
    assert_eq!(changes.len(), 1);
    let found = compat::check(&fixed, &d.lo491, &inst, &d.catalog);
    assert!(!found
        .iter()
        .any(|f| f.name == "Waste" || f.name == "Waste_01"));
    // As LO491's own methods write Tip Waste: all-zero id, category Waste.
    let xml = fixed.to_xml();
    assert!(xml.contains(r#"name="LabwareName" value="Tip Waste""#));
    assert!(xml.contains("00000000-0000-0000-0000-000000000000"));
}

#[test]
fn a_liquid_waste_swapped_for_a_plate_becomes_a_plate() {
    // IMCStips_1mL only dispenses into "Waste_01", so it's a liquid waste:
    // a deep-well plate stands in for it, and its category must follow.
    let Some(d) = data() else { return };
    let Some(m) = method(&d.lo491, "IMCStips_1mL.met") else {
        return;
    };
    let (inst, _) = Instrument::read(&d.lo491);
    let fixes = compat::Fixes {
        labware: vec![
            ("Waste".into(), "96 Well NUNC DWP Round".into()),
            ("96 DeepWell Plate".into(), "96 Well NUNC DWP Round".into()),
        ],
        ..compat::Fixes::default()
    };
    let (fixed, _) = compat::apply(&m, &inst, &fixes);
    let found = compat::check(&fixed, &d.lo491, &inst, &d.catalog);
    assert!(!found
        .iter()
        .any(|f| f.what == "labware" && f.name != "DDX-96-1250F"));
    let xml = fixed.to_xml();
    let at = xml.find(r#"name="Name" value="Waste_01""#).unwrap_or(0);
    // Name, BarcodeId, LabwareName, LabwareId, Category follow in that order.
    let element = &xml[at..(at + 600).min(xml.len())];
    assert!(
        element.contains(r#"name="Category" value="Plate""#),
        "{element}"
    );
    assert!(element.contains("c0a8f196-4caa-43fa-be2d-013c672934e8"));
    assert_eq!(fixed.steps, m.steps);
}

#[test]
fn a_disabled_tool_counts_as_missing() {
    // MM4, 27 Nov 2026: a method opens with its head enabled, and not with it
    // disabled (which also hides its command menu).
    let base =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../test-workspaces/LO491 gj 96SV");
    let Some(d) = data() else { return };
    if !base.is_dir() {
        return;
    }
    let off = std::env::temp_dir().join(format!("gj-96sv-off-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&off);
    if mm4_format::edit::change_component(
        &base,
        "Lynx",
        "96SV",
        &[("Enabled".into(), "false".into())],
        Some(&off),
    )
    .is_err()
    {
        return;
    }
    for (copy, expect_tool_errors) in [(&base, false), (&off, true)] {
        let Ok(ws) = Workspace::read(copy) else {
            return;
        };
        let Some(m) = method(&ws, "IMCStips_1mL gj fixed.met") else {
            return;
        };
        let (inst, _) = Instrument::read(&ws);
        let found = compat::check(&m, &ws, &inst, &d.catalog);
        let tool_errors = found
            .iter()
            .any(|f| f.what == "tool" && f.level == Level::Error);
        assert_eq!(
            tool_errors,
            expect_tool_errors,
            "{}: {:?}",
            copy.display(),
            errors(&found)
        );
        if !expect_tool_errors {
            assert!(errors(&found).is_empty(), "{:?}", errors(&found));
        }
    }
    let _ = std::fs::remove_dir_all(&off);
}

#[test]
fn a_plate_named_by_label_is_not_a_location() {
    // LO111 "96 Bead Clean Up with Reservoirs": Move Plate(Gripper) _source "gDNA"
    // with no _sourceByLocation picks up the plate labelled gDNA (at Loc_04).
    let d = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../target/LO111 MagTool");
    let Ok(ws) = Workspace::read(&d) else { return };
    let Some(m) = method(&ws, "96 Bead Clean Up with Reservoirs.met") else {
        return;
    };
    let Some(data) = data() else { return };
    let (inst, _) = Instrument::read(&ws);
    let found = compat::check(&m, &ws, &inst, &data.catalog);
    assert!(
        !found.iter().any(|f| f.what == "location"
            && ["gDNA", "EB tips", "ethanol tips1", "ethanoltips2"].contains(&f.name.as_str())),
        "{found:?}"
    );
}

/// Apply every offered fix (with the first choice) until none is left.
fn fix_all(
    m: &Method,
    ws: &Workspace,
    inst: &Instrument,
    catalog: &CommandCatalog,
) -> (Method, usize) {
    let mut m = m.clone();
    let mut applied = 0;
    for _ in 0..50 {
        let found = compat::check(&m, ws, inst, catalog);
        let Some(f) = found.iter().find(|f| f.fix.is_some()) else {
            break;
        };
        let Some(fix) = &f.fix else { break };
        let choice = f.available.first().map(String::as_str);
        let Ok((fixed, _)) = compat::apply_fix(&m, inst, fix, choice) else {
            break;
        };
        if fixed == m {
            break;
        }
        m = fixed;
        applied += 1;
    }
    (m, applied)
}

#[test]
fn offered_fixes_clear_what_they_fix() {
    let Some(d) = data() else { return };
    let Some(inst) = lo491_instrument(&d) else {
        return;
    };
    // D1-6: the disabled End If is enabled.
    if let Some(m) = method(&d.lo491, "Day 1/D1-6.met") {
        let (fixed, n) = fix_all(&m, &d.lo491, &inst, &d.catalog);
        assert_eq!(n, 1);
        assert!(errors(&compat::check(&fixed, &d.lo491, &inst, &d.catalog)).is_empty());
    }
    // KA TEST from theta_bench with a moved location: renamed to one that exists.
    if let Some(mut m) = method(&d.bench, "KA TEST.met") {
        for s in &mut m.steps {
            for p in &mut s.parameters {
                if p.key == "_source" {
                    p.value = Some(Value::Text("Loc_99".into()));
                }
            }
        }
        let (fixed, n) = fix_all(&m, &d.lo491, &inst, &d.catalog);
        assert!(n >= 1);
        let left = compat::check(&fixed, &d.lo491, &inst, &d.catalog);
        assert!(!left.iter().any(|f| f.what == "location"), "{left:?}");
    }
    // IMCStips (LO491's original, written for a 96ST head): labware swapped;
    // only the head (a config change) remains.
    if let Some(m) = method(&d.lo491, "IMCStips_1mL.met") {
        let (fixed, n) = fix_all(&m, &d.lo491, &inst, &d.catalog);
        assert!(n >= 2);
        let left = errors(&compat::check(&fixed, &d.lo491, &inst, &d.catalog))
            .into_iter()
            .filter(|f| f.what != "tool")
            .count();
        assert_eq!(left, 0);
    }
}

#[test]
fn settings_no_real_step_has_are_flagged() {
    // IMCStips moved from 96ST to 96SV keeps heightVariable /
    // columnOffsetVariable, which no real Aspirate(96SV) has (27 Nov 2026).
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let (Ok(lo491), Ok(lo111)) = (
        Workspace::read(&root.join("target/MethodManager4/Workspaces/LO491")),
        Workspace::read(&root.join("target/LO111 MagTool")),
    ) else {
        return;
    };
    let templates = mm4_format::templates::Templates::learn([&lo491, &lo111]);
    let Some(m) = method(&lo491, "IMCStips_1mL.met") else {
        return;
    };
    // Real methods: nothing unusual.
    assert!(compat::unusual_parameters(&m, &lo491, &templates).is_empty());
    let (moved, _) =
        mm4_format::templates::use_tool(&m, &lo491, &templates, "Lynx", "96ST", "96SV");
    let found = compat::unusual_parameters(&moved, &lo491, &templates);
    assert!(
        found.iter().any(|f| f.name.contains("heightVariable")
            && moved.steps[f.step.unwrap_or(0)].command_name == "Aspirate(96SV)"),
        "{found:?}"
    );
}
