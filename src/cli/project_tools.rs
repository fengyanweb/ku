//! Project-only commands. Discovery never follows links or descends into the
//! package cache. Tests use the actual "run" entry, each in a fresh process.
use super::*;
use crate::token::TokenKind;

const FILE_LIMIT: usize = 10_000;

fn discover(
    root: &Path,
    cache: Option<&Path>,
    depth: usize,
    test: bool,
    seen: &mut usize,
    paths: &mut Vec<PathBuf>,
) -> io::Result<()> {
    if depth > 32 {
        return Err(io::Error::other("project directory depth exceeds 32"));
    }
    let ty = fs::symlink_metadata(root)?;
    if !path_is_plain_directory(root) || ty.is_symlink() {
        return Err(io::Error::other("expected a non-linked project directory"));
    }
    // A project can configure a visible cache below its source tree. A nested
    // package also has its own dependencies and test entry points.
    if cache.is_some_and(|cache| root.starts_with(cache))
        || root.join(package::MANIFEST_FILE).try_exists()?
    {
        return Ok(());
    }
    for entry in fs::read_dir(root)? {
        *seen += 1;
        if *seen > FILE_LIMIT {
            return Err(io::Error::other(
                "too many project entries; specify one .ku file",
            ));
        }
        let entry = entry?;
        let name = entry.file_name();
        let filename = name.to_string_lossy();
        if filename.starts_with('.') || matches!(filename.as_ref(), "node_modules" | "target") {
            continue;
        }
        let ty = entry.file_type()?;
        if ty.is_dir() && path_is_plain_directory(&entry.path()) {
            discover(&entry.path(), cache, depth + 1, test, seen, paths)?;
        } else if ty.is_file() && filename.ends_with(if test { "_test.ku" } else { ".ku" }) {
            paths.push(entry.path());
        }
    }
    Ok(())
}

fn discover_project(test: bool, root_path: &Path) -> KuResult<Vec<PathBuf>> {
    let project = package_context_from_path(root_path)?;
    // Match the actual directory spelling on case-insensitive volumes. Resolve
    // only after checking every component: canonicalization alone hides links.
    let directory = |relative: &str| -> KuResult<Option<PathBuf>> {
        let mut path = project.package_dir.clone();
        for component in Path::new(relative).components() {
            path.push(component);
            if !path_is_plain_directory(&path) {
                if matches!(fs::symlink_metadata(&path), Err(e) if e.kind() == io::ErrorKind::NotFound)
                {
                    return Ok(None);
                }
                return Err(KuError::message(format!(
                    "expected a non-linked project directory: {}",
                    path.display()
                )));
            }
        }
        fs::canonicalize(&path)
            .map(Some)
            .map_err(|e| KuError::message(format!("{}: {e}", path.display())))
    };
    let root = project
        .manifest
        .root
        .as_deref()
        .unwrap_or(package::DEFAULT_IMPORT_ROOT);
    let source = directory(root)?
        .ok_or_else(|| KuError::message(format!("missing project directory: {root}")))?;
    let tests = directory("tests")?;
    let cache = directory(
        project
            .manifest
            .cache
            .as_deref()
            .unwrap_or(package::DEFAULT_CACHE_DIR),
    )?;
    let mut files = Vec::new();
    let mut seen = 0;
    let mut visit = |path: &Path| {
        discover(path, cache.as_deref(), 0, test, &mut seen, &mut files)
            .map_err(|e| KuError::message(format!("{}: {e}", path.display())))
    };
    if !tests
        .as_ref()
        .is_some_and(|tests| source.starts_with(tests))
    {
        visit(&source)?;
    }
    if let Some(tests) = tests {
        visit(&tests)?;
    }
    files.sort();
    Ok(files)
}

fn indent(source: &str) -> KuResult<String> {
    let tokens = Lexer::new(source).lex()?;
    let mut iter = tokens.iter().peekable();
    let mut depth = 0usize;
    let mut offset = 0;
    let mut out = String::with_capacity(source.len());
    for (index, line) in source.split_inclusive('\n').enumerate() {
        let code = line.trim_start_matches([' ', '\t']);
        let leading = line.len() - code.len();
        // A comment or a continued string before the first token is opaque.
        // Do not interpret braces in the text of these lines.
        if iter.peek().is_some_and(|t| {
            t.span.start.line == index + 1
                && t.span.start.offset == offset + leading
                && !code.trim().is_empty()
        }) {
            // The editor outdents all leading closes, including "} }".
            let closes = code
                .bytes()
                .take_while(|b| matches!(b, b' ' | b'\t' | b'}'))
                .filter(|&b| b == b'}')
                .count();
            let level = depth.saturating_sub(closes);
            if level > 128 {
                return Err(KuError::message("format nesting exceeds 128"));
            }
            out.push_str(&"    ".repeat(level));
            out.push_str(code);
        } else {
            out.push_str(line);
        }
        while let Some(t) = iter.next_if(|t| t.span.start.line == index + 1) {
            match t.kind {
                TokenKind::LBrace => depth += 1,
                TokenKind::RBrace => {
                    depth = depth
                        .checked_sub(1)
                        .ok_or_else(|| KuError::parse("unmatched }", t.span))?
                }
                _ => {}
            }
        }
        if out.len() as u64 > MAX_SOURCE_BYTES {
            return Err(KuError::message("formatted source exceeds size limit"));
        }
        offset += line.len();
    }
    // The outer parser treats interpolations as opaque tokens. Use the
    // compiler's bounded expression parser while preserving input fill slots.
    for (index, token) in tokens.iter().enumerate() {
        if let TokenKind::TemplateString(raw) = &token.kind {
            // Only a direct input call can consume a fill template. The
            // callee or argument may be grouped in additional parentheses.
            if raw.contains("${")
                && matches!(tokens[index + 1].kind, TokenKind::RParen)
                && matches!(
                    tokens[..index].iter().rev().map(|t| &t.kind)
                        .find(|kind| !matches!(kind, TokenKind::LParen | TokenKind::RParen)),
                    Some(TokenKind::Ident(name)) if name == input::NAME
                )
            {
                let mut arg = Expr::new(
                    ExprKind::Literal(Literal::TemplateString(raw.clone())),
                    token.span,
                );
                input::prepare_argument(&mut arg);
                if matches!(arg.kind, ExprKind::Literal(Literal::InputTemplate(_))) {
                    continue;
                }
            }
            crate::interpreter::visit_template_capture_expressions(raw, token.span, |_| Ok(()))
                .map_err(|err| KuError::parse(err.message, token.span))?;
        }
    }
    if out != source {
        let after = Lexer::new(&out).lex()?;
        if tokens
            .iter()
            .map(|t| &t.kind)
            .ne(after.iter().map(|t| &t.kind))
        {
            return Err(KuError::message(
                "formatting would change tokens; file left intact",
            ));
        }
    }
    // Equal token streams can still be syntactically invalid. Parse the
    // original positions, even for --check or an already-indented file.
    Parser::new(tokens).parse_program()?;
    Ok(out)
}

struct PendingFormat {
    stage: LinkOutputStaging,
    original: [u8; 32],
}

fn prepare_format(path: &Path, check: bool, pending: &mut Vec<PendingFormat>) -> KuResult<bool> {
    let source = read_ku_path(path)?;
    let output =
        indent(&source).map_err(|e| KuError::message(e.diagnostic(&path_string(path), &source)))?;
    if output == source {
        return Ok(true);
    }
    if check {
        eprintln!("needs formatting: {}", path.display());
        return Ok(false);
    }
    let io_failure = |e: io::Error| KuError::message(format!("format {}: {e}", path.display()));
    let permissions = fs::metadata(path).map_err(io_failure)?.permissions();
    if permissions.readonly() {
        return Err(KuError::message(format!(
            "read-only file: {}",
            path.display()
        )));
    }
    let stage = LinkOutputStaging::create(path)?;
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&stage.artifact)
        .map_err(io_failure)?;
    f.write_all(output.as_bytes()).map_err(io_failure)?;
    f.set_permissions(permissions).map_err(io_failure)?;
    f.sync_all().map_err(io_failure)?;
    pending.push(PendingFormat {
        stage,
        original: Sha256::digest(source.as_bytes()).into(),
    });
    Ok(true)
}

fn install_format(PendingFormat { stage, original }: PendingFormat) -> KuResult<()> {
    let path = &stage.output;
    if stage.initial_destination.is_none()
        || Sha256::digest(read_ku_path(path)?.as_bytes())[..] != original
    {
        return Err(KuError::message(format!(
            "file changed during formatting: {}",
            path.display()
        )));
    }
    verify_link_destination_unchanged(path, &stage.initial_destination)?;
    replace_link_output_atomically(&stage.artifact, path, true)
        .map_err(|e| KuError::message(format!("format {}: {e}", path.display())))?;
    println!("formatted {}", path.display());
    Ok(())
}

pub(super) fn run(args: &[String]) -> KuResult<()> {
    let test = args[1] == "test";
    let mut flag = None;
    let mut files = Vec::new();
    for arg in &args[2..] {
        match arg.as_str() {
            "--check" if !test && flag.is_none() => flag = Some(arg),
            "--locked" | "--offline" if test && flag.is_none() => flag = Some(arg),
            file if !file.starts_with('-') && files.is_empty() => files.push(PathBuf::from(file)),
            _ => {
                return Err(command_error(format!(
                    "invalid {} argument: {arg}",
                    args[1]
                )))
            }
        }
    }
    let mut test_cwd = None;
    if files.is_empty() {
        files = discover_project(test, Path::new("."))?;
    } else if path_is_plain_directory(&files[0]) {
        // Explicit directories must be package roots. An accidental "fmt src"
        // must never discover the parent project and format siblings.
        let root = files.pop().unwrap();
        if !fs::symlink_metadata(root.join(package::MANIFEST_FILE))
            .is_ok_and(|m| is_plain_regular_file(&m))
        {
            return Err(KuError::message(format!(
                "expected a project directory with a regular ku.mod: {}",
                root.display()
            )));
        }
        files = discover_project(test, &root)?;
        test_cwd = Some(root);
    }
    if files.is_empty() {
        return Err(KuError::message(if test {
            "no *_test.ku files found in project source or tests/"
        } else {
            "no .ku files found"
        }));
    }
    let mut pending = Vec::new();
    let mut failures = 0;
    for path in &files {
        if !is_ku_path(path)
            || !fs::symlink_metadata(path).is_ok_and(|m| is_plain_regular_file(&m))
            || path.to_str().is_none()
        {
            return Err(KuError::message(format!(
                "expected a regular UTF-8 .ku path: {}",
                path.display()
            )));
        }
        let pass = if test {
            let mut command =
                Command::new(env::current_exe().map_err(|e| KuError::message(e.to_string()))?);
            if let Some(root) = &test_cwd {
                command.current_dir(root);
            }
            command.arg("run").args(flag).arg(path).stdin(Stdio::null());
            let ok = run_build_process_bounded(&mut command, Duration::from_secs(30))
                .map_err(|e| KuError::message(format!("test {}: {e}", path.display())))?
                .success();
            eprintln!("{} {}", if ok { "ok" } else { "FAILED" }, path.display());
            ok
        } else {
            prepare_format(path, flag.is_some(), &mut pending)?
        };
        failures += usize::from(!pass);
    }
    // No original is replaced until every input has parsed and every needed
    // write has staged successfully. Replacement remains atomic per file.
    for change in pending {
        install_format(change)?;
    }
    if failures > 0 {
        return Err(KuError::message(format!(
            "{}: {} of {} files failed",
            args[1],
            failures,
            files.len()
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn braces_in_strings_and_comments_are_opaque() {
        let target = "fn main() {\r\n    println(\"你好 }\") // {\r\n}\r\n";
        assert_eq!(indent(&target.replace("    ", "")).unwrap(), target);
        assert_eq!(indent(target).unwrap(), target);
        assert!(indent("fn main() {").is_err());
    }
}
