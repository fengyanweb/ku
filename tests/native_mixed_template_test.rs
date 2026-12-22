#[path = "support/bounded_process.rs"]
pub mod bounded_process;

#[test]
fn numeric_operands_in_checked_templates_render_in_source_order() {
    use bounded_process::{run_bounded, OutputLimits};
    use std::{fs, process::Command, time::Duration};
    let root = std::env::temp_dir().join(format!("ku-mixed-text-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let entry = root.join("main.ku");
    fs::write(&entry, include_str!("../examples/template_string.ku")).unwrap();
    let run = |cmd: &mut Command| {
        let r = run_bounded(
            cmd.current_dir(&root),
            Duration::from_secs(50),
            OutputLimits::new(65536, 131072),
        )
        .unwrap();
        assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
        String::from_utf8(r.stdout).unwrap().replace("\r\n", "\n")
    };
    let tool = env!("CARGO_BIN_EXE_ku");
    let native = root.join(if cfg!(windows) { "app.exe" } else { "app" });
    let expected = run(Command::new(tool).args(["run", "main.ku"]));
    assert_eq!(expected, "Hello Ku\nscore 100 points\nprice $9.5\n");
    run(Command::new(tool)
        .args(["build", "--release", "main.ku", "-o"])
        .arg(&native));
    assert_eq!(run(&mut Command::new(native)), expected);
    fs::remove_dir_all(root).unwrap();
}
