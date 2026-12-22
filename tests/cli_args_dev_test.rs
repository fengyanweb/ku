#[path = "support/bounded_process.rs"]
pub mod bounded_process;
use bounded_process::{run_bounded, OutputLimits};
use std::{fs, process::Command, time::Duration};

#[test]
fn forwarded_arguments_remain_distinct() {
    let path = std::env::temp_dir().join(format!("ku-argv-test-{}", std::process::id()));
    fs::create_dir(&path).unwrap();
    let run = |args: &[&str]| {
        let r = run_bounded(
            Command::new(env!("CARGO_BIN_EXE_ku"))
                .current_dir(&path)
                .args(args),
            Duration::from_secs(6),
            OutputLimits::new(65536, 131072),
        )
        .unwrap();
        assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
        assert!(r.stderr.is_empty());
        String::from_utf8(r.stdout).unwrap().replace("\r\n", "\n")
    };
    run(&["init", "-t", "cli"]);
    assert!(run(&["run"]).contains("Ku CLI tool"));
    let forwarded = [
        "",
        "采访 字幕.srt",
        "🙂",
        "-1500",
        r#"C:\with space\literal"quote"#,
        "--shift",
        "--shift",
        "--",
        "--version",
        "--help",
    ];
    for invocation in [vec!["run", "--"], vec!["run", "src/main.ku", "--"]] {
        let args = [invocation.as_slice(), &forwarded].concat();
        assert_eq!(run(&args), forwarded.join("\n") + "\n");
    }
    fs::remove_dir_all(path).unwrap();
}
