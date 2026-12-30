//! Runs the real `phineas` binary and checks its output and exit codes.

#![allow(
    clippy::unwrap_used,
    reason = "a test should stop at the first surprise"
)]

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use serde_json::Value;

const COMMIT: &str = "0123456789012345678901234567890123456789";

fn command(args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_phineas"));
    command.args(args).env_remove("RAYON_NUM_THREADS");
    command
}

fn phineas(args: &[&str]) -> Output {
    command(args)
        .output()
        .expect("the phineas binary should start")
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// The tiny random model from the core crate's tests.
fn fixture(name: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../phineas-core/tests/fixtures/tiny-qwen2")
        .join(name);
    text(&path)
}

fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// Arguments for scanning the tiny model into `out`, plus `extra`.
fn scan_args<'a>(
    prompts: &'a str,
    model: &'a str,
    out: &'a str,
    extra: &[&'a str],
) -> Vec<&'a str> {
    let mut args = vec!["scan", "--prompts", prompts, "--model-dir", model];
    args.extend(["--out", out]);
    args.extend(extra);
    args
}

fn scan_tiny(out: &Path, extra: &[&str]) -> Output {
    let (prompts, model, out) = (fixture("prompts.jsonl"), fixture(""), text(out));
    phineas(&scan_args(&prompts, &model, &out, extra))
}

fn read(dir: &Path) -> (Vec<u8>, Value) {
    let arrays = std::fs::read(dir.join("activations.safetensors")).unwrap();
    let manifest = std::fs::read(dir.join("scan.json")).unwrap();
    (arrays, serde_json::from_slice(&manifest).unwrap())
}

#[test]
fn stubs_fail_with_a_clear_message() {
    for name in ["map", "ablate"] {
        let output = phineas(&[name]);
        assert_eq!(output.status.code(), Some(1), "exit code of `{name}`");
        assert_eq!(
            stderr(&output),
            format!("error: `{name}` is not implemented yet\n")
        );
        assert!(output.stdout.is_empty(), "stdout of `{name}`");
    }
}

#[test]
fn help_marks_only_the_stubs_as_unimplemented() {
    let output = phineas(&["--help"]);
    assert_eq!(output.status.code(), Some(0));
    let help = String::from_utf8_lossy(&output.stdout);
    for (name, stub) in [("scan", false), ("map", true), ("ablate", true)] {
        let line = help
            .lines()
            .find(|line| line.trim_start().starts_with(name))
            .unwrap_or_else(|| panic!("`{name}` missing from help:\n{help}"));
        assert_eq!(line.contains("not implemented yet"), stub, "{line}");
    }
}

#[test]
fn usage_errors_exit_with_code_2() {
    let scan = ["scan", "--prompts", "p", "--out", "o"];
    let with = |extra: &[&'static str]| [&scan[..], extra].concat();
    for args in [
        vec![],
        vec!["no-such-command"],
        vec!["scan"],
        with(&["--no-such-flag"]),
        with(&["--threads", "0"]),
        with(&["--device", "gpu"]),
        with(&["--device"]),
        with(&["--model", "a/b"]),
        with(&["--revision", COMMIT]),
        with(&["--model", "a/b", "--revision", COMMIT, "--model-dir", "d"]),
    ] {
        let output = phineas(&args);
        assert_eq!(output.status.code(), Some(2), "exit code of {args:?}");
        assert!(!output.stderr.is_empty(), "stderr of {args:?}");
    }
}

#[test]
fn scan_writes_results_and_warns_about_undefined_means() {
    let dir = tempfile::tempdir().unwrap();
    let output = scan_tiny(dir.path(), &["--threads", "2"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(stderr(&output).contains("1 prompt(s) have only one token"));
    let (_, manifest) = read(dir.path());
    assert_eq!(manifest["settings"]["threads"], 2);
    // The CPU is the default, and a scan says where it ran.
    assert_eq!(manifest["settings"]["device"], "cpu");
    assert_eq!(manifest["tool"]["version"], env!("CARGO_PKG_VERSION"));
    let rows: Vec<_> = manifest["prompts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["mean_row"].as_u64())
        .collect();
    assert_eq!(rows, [Some(0), Some(1), Some(2), Some(3), None]);
}

#[test]
fn scan_warns_only_above_the_verified_length() {
    let dir = tempfile::tempdir().unwrap();
    // The tiny model stops at 128 tokens, so raise its limit.
    let model = dir.path().join("model");
    std::fs::create_dir(&model).unwrap();
    for name in ["tokenizer.json", "model.safetensors"] {
        std::fs::copy(fixture(name), model.join(name)).unwrap();
    }
    let config = std::fs::read_to_string(fixture("config.json")).unwrap();
    let (from, to) = (
        "\"max_position_embeddings\": 128",
        "\"max_position_embeddings\": 512",
    );
    assert!(config.contains(from));
    std::fs::write(model.join("config.json"), config.replace(from, to)).unwrap();

    for (tokens, warns) in [(270, false), (271, true)] {
        let prompts = dir.path().join(format!("{tokens}.jsonl"));
        let line = format!(
            r#"{{"id":"long","text":"{}","label":"x"}}"#,
            "H".repeat(tokens)
        );
        std::fs::write(&prompts, line).unwrap();
        let out = dir.path().join(tokens.to_string());
        let output = phineas(&scan_args(&text(&prompts), &text(&model), &text(&out), &[]));
        assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
        assert_eq!(read(&out).1["prompts"][0]["tokens"], tokens);
        let message = stderr(&output);
        assert_eq!(message.contains("not verified"), warns, "{message}");
        assert_eq!(message.contains("270 tokens"), warns, "{message}");
    }
}

#[test]
fn scan_gives_the_same_bytes_every_time() {
    let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    for dir in [&a, &b] {
        assert!(scan_tiny(dir.path(), &["--threads", "2"]).status.success());
    }
    assert_eq!(read(a.path()), read(b.path()));
}

#[test]
fn scan_does_not_replace_results_without_force() {
    let dir = tempfile::tempdir().unwrap();
    assert!(scan_tiny(dir.path(), &["--threads", "1"]).status.success());
    let before = read(dir.path());

    let refused = scan_tiny(dir.path(), &["--threads", "2"]);
    assert_eq!(refused.status.code(), Some(1));
    assert!(stderr(&refused).contains("--force"), "{}", stderr(&refused));
    assert_eq!(read(dir.path()), before);

    let forced = scan_tiny(dir.path(), &["--threads", "2", "--force"]);
    assert!(forced.status.success());
    assert_eq!(read(dir.path()).1["settings"]["threads"], 2);
}

#[test]
fn view_shows_what_scan_wrote() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("scan");
    assert!(scan_tiny(&out, &[]).status.success());

    let prompts = fixture("prompts.jsonl");
    let mut view = command(&["view", &text(&out), "--no-open", "--prompts", &prompts])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    // Keep this open: phineas prints more than one line, and stops if nobody can read it.
    let mut output = BufReader::new(view.stdout.take().unwrap());
    let mut line = String::new();
    output.read_line(&mut line).unwrap();
    let (_, address) = line.trim().split_once(" at http://").unwrap();
    let (address, secret) = address.trim_end_matches('/').split_once('/').unwrap();
    let mut stream = TcpStream::connect(address).unwrap();
    let request = format!(
        "GET /{secret}/data/values/0/last/0 HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\r\n"
    );
    stream.write_all(request.as_bytes()).unwrap();
    let mut reply = Vec::new();
    stream.read_to_end(&mut reply).unwrap();
    view.kill().unwrap();
    view.wait().unwrap();

    let (arrays, manifest) = read(&out);
    let model = &manifest["model"];
    let neurons = model["layers"].as_u64().unwrap() * model["neurons_per_layer"].as_u64().unwrap();
    let values = &reply[reply.len() - 4 * usize::try_from(neurons).unwrap()..];
    assert!(reply.starts_with(b"HTTP/1.1 200 OK"));
    assert!(arrays.windows(values.len()).any(|part| part == values));
}

/// Every account on a computer can list the arguments of running programs.
#[cfg(target_os = "linux")]
#[test]
fn the_secret_address_is_not_an_argument_of_the_browser() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("scan");
    assert!(scan_tiny(&out, &[]).status.success());
    // Stands in for the program that opens the browser, and notes what it was given.
    let bin = dir.path().join("bin");
    let seen = dir.path().join("seen");
    std::fs::create_dir(&bin).unwrap();
    let script = format!(
        "#!/bin/sh\necho \"$@\" > '{0}.new'\n/bin/mv '{0}.new' '{0}'\n",
        text(&seen)
    );
    std::fs::write(bin.join("xdg-open"), script).unwrap();
    std::fs::set_permissions(bin.join("xdg-open"), PermissionsExt::from_mode(0o755)).unwrap();

    let mut view = command(&["view", &text(&out)])
        .env("PATH", &bin)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    // Keep this open: phineas prints more than one line, and stops if nobody can read it.
    let mut output = BufReader::new(view.stdout.take().unwrap());
    let mut line = String::new();
    output.read_line(&mut line).unwrap();
    let (_, url) = line.trim().split_once(" at ").unwrap();
    for _ in 0..100 {
        if seen.exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let given = std::fs::read_to_string(&seen).unwrap();
    let file = Path::new(given.trim());
    let page = std::fs::read_to_string(file).unwrap();
    let mode = std::fs::metadata(file).unwrap().permissions().mode();
    view.kill().unwrap();
    view.wait().unwrap();
    std::fs::remove_file(file).unwrap();

    let secret = url.trim_end_matches('/').rsplit('/').next().unwrap();
    assert_eq!(secret.len(), 32);
    assert!(!given.contains(secret), "{given}");
    assert!(page.contains(url));
    assert_eq!(mode & 0o777, 0o600, "only this user can read it");
}

#[test]
fn view_refuses_another_prompts_file() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("scan");
    assert!(scan_tiny(&out, &[]).status.success());
    let other = dir.path().join("other.jsonl");
    std::fs::write(&other, "{\"id\":\"a\",\"text\":\"x\",\"label\":\"l\"}\n").unwrap();
    let output = phineas(&["view", &text(&out), "--no-open", "--prompts", &text(&other)]);
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains("is not the prompts file"));
}

#[test]
fn view_reports_a_wrong_folder() {
    let dir = tempfile::tempdir().unwrap();
    let output = phineas(&["view", &text(dir.path()), "--no-open"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains("there is no scan in"));
}

#[test]
fn thread_count_falls_back_to_the_environment() {
    let dir = tempfile::tempdir().unwrap();
    let (prompts, model, out) = (fixture("prompts.jsonl"), fixture(""), text(dir.path()));
    let status = command(&scan_args(&prompts, &model, &out, &[]))
        .env("RAYON_NUM_THREADS", "3")
        .status()
        .unwrap();
    assert!(status.success());
    assert_eq!(read(dir.path()).1["settings"]["threads"], 3);
}

#[test]
fn scan_reports_problems_clearly() {
    let dir = tempfile::tempdir().unwrap();
    let write = |name: &str, contents: String| {
        let path: PathBuf = dir.path().join(name);
        std::fs::write(&path, contents).unwrap();
        text(&path)
    };
    let good = fixture("prompts.jsonl");
    let bad = write("bad.jsonl", "{\"id\":\"a\"}".to_owned());
    let long_text = "word ".repeat(200);
    let long = write(
        "long.jsonl",
        format!("{{\"id\":\"big\",\"text\":\"{long_text}\",\"label\":\"x\"}}"),
    );
    let (tiny, missing) = (fixture(""), text(&dir.path().join("missing")));
    let out = text(&dir.path().join("out"));
    for (prompts, model, expected) in [
        (&missing, &tiny, "file not found"),
        (&bad, &tiny, "line 1: missing field `text`"),
        (&long, &tiny, "prompt `big`: invalid input"),
        (&good, &missing, "config.json"),
    ] {
        let output = phineas(&scan_args(prompts, model, &out, &[]));
        assert_eq!(output.status.code(), Some(1), "{expected}");
        let message = stderr(&output);
        assert!(message.starts_with("error: "), "{message}");
        assert!(message.contains(expected), "{message}");
        assert!(!Path::new(&out).join("scan.json").exists());
    }
}

/// Asking for a GPU that cannot be used is an error, never a scan on the CPU. In a build
/// with GPU support, `CUDA_VISIBLE_DEVICES` hides the GPU.
#[test]
fn a_missing_gpu_is_a_clear_error() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");
    let (prompts, model, out_text) = (fixture("prompts.jsonl"), fixture(""), text(&out));
    let args = scan_args(&prompts, &model, &out_text, &["--device", "cuda"]);
    let output = command(&args)
        .env("CUDA_VISIBLE_DEVICES", "")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let message = stderr(&output);
    let expected = if cfg!(feature = "cuda") {
        "no NVIDIA GPU found"
    } else {
        "this build has no GPU support"
    };
    assert!(message.contains(expected), "{message}");
    assert!(message.contains("--device cpu"), "{message}");
    assert!(!out.join("scan.json").exists());
}

#[cfg(feature = "cuda")]
#[test]
fn scan_on_a_gpu_is_repeatable_and_recorded() {
    let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    for dir in [&a, &b] {
        let output = scan_tiny(dir.path(), &["--device", "cuda", "--threads", "2"]);
        assert!(output.status.success(), "{}", stderr(&output));
    }
    let (_, manifest) = read(a.path());
    assert_eq!(manifest["settings"]["device"], "cuda");
    assert!(manifest["settings"]["gpu"]["driver"].is_string());
    assert_eq!(read(a.path()), read(b.path()));
}

/// Port 9 on this computer has nothing listening, so the connection is refused.
#[test]
fn no_network_is_a_clear_error() {
    let dir = tempfile::tempdir().unwrap();
    let (prompts, out) = (fixture("prompts.jsonl"), text(&dir.path().join("out")));
    let output = command(&["scan", "--prompts", &prompts, "--out", &out])
        .args(["--model", "someone/model", "--revision", COMMIT])
        .env("HF_ENDPOINT", "http://127.0.0.1:9")
        .env("HF_HOME", dir.path())
        .env_remove("HF_HUB_CACHE")
        .env_remove("HUGGINGFACE_HUB_CACHE")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let message = stderr(&output);
    assert!(
        message.contains("could not reach Hugging Face"),
        "{message}"
    );
    assert!(message.contains("--model-dir"), "{message}");
}
