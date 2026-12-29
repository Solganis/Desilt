use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::thread;
use std::time::Instant;

use serde_json::json;

use super::*;
use crate::journal::testing::{flaky_journal, written};
use crate::managed::Tool;

thread_local! {
    static SERVICE: TcpListener = TcpListener::bind("127.0.0.1:0").unwrap();
}

pub(super) fn port() -> u16 {
    SERVICE.with(|listener| listener.local_addr().unwrap().port())
}

fn accept(listener: &TcpListener) -> TcpStream {
    let deadline = Instant::now() + Duration::from_secs(6);
    loop {
        match listener.accept() {
            Ok((stream, _)) => {
                stream.set_nonblocking(false).unwrap();
                return stream;
            }
            Err(error)
                if error.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < deadline =>
            {
                thread::sleep(Duration::from_millis(5));
            }
            Err(error) => panic!("expected another request: {error}"),
        }
    }
}

#[test]
fn timeouts_and_non_success_responses_are_not_empty_inventories() {
    let timeout = ureq::Error::Timeout(ureq::Timeout::Global);
    assert_eq!(checked(Err(timeout)).err(), Some(Error::Timeout));
    assert_eq!(
        checked(Err(ureq::Error::StatusCode(503))).err(),
        Some(Error::Offline)
    );
    let response = Response::builder()
        .status(307)
        .body(Body::builder().data(""))
        .unwrap();
    assert_eq!(checked(Ok(response)).err(), Some(Error::Invalid));
}

#[test]
fn inventory_accepts_the_limit_and_rejects_one_more_byte_of_valid_json() {
    let listener = SERVICE.with(|listener| listener.try_clone().unwrap());
    listener.set_nonblocking(true).unwrap();
    let server = thread::spawn(move || {
        let limit = usize::try_from(LIMIT).unwrap();
        let mut body = br#"{"models":[]}"#.to_vec();
        body.resize(limit + 1, b' ');
        for size in [limit, limit + 1] {
            let stream = accept(&listener);
            let timeout = Some(Duration::from_secs(5));
            stream.set_read_timeout(timeout).unwrap();
            stream.set_write_timeout(timeout).unwrap();
            let mut reader = BufReader::new(stream);
            let mut request = String::new();
            reader.read_line(&mut request).unwrap();
            assert_eq!(request, "GET /api/tags HTTP/1.1\r\n");
            assert!(reader.by_ref().lines().any(|line| line.unwrap().is_empty()));
            let response = reader.get_mut();
            write!(
                response,
                "HTTP/1.1 200 OK\r\nContent-Length: {size}\r\nConnection: close\r\n\r\n",
            )
            .unwrap();
            response.write_all(&body[..size]).unwrap();
        }
    });
    let agent = local();
    let url = endpoint("tags");
    let at_limit = read(&agent, &url);
    let too_large = read(&agent, &url);
    server.join().unwrap();
    assert_eq!(at_limit, Ok(json!({"models": []})));
    assert_eq!(too_large, Err(Error::Invalid));
}

#[test]
fn deletion_rechecks_loaded_models_and_sends_only_the_selected_name() {
    let listener = SERVICE.with(|listener| listener.try_clone().unwrap());
    listener.set_nonblocking(true).unwrap();
    let server = thread::spawn(move || {
        let model = json!({"name":"local:v2","size":10,"digest":"c".repeat(64)});
        let tags = json!({"models":[model]}).to_string();
        let idle = r#"{"models":[]}"#;
        for (method, body) in [
            ("GET /api/tags", tags.as_str()),
            ("GET /api/ps", idle),
            ("GET /api/tags", &tags),
            ("GET /api/ps", &tags),
            ("GET /api/tags", &tags),
            ("GET /api/ps", idle),
            ("GET /api/tags", &tags),
            ("GET /api/ps", idle),
            ("DELETE /api/delete", "{}"),
        ] {
            let stream = accept(&listener);
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut request = BufReader::new(stream);
            let mut lines = request.by_ref().lines();
            assert_eq!(lines.next().unwrap().unwrap(), format!("{method} HTTP/1.1"));
            let mut length = None;
            loop {
                let line = lines.next().unwrap().unwrap();
                if line.is_empty() {
                    break;
                }
                let (header, value) = line.split_once(':').unwrap();
                if header.eq_ignore_ascii_case("content-length") {
                    assert!(
                        length
                            .replace(value.trim().parse::<usize>().unwrap())
                            .is_none()
                    );
                }
            }
            if method.starts_with("DELETE") {
                let expected = br#"{"model":"local:v2"}"#;
                assert_eq!(length, Some(expected.len()));
                let mut bytes = vec![0; expected.len()];
                request.read_exact(&mut bytes).unwrap();
                assert_eq!(bytes.as_slice(), expected);
            }
            write!(
                request.get_mut(),
                "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        }
    });
    let stop = AtomicBool::new(false);
    let log = flaky_journal(1024, 3).unwrap();
    let inspect = || {
        Tool::Ollama
            .inspect(Path::new("unused"), None, &stop)
            .unwrap()
    };
    let initial = written(&log);
    assert_eq!(inspect().remove(Some(0), &log, &stop), Err(Error::Changed));
    assert_eq!(written(&log), initial);
    assert_eq!(inspect().remove(Some(0), &log, &stop), Ok(()));
    assert!(written(&log).ends_with(&format!(
        "managed: requested Ollama delete {}\nmanaged: completed\n",
        "c".repeat(64)
    )));
    server.join().unwrap();
}
