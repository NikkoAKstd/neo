//! Runs the Python tests of the `neo_tools` module (no daemon involved):
//! `tests/neo_tools_module.py`. Skipped, with a note, without `python3`.

use std::path::Path;
use std::process::Command;

#[test]
fn neo_tools_module_python_tests() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let module = dir.join("src/daemon/neo_tools.py");
    let tests = dir.join("tests/neo_tools_module.py");
    let out = match Command::new("python3")
        .arg("-I")
        .arg(&tests)
        .arg(&module)
        .output()
    {
        Ok(o) => o,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("python3 not found: neo_tools module tests skipped");
            return;
        }
        Err(e) => panic!("cannot run python3: {e}"),
    };
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stdout}\n{stderr}");
    // The script prints `<n> passed`: the count must not shrink silently (it was 8 when this was written).
    let passed: usize = stdout
        .split_whitespace()
        .collect::<Vec<_>>()
        .windows(2)
        .find(|w| w[1] == "passed")
        .and_then(|w| w[0].parse().ok())
        .unwrap_or(0);
    assert!(passed >= 8, "{stdout}");
}
