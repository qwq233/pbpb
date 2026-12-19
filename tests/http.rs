use serde_json::Value;
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    process::{Child, Command, Stdio},
    thread,
    time::Duration,
};

struct Server {
    process: Child,
    port: u16,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

impl Server {
    fn start(dir: &std::path::Path) -> Self {
        let port = TcpListener::bind(("127.0.0.1", 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let process = Command::new(env!("CARGO_BIN_EXE_pbpb"))
            .current_dir(dir)
            .env("LISTEN_ADDRESS", "127.0.0.1")
            .env("LISTEN_PORT", port.to_string())
            .env("MAX_PASTE_MIB", "32")
            .env("PUBLIC_URL", format!("http://127.0.0.1:{port}"))
            .env("NAMESPACES", "other.example")
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let mut server = Self { process, port };
        for _ in 0..200 {
            if TcpStream::connect(("127.0.0.1", port)).is_ok() {
                return server;
            }
            assert!(
                server.process.try_wait().unwrap().is_none(),
                "server failed to start"
            );
            thread::sleep(Duration::from_millis(50));
        }
        panic!("server did not start")
    }

    fn request(&self, method: &str, path: &str, headers: &str, data: &[u8]) -> (String, Vec<u8>) {
        let mut conn = TcpStream::connect(("127.0.0.1", self.port)).unwrap();
        conn.set_read_timeout(Some(Duration::from_secs(20)))
            .unwrap();
        conn.set_write_timeout(Some(Duration::from_secs(20)))
            .unwrap();
        let host = if headers.contains("Host:") {
            String::new()
        } else {
            format!("Host: 127.0.0.1:{}\r\n", self.port)
        };
        write!(conn, "{method} {path} HTTP/1.0\r\n{host}Content-Length: {}\r\nConnection: close\r\n{headers}\r\n", data.len()).unwrap();
        conn.write_all(data).unwrap();
        let mut bytes = Vec::new();
        conn.read_to_end(&mut bytes).unwrap();
        let split = bytes.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        let content = bytes.split_off(split + 4);
        (String::from_utf8(bytes).unwrap().to_lowercase(), content)
    }

    fn json(&self, method: &str, path: &str, data: &str, code: u16) -> Value {
        let (h, b) = self.request(
            method,
            path,
            "Accept: application/json\r\nContent-Type: application/x-www-form-urlencoded\r\n",
            data.as_bytes(),
        );
        assert!(h.contains(&format!(" {code} ")), "{h}");
        serde_json::from_slice(&b).unwrap()
    }
}

#[test]
fn paste_contract() {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let s = Server::start(dir.path());
    let form = b"--pb\r\nContent-Disposition: form-data; name=\"file\"; filename=\"demo.py\"\r\n\r\ntest\n\r\n--pb--\r\n";
    let (h, b) = s.request(
        "POST",
        "/",
        "Content-Type: multipart/form-data; boundary=pb\r\n",
        form,
    );
    assert!(h.contains(" 200 ") && h.contains("location: ") && h.contains("/f5-d.py"));
    let data: Value = yaml_serde::from_slice(&b).unwrap();
    assert_eq!(data["short"], "f5-D");
    let key = format!("/{}", data["uuid"].as_str().unwrap());
    for id in ["short", "long", "digest"] {
        let path = format!("/{}", data[id].as_str().unwrap());
        assert_eq!(s.request("GET", &path, "", b"").1, b"test\n");
        assert!(s.request("HEAD", &path, "", b"").1.is_empty());
        assert!(s.json("REPORT", &path, "", 200).get("uuid").is_none());
    }
    let duplicate = s.json("POST", "/", "c=test%0A", 200);
    assert_eq!(duplicate["status"], "already exists");
    assert!(duplicate.get("uuid").is_none());
    assert_eq!(duplicate["sunset"], data["sunset"]);
    let alias = s.json("POST", "/", "c=test%0A&filename=log.txt", 200);
    assert!(alias["url"].as_str().unwrap().ends_with("/f5-D.txt"));
    assert!(
        s.request("GET", "/f5-D", "", b"")
            .0
            .contains("text/x-python")
    );
    s.json("POST", "/", "c=test%0A&p=1", 409);
    s.json("POST", "/", "c=another", 200);
    s.json("PUT", &key, "c=another", 409);
    assert_eq!(s.request("GET", "/f5-D", "", b"").1, b"test\n");
    let updated = s.json("PUT", &key, "c=new", 200);
    assert_eq!(updated["sunset"], data["sunset"]);
    assert_eq!(s.json("DELETE", &key, "", 200)["status"], "deleted");
    s.json("DELETE", &key, "", 404);
    s.json("PUT", &key, "c=again", 404);
    s.json("POST", "/", "", 400);
    s.json("POST", "/", "c=a&s=2592001", 400);
    s.json("POST", "/", "c=a&s=0", 400);
    let private = s.json("POST", "/", "c=secret&p=1", 200);
    assert!(private.get("short").is_none());
    assert!(
        private["url"]
            .as_str()
            .unwrap()
            .ends_with(private["long"].as_str().unwrap())
    );
    let (h, b) = s.request(
        "POST",
        "/?u=1&r=1",
        "Content-Type: application/json\r\n",
        br#"{"content":"one URL"}"#,
    );
    assert!(h.contains(" 302 ") && b.starts_with(b"http") && b.ends_with(b"\n"));
    s.json("POST", "/~sample", "content=hello", 200);
    s.json("POST", "/~sample", "c=different", 409);
    s.json("POST", "/~sample", "c=another", 409);
    s.json("POST", "/~other", "c=hello", 409);
    let named = s.json("POST", "/~named.txt", "c=named&f=sample.py", 200);
    assert!(named["url"].as_str().unwrap().ends_with("/~named.py"));
    assert_eq!(s.request("GET", "/~named.py", "", b"").1, b"named");
    let redirect = s.json("POST", "/u", "c=https%3A%2F%2Fexample.org", 200);
    let path = format!("/{}", redirect["short"].as_str().unwrap());
    assert!(s.request("GET", &path, "", b"").0.contains(" 302 "));
    let url_key = format!("/{}", redirect["uuid"].as_str().unwrap());
    s.json("PUT", &url_key, "c=invalid-url", 400);
    let encoded = format!("c=https://example.org/{}", "%C3%A9".repeat(1500));
    s.json("PUT", &url_key, &encoded, 400);
    assert!(
        s.request("GET", &path, "", b"")
            .0
            .contains("location: https://example.org")
    );
    let mixed =
        b"--demo\r\nContent-Disposition: form-data; name=\"c\"\r\n\r\nabc+%25\r\n--demo--\r\n";
    let (h, _) = s.request(
        "POST",
        "/~mixed",
        "Content-Type: multipart/mixed; boundary=demo\r\n",
        mixed,
    );
    assert!(h.contains(" 200 "));
    assert_eq!(s.request("GET", "/~mixed", "", b"").1, b"abc+%25");
    let form = b"--pb\r\nContent-Disposition: form-data; name=\"f\"\r\n\r\nnote.md\r\n--pb\r\nContent-Disposition: form-data; name=\"c\"\r\n\r\n# Note\r\n--pb--\r\n";
    let (h, _) = s.request(
        "POST",
        "/~note",
        "Content-Type: multipart/form-data; boundary=pb\r\n",
        form,
    );
    assert!(h.contains("/~note.md"));
    assert_eq!(s.request("GET", "/~note", "", b"").1, b"# Note");
    let (_, page) = s.request("GET", "/r/~note?css=~theme", "", b"");
    let page = String::from_utf8(page).unwrap();
    assert!(page.contains("id=\"preview\"") && page.contains("<h1>Note</h1>"));
    let raw = b"\x00+%25\n\xff";
    s.request(
        "POST",
        "/~raw",
        "Content-Type: application/octet-stream\r\n",
        raw,
    );
    let (h, b) = s.request("GET", "/~raw", "", b"");
    assert_eq!(b, raw);
    let etag = h
        .lines()
        .find_map(|line| line.strip_prefix("etag: "))
        .unwrap();
    let (h, b) = s.request("GET", "/~raw", &format!("If-None-Match: {etag}\r\n"), b"");
    assert!(h.contains(" 304 ") && b.is_empty());
    let response = s.request(
        "POST",
        "/r",
        "Content-Type: application/x-www-form-urlencoded\r\n",
        b"filename=doc.md&c=%23+Hello",
    );
    assert!(String::from_utf8_lossy(&response.1).contains("<h1>Hello</h1>"));
    for path in [
        "/",
        "/a",
        "/f",
        "/s",
        "/l",
        "/lf",
        "/ls",
        "/static/default.css",
        "/~sample/",
        "/~sample/py",
        "/~sample/pycon",
        "/r/~sample.md",
        "/r/~sample",
        "/t/~sample",
    ] {
        assert!(
            s.request("GET", path, "", b"").0.contains(" 200 "),
            "{path}"
        );
    }
    assert!(
        s.request("GET", "/~sample/unknown_lexer", "", b"")
            .0
            .contains(" 400 ")
    );
    let ns = s.json("POST", "/n/other.example", "", 201);
    let headers = "Host: other.example\r\nContent-Type: text/plain\r\n";
    assert!(
        s.request("POST", "/note", headers, b"foo")
            .0
            .contains(" 403 ")
    );
    let auth = format!(
        "{headers}X-Namespace-Auth: {}\r\n",
        ns["uuid"].as_str().unwrap()
    );
    assert!(s.request("POST", "/s", &auth, b"foo").0.contains(" 400 "));
    assert!(
        s.request("GET", "/s", "Host: unknown.example\r\n", b"")
            .0
            .contains(" 404 ")
    );
    assert!(
        s.request("POST", "/note", &auth, b"foo")
            .0
            .contains(" 200 ")
    );
    assert_eq!(s.request("GET", "/note", headers, b"").1, b"foo");
    assert!(s.request("DELETE", "/note", &auth, b"").0.contains(" 200 "));
}

#[test]
fn embedded_web_and_terminal_preview() {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let s = Server::start(dir.path());
    let index = String::from_utf8(s.request("GET", "/", "", b"").1).unwrap();
    for ext in [".js", ".css"] {
        let path = index
            .split('"')
            .find(|s| s.starts_with("/assets/") && s.ends_with(ext))
            .unwrap();
        let (h, b) = s.request("GET", path, "", b"");
        assert!(h.contains(" 200 ") && !b.is_empty());
    }
    let (h, b) = s.request(
        "POST",
        "/t",
        "Content-Type: text/plain\r\n",
        b"</script><script>untrusted()</script>",
    );
    let html = String::from_utf8(b).unwrap();
    assert!(h.contains(" 200 ") && html.contains("id=\"preview\""));
    assert!(!html.contains("__PBPB_PREVIEW__"));
    assert!(!html.contains("untrusted()"));
    let p = s.json("POST", "/~code", "c=print%281%29", 200);
    let (h, b) = s.request("GET", "/~code/py", "", b"");
    assert!(h.contains("text/html") && b == index.as_bytes());
    assert!(h.contains("cache-control: no-store") && !h.contains("etag:"));
    assert_eq!(s.request("GET", "/~code/py/txt", "", b"").1, b"print(1)");
    assert_eq!(s.json("REPORT", "/~code", "", 200)["digest"], p["digest"]);
    let themes = s.json("GET", "/ls", "", 200);
    assert!(
        themes
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s == "github-dark")
    );
    assert!(
        s.request("GET", "/static/github-dark.css", "", b"")
            .0
            .contains(" 200 ")
    );
}

#[test]
fn expiry_and_blob_recovery() {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let s = Server::start(dir.path());
    let large = vec![0xfe; 8 * 1024 * 1024 + 1];
    let (h, b) = s.request(
        "POST",
        "/~big",
        "Content-Type: application/octet-stream\r\nAccept: application/json\r\n",
        &large,
    );
    assert!(h.contains(" 200 "));
    let data: Value = serde_json::from_slice(&b).unwrap();
    let blobs = dir.path().join("data/blobs");
    assert_eq!(std::fs::read_dir(&blobs).unwrap().count(), 1);
    drop(s);
    let abandoned = dir.path().join("data/tmp/pbpb-abandoned");
    std::fs::write(&abandoned, b"incomplete").unwrap();
    let orphan = blobs.join("00000000-0000-4000-8000-000000000001");
    std::fs::write(&orphan, b"uncommitted").unwrap();
    let s = Server::start(dir.path());
    assert!(!abandoned.exists() && !orphan.exists());
    assert_eq!(s.request("GET", "/~big", "", b"").1, large);
    s.json(
        "PUT",
        &format!("/{}", data["uuid"].as_str().unwrap()),
        "c=tiny",
        200,
    );
    assert_eq!(std::fs::read_dir(blobs).unwrap().count(), 0);
    let old = s.json("POST", "/~temp", "c=ephemeral&s=1", 200);
    thread::sleep(Duration::from_millis(1100));
    for path in ["/~temp", "/~temp/py", "/r/~temp", "/t/~temp"] {
        assert!(s.request("GET", path, "", b"").0.contains(" 404 "));
    }
    s.json("REPORT", "/~temp", "", 404);
    s.json(
        "PUT",
        &format!("/{}", old["uuid"].as_str().unwrap()),
        "c=late",
        404,
    );
    assert_eq!(
        s.json("POST", "/~temp", "c=ephemeral&s=2592000", 200)["status"],
        "created"
    );
}

#[test]
fn concurrent_duplicate_has_one_owner() {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let s = Server::start(dir.path());
    let results = thread::scope(|scope| {
        let handles: Vec<_> = (0..6)
            .map(|_| scope.spawn(|| s.json("POST", "/", "c=one", 200)))
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().unwrap())
            .collect::<Vec<_>>()
    });
    assert_eq!(
        results
            .iter()
            .filter(|row| row.get("uuid").is_some())
            .count(),
        1
    );
    assert!(results.iter().all(|row| row["url"] == results[0]["url"]));
}
