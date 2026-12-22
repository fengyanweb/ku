use ku::cli::check_source;
#[path = "support/bounded_process.rs"]
pub mod bounded_process;

#[test]
fn top_level_functions_do_not_capture_callers_and_request_defaults_are_strings() {
    let root = std::env::temp_dir().join(format!("ku-http-map-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let code = r#"
import http from "std.http"
fn leaf(): str { body = "inner" return body }
fn helper(body: str): str { return body + leaf() }
fn route(req:HttpRequest):HttpResponse {
    return http.text(helper(req.query.get_or("k", "fallback")))
}
fn main():null! {
    app=http.service()
    app.get("/",route)
    return ok(null)
}
"#;
    check_source("local.ku", code).unwrap();
    std::fs::write(root.join("demo.ku"), code).unwrap();
    let result = bounded_process::run_bounded(
        std::process::Command::new(env!("CARGO_BIN_EXE_ku"))
            .current_dir(&root)
            .args(["build", "--release", "-o", "demo", "demo.ku"]),
        std::time::Duration::from_secs(60),
        bounded_process::OutputLimits::new(100_000, 200_000),
    )
    .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    std::fs::remove_dir_all(root).unwrap();
}
