//! Opens scans, good and broken, and talks to the real server.

#![allow(
    clippy::unwrap_used,
    reason = "a test should stop at the first surprise"
)]

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::Path;

use phineas_view::{Scan, Server};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tempfile::TempDir;

const LAYERS: usize = 2;
const NEURONS: usize = 3;
/// The second prompt has one token, so it has no means.
const PROMPTS: usize = 3;
const MEAN_PROMPTS: usize = 2;

fn hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Every value is different: array, row, layer and neuron are its digits.
fn value(array: usize, row: usize, layer: usize, neuron: usize) -> f32 {
    let digits = u16::try_from(1000 * (array + 1) + 100 * row + 10 * layer + neuron).unwrap();
    f32::from(digits) / 8.0
}

fn arrays() -> Vec<u8> {
    let mut header = serde_json::Map::new();
    let mut data = Vec::new();
    for (array, name) in ["mean_abs", "mean", "first", "last"]
        .into_iter()
        .enumerate()
    {
        let rows = if array < 2 { MEAN_PROMPTS } else { PROMPTS };
        let start = data.len();
        for row in 0..rows {
            for layer in 0..LAYERS {
                for neuron in 0..NEURONS {
                    data.extend(value(array, row, layer, neuron).to_le_bytes());
                }
            }
        }
        let shape = [rows, LAYERS, NEURONS];
        let entry = json!({"dtype": "F32", "shape": shape, "data_offsets": [start, data.len()]});
        header.insert(name.to_owned(), entry);
    }
    let header = serde_json::to_vec(&header).unwrap();
    let size = u64::try_from(header.len()).unwrap().to_le_bytes();
    [&size[..], &header, &data].concat()
}

fn manifest(arrays: &[u8]) -> Value {
    json!({
        "format_version": 1,
        "tool": {"name": "phineas", "version": "0.1.0"},
        "model": {
            "id": null, "revision": null, "weights_sha256": "00",
            "layers": LAYERS, "neurons_per_layer": NEURONS,
        },
        "settings": {"dtype": "f32", "device": "cpu", "threads": 1},
        "arrays": {"file": "activations.safetensors", "sha256": hex(arrays)},
        "prompts": [
            {"id": "a", "label": "x", "tokens": 5, "mean_row": 0},
            {"id": "b", "label": "x", "tokens": 1, "mean_row": null},
            {"id": "<b>c</b>", "label": "x", "tokens": 7, "mean_row": 1},
        ],
    })
}

fn write(folder: &Path, arrays: &[u8], manifest: &Value) {
    std::fs::write(folder.join("activations.safetensors"), arrays).unwrap();
    std::fs::write(folder.join("scan.json"), manifest.to_string()).unwrap();
}

fn good_scan() -> TempDir {
    let folder = TempDir::new().unwrap();
    write(folder.path(), &arrays(), &manifest(&arrays()));
    folder
}

/// The message for a scan with this change to `scan.json`.
fn problem(change: impl FnOnce(&mut Value)) -> String {
    let folder = good_scan();
    let mut manifest = manifest(&arrays());
    change(&mut manifest);
    write(folder.path(), &arrays(), &manifest);
    message(folder.path())
}

fn message(folder: &Path) -> String {
    match Scan::open(folder) {
        Ok(_) => String::from("no problem"),
        Err(e) => e.to_string(),
    }
}

/// A running server: its port, and the secret that starts every path.
#[derive(Clone)]
struct Running {
    port: u16,
    secret: String,
}

fn serve(folder: &Path) -> Running {
    serve_scan(Scan::open(folder).unwrap())
}

fn serve_scan(scan: Scan) -> Running {
    let server = Server::bind(scan, 0).unwrap();
    let url = server.url();
    let rest = url.strip_prefix("http://127.0.0.1:").unwrap();
    let (port, secret) = rest.strip_suffix('/').unwrap().split_once('/').unwrap();
    let running = Running {
        port: port.parse().unwrap(),
        secret: secret.to_owned(),
    };
    std::thread::spawn(move || server.run());
    running
}

struct Reply {
    status: u16,
    headers: String,
    body: Vec<u8>,
}

/// Asks for a path after the secret.
fn ask(server: &Running, method: &str, path: &str, host: &str) -> Reply {
    let path = format!("/{}{path}", server.secret);
    ask_exactly(server.port, method, &path, host)
}

fn ask_exactly(port: u16, method: &str, path: &str, host: &str) -> Reply {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    let request = format!("{method} {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n");
    stream.write_all(request.as_bytes()).unwrap();
    let mut bytes = Vec::new();
    stream.read_to_end(&mut bytes).unwrap();
    let end = bytes.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    let headers = String::from_utf8(bytes[..end].to_vec())
        .unwrap()
        .to_lowercase();
    Reply {
        status: headers[9..12].parse().unwrap(),
        headers,
        body: bytes[end + 4..].to_vec(),
    }
}

fn get(server: &Running, path: &str) -> Reply {
    ask(server, "GET", path, &format!("127.0.0.1:{}", server.port))
}

#[test]
fn values_come_from_the_right_place_in_the_file() {
    let folder = good_scan();
    let server = serve(folder.path());
    for (array, name) in ["mean_abs", "mean", "first", "last"]
        .into_iter()
        .enumerate()
    {
        // The mean arrays have no row for the second prompt.
        let rows = if array < 2 {
            [Some(0), None, Some(1)]
        } else {
            [Some(0), Some(1), Some(2)]
        };
        for (prompt, row) in rows.into_iter().enumerate() {
            let reply = get(&server, &format!("/data/values/0/{name}/{prompt}"));
            let Some(row) = row else {
                assert_eq!(reply.status, 404, "{name} is undefined for prompt {prompt}");
                continue;
            };
            assert_eq!(reply.status, 200);
            let expected: Vec<u8> = (0..LAYERS)
                .flat_map(|layer| (0..NEURONS).map(move |neuron| (layer, neuron)))
                .flat_map(|(layer, neuron)| value(array, row, layer, neuron).to_le_bytes())
                .collect();
            assert_eq!(reply.body, expected, "{name}, prompt {prompt}");
        }
    }
}

#[test]
fn the_description_lists_frames_and_rows() {
    let folder = good_scan();
    let server = serve(folder.path());
    let about: Value = serde_json::from_slice(&get(&server, "/data/scan.json").body).unwrap();
    assert_eq!(
        (&about["layers"], &about["neurons_per_layer"]),
        (&json!(2), &json!(3))
    );
    assert_eq!(about["frames"].as_array().unwrap().len(), 1);
    assert_eq!(about["frames"][0]["rows"][0], json!([0, null, 1]));
    assert_eq!(about["frames"][0]["rows"][3], json!([0, 1, 2]));
    assert_eq!(about["prompts"][2]["id"], "<b>c</b>");
    assert_eq!(
        about["chosen"],
        Value::Null,
        "this is not the model of the experiment"
    );
    let file = about["frames"][0]["file"].as_str().unwrap();
    assert!(file.ends_with("activations.safetensors"));
}

#[test]
fn only_the_page_and_the_scan_are_served() {
    let folder = good_scan();
    std::fs::write(folder.path().join("secret.txt"), "secret").unwrap();
    let server = serve(folder.path());
    for (path, kind) in [
        ("/", "text/html"),
        ("/app.js", "text/javascript"),
        ("/app.css", "text/css"),
        ("/b612.woff2", "font/woff2"),
        ("/licences.txt", "text/plain"),
    ] {
        let reply = get(&server, path);
        assert_eq!(reply.status, 200, "{path}");
        assert!(
            reply.headers.contains(&format!("content-type: {kind}")),
            "{path}"
        );
        assert!(!reply.body.is_empty(), "{path}");
    }
    for path in [
        "/secret.txt",
        "/../secret.txt",
        "/data/../secret.txt",
        "/data/values/0/../secret.txt",
        "/data/values/1/first/0",
        "/data/values/0/other/0",
        "/data/values/0/first/3",
        "/data/values/0/first/-1",
        "/data/values/0/first/99999999999999999999999",
        "/data/values/0/first/0/0",
        "/scan.json",
        "/activations.safetensors",
    ] {
        assert_eq!(get(&server, path).status, 404, "{path}");
    }
    assert_eq!(
        ask(&server, "POST", "/", &format!("127.0.0.1:{}", server.port)).status,
        405
    );
}

#[test]
fn other_websites_cannot_read_the_scan() {
    let folder = good_scan();
    let server = serve(folder.path());
    let port = server.port;
    // A website can make its own name point to 127.0.0.1. The name gives it away.
    for host in [
        "evil.example",
        &format!("evil.example:{port}"),
        "127.0.0.1",
        "",
    ] {
        assert_eq!(
            ask(&server, "GET", "/data/scan.json", host).status,
            403,
            "{host}"
        );
    }
    for host in [
        format!("127.0.0.1:{port}@evil.example"),
        format!("127.0.0.1:{port}:1"),
    ] {
        assert_eq!(
            ask(&server, "GET", "/data/scan.json", &host).status,
            403,
            "{host}"
        );
    }
    let own = ask(
        &server,
        "GET",
        "/data/scan.json",
        &format!("localhost:{port}"),
    );
    assert_eq!(own.status, 200);
    assert!(
        own.headers
            .contains("content-security-policy: default-src 'none'")
    );
    assert!(
        own.headers
            .contains("cross-origin-resource-policy: same-origin")
    );
    assert!(!own.headers.contains("access-control-allow-origin"));
}

/// Other accounts on this computer can connect too, and find the port easily.
#[test]
fn nothing_is_served_without_the_secret() {
    let folder = good_scan();
    let server = serve(folder.path());
    let secret = &server.secret;
    let host = format!("127.0.0.1:{}", server.port);
    assert_eq!(secret.len(), 32, "128 random bits");
    assert_ne!(*secret, serve(folder.path()).secret, "a new one every time");

    let mut almost = secret.clone();
    let last = almost.pop().unwrap();
    let short = almost.clone();
    almost.push(if last == '0' { '1' } else { '0' });
    for path in [
        "/".to_owned(),
        "//".to_owned(),
        "/app.js".to_owned(),
        "/data/scan.json".to_owned(),
        "/data/values/0/first/0".to_owned(),
        format!("/{almost}/data/scan.json"),
        format!("/{short}/data/scan.json"),
        format!("/{secret}0/data/scan.json"),
        format!("//{secret}/data/scan.json"),
        format!("/x/{secret}/data/scan.json"),
        format!("/data/scan.json?{secret}"),
    ] {
        let reply = ask_exactly(server.port, "GET", &path, &host);
        assert_eq!(reply.status, 403, "{path}");
        let everything = reply.headers + &String::from_utf8(reply.body).unwrap();
        assert!(
            !everything.contains(secret),
            "an error does not tell the secret"
        );
    }
    assert_eq!(get(&server, "/data/scan.json").status, 200);

    let without_slash = get(&server, "");
    assert_eq!(without_slash.status, 308);
    assert!(
        without_slash
            .headers
            .contains(&format!("location: /{secret}/"))
    );
}

#[test]
fn texts_come_only_from_the_file_that_was_scanned() {
    let lines = [
        json!({"id": "a", "label": "x", "text": "What is <b>two</b> plus two?"}),
        json!({"id": "b", "label": "x", "text": "\u{627}\u{631}\u{62f}\u{648}"}),
        json!({"id": "<b>c</b>", "label": "x", "text": "Line one\nline two"}),
    ];
    let file = lines.each_ref().map(Value::to_string).join("\n");
    let folder = good_scan();
    let path = folder.path().join("prompts.jsonl");
    std::fs::write(&path, &file).unwrap();

    let texts = |scan: Scan| {
        let about = get(&serve_scan(scan), "/data/scan.json").body;
        let about: Value = serde_json::from_slice(&about).unwrap();
        about["prompts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["text"].clone())
            .collect::<Vec<_>>()
    };

    // This scan does not say which file it was made with.
    let mut scan = Scan::open(folder.path()).unwrap();
    let error = scan.add_texts(&path).unwrap_err().to_string();
    assert!(error.contains("is not the prompts file that this scan was made with"));
    assert_eq!(texts(scan), [Value::Null, Value::Null, Value::Null]);

    let mut manifest = manifest(&arrays());
    manifest["prompts_sha256"] = json!(hex(file.as_bytes()));
    write(folder.path(), &arrays(), &manifest);
    let mut scan = Scan::open(folder.path()).unwrap();
    scan.add_texts(&path).unwrap();
    assert_eq!(texts(scan), lines.map(|line| line["text"].clone()));

    // The same file with one letter changed.
    std::fs::write(&path, file.replace("plus", "plvs")).unwrap();
    let mut scan = Scan::open(folder.path()).unwrap();
    assert!(scan.add_texts(&path).is_err());
    assert!(scan.add_texts(&folder.path().join("missing")).is_err());
}

#[test]
fn broken_folders_get_a_message_that_helps() {
    let empty = TempDir::new().unwrap();
    assert!(message(&empty.path().join("missing")).contains("is not a folder"));
    assert!(message(empty.path()).contains("there is no scan in"));

    let folder = good_scan();
    let arrays_file = folder.path().join("activations.safetensors");
    assert!(message(&folder.path().join("scan.json")).contains("is not a folder"));

    let whole = arrays();
    std::fs::write(&arrays_file, &whole[..whole.len() - 4]).unwrap();
    assert!(message(folder.path()).contains("only partly copied"));
    std::fs::remove_file(&arrays_file).unwrap();
    assert!(message(folder.path()).contains("incomplete: it has no `activations.safetensors`"));

    let folder = good_scan();
    std::fs::remove_file(folder.path().join("scan.json")).unwrap();
    assert!(message(folder.path()).contains("incomplete: it has no `scan.json`"));

    assert_eq!(problem(|_| ()), "no problem");
    assert!(problem(|m| m["format_version"] = json!(2)).contains("it has format 2"));
    assert!(
        problem(|m| *m = json!({"name": "other"})).contains("does not describe a phineas scan")
    );
    assert!(problem(|m| m["prompts"] = json!([])).contains("no prompts"));
    assert!(problem(|m| m["model"]["layers"] = json!(5)).contains("describes F32 [2, 5, 3]"));
    assert!(problem(|m| m["prompts"][2]["mean_row"] = json!(7)).contains("mean_row"));
    let elsewhere = |m: &mut Value| m["arrays"]["file"] = json!("../../secret");
    assert!(problem(elsewhere).contains("its arrays should be in"));
}

#[test]
fn a_file_cannot_send_commands_to_the_terminal() {
    // An unknown type is quoted in the message. ESC ] 52 would set the clipboard.
    let header =
        br#"{"a\u001b]52;c;eA==\u0007":{"dtype":"\u001b[2J","shape":[1],"data_offsets":[0,4]}}"#;
    let size = u64::try_from(header.len()).unwrap().to_le_bytes();
    let bytes = [&size[..], header, &[0; 4]].concat();
    let folder = TempDir::new().unwrap();
    write(folder.path(), &bytes, &manifest(&bytes));
    let message = message(folder.path());
    assert!(message.contains("\\u{1b}[2J"), "{message}");
    assert!(!message.contains(char::is_control), "{message:?}");

    // The id of a repeated prompt is quoted too.
    let line = json!({"id": "\u{1b}]52;c;eA==\u{7}", "label": "x", "text": "x"}).to_string();
    let prompts = folder.path().join("prompts.jsonl");
    std::fs::write(&prompts, format!("{line}\n{line}\n")).unwrap();
    let good = good_scan();
    let error = Scan::open(good.path()).unwrap().add_texts(&prompts);
    let message = error.unwrap_err().to_string();
    assert!(message.contains("\\u{1b}]52"), "{message}");
    assert!(!message.contains(char::is_control), "{message:?}");
}

#[test]
fn huge_offsets_are_refused() {
    // Eight arrays that claim 2^61 bytes each push the real ones past the end of a u64.
    let whole = arrays();
    let end = 8 + usize::try_from(u64::from_le_bytes(whole[..8].try_into().unwrap())).unwrap();
    let mut header: Value = serde_json::from_slice(&whole[8..end]).unwrap();
    let filler = (1_u64 << 61) - 100;
    for i in 0..8 {
        let offsets = [i * filler, (i + 1) * filler];
        header[format!("filler{i}")] =
            json!({"dtype": "U8", "shape": [filler], "data_offsets": offsets});
    }
    for name in ["mean_abs", "mean", "first", "last"] {
        for i in 0..2 {
            let offset = header[name]["data_offsets"][i].as_u64().unwrap();
            header[name]["data_offsets"][i] = json!(offset + 8 * filler);
        }
    }
    let header = serde_json::to_vec(&header).unwrap();
    let size = u64::try_from(header.len()).unwrap().to_le_bytes();
    let bytes = [&size[..], &header, &whole[end..]].concat();
    let folder = TempDir::new().unwrap();
    write(folder.path(), &bytes, &manifest(&bytes));
    let message = message(folder.path());
    assert!(message.contains("is cut short"), "{message}");
}

#[test]
fn arrays_that_are_not_safetensors_are_refused() {
    let whole = arrays();
    let mut huge = whole.clone();
    huge[..8].copy_from_slice(&u64::MAX.to_le_bytes());
    for bytes in [
        vec![],
        b"short".to_vec(),
        vec![b'x'; 4000],
        huge,
        whole[..60].to_vec(),
    ] {
        let folder = TempDir::new().unwrap();
        write(folder.path(), &bytes, &manifest(&bytes));
        let message = message(folder.path());
        assert!(message.starts_with("cannot "), "{message}");
    }
}

/// `web/build.mjs` writes the same fingerprint when it builds the page.
#[test]
fn the_page_was_built_from_the_current_source() {
    let crate_folder = Path::new(env!("CARGO_MANIFEST_DIR"));
    let web = crate_folder.join("web");
    let mut names = vec!["build.mjs".to_owned(), "package-lock.json".to_owned()];
    for entry in std::fs::read_dir(web.join("src")).unwrap() {
        names.push(format!(
            "src/{}",
            entry.unwrap().file_name().to_string_lossy()
        ));
    }
    names.sort();
    let mut all = Vec::new();
    for name in names {
        all.extend(format!("{name}\n").into_bytes());
        all.extend(std::fs::read(web.join(&name)).unwrap());
    }
    let built = std::fs::read_to_string(crate_folder.join("page/built-from.txt")).unwrap();
    assert_eq!(
        built.trim(),
        hex(&all),
        "run `npm run build` in crates/phineas-view/web, and commit crates/phineas-view/page"
    );
}
