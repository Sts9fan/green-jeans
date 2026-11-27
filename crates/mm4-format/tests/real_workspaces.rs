//! Reads every workspace in the project's `target/` folder (our own MM4 data).
//! The data isn't part of this repository, so the test skips when it's absent;
//! set `GJ_WORKSPACES` to point it somewhere else.

use mm4_format::Workspace;
use std::path::PathBuf;

fn workspaces_dir() -> Option<PathBuf> {
    let dir = std::env::var_os("GJ_WORKSPACES")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../../target/MethodManager4/Workspaces")
        });
    dir.is_dir().then_some(dir)
}

#[test]
fn every_real_method_reads() -> Result<(), Box<dyn std::error::Error>> {
    let Some(dir) = workspaces_dir() else {
        eprintln!("skipped: no MM4 workspaces found (set GJ_WORKSPACES)");
        return Ok(());
    };
    let mut failures = Vec::new();
    let (mut methods, mut steps) = (0, 0);
    let mut folders: Vec<_> = std::fs::read_dir(&dir)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.join("Workspace.config").is_file())
        .collect();
    folders.sort();
    assert!(!folders.is_empty(), "no workspaces in {}", dir.display());

    for folder in folders {
        let ws = Workspace::read(&folder)?;
        assert!(!ws.devices.is_empty(), "{} has no devices", ws.name);
        for mf in &ws.methods {
            match &mf.method {
                Ok(m) => {
                    // Writing a method and reading it back gives the same method.
                    match mm4_format::Method::parse(&m.to_xml()) {
                        Ok(again) if &again == m => {}
                        Ok(_) => failures
                            .push(format!("{}: changed when written back", mf.path.display())),
                        Err(e) => failures.push(format!(
                            "{}: written copy unreadable: {e}",
                            mf.path.display()
                        )),
                    }
                    methods += 1;
                    steps += m.steps.len();
                    for s in &m.steps {
                        assert!(
                            !s.command().is_empty(),
                            "{}: empty command",
                            mf.path.display()
                        );
                    }
                }
                Err(e) => failures.push(format!("{}: {e}", mf.path.display())),
            }
        }
    }
    assert!(
        failures.is_empty(),
        "methods that failed:\n{}",
        failures.join("\n")
    );
    eprintln!("read {methods} methods with {steps} steps");
    Ok(())
}
