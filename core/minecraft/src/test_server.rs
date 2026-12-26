//! A server for tests that answers what they say.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

pub(crate) struct Server {
    pub(crate) origin: String,
    requests: Arc<Mutex<Vec<String>>>,
    task: tokio::task::JoinHandle<()>,
}

pub(crate) fn response(status: &str, headers: &[(&str, &str)], body: &[u8]) -> Vec<u8> {
    let mut head = format!("HTTP/1.1 {status}\r\nConnection: close\r\n");
    if !headers.iter().any(|(name, _)| {
        name.eq_ignore_ascii_case("content-length")
            || name.eq_ignore_ascii_case("transfer-encoding")
    }) {
        head.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    for (name, value) in headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("\r\n");
    let mut bytes = head.into_bytes();
    bytes.extend_from_slice(body);
    bytes
}

/// Serves one scripted raw response per connection, in order, then stops accepting.
pub(crate) async fn serve(responses: Vec<Vec<u8>>) -> Server {
    start(move |listener, requests| async move {
        for response in responses {
            let Ok((stream, _)) = listener.accept().await else {
                return;
            };
            exchange(stream, &requests, |_| response).await;
        }
    })
}

/// Serves every connection until finished, answering with `route(request_path)`.
/// Requires a Tokio runtime context; binding is synchronous.
pub(crate) fn serve_routes(route: impl Fn(&str) -> Vec<u8> + Send + Sync + 'static) -> Server {
    let route = Arc::new(route);
    start(move |listener, requests| async move {
        while let Ok((stream, _)) = listener.accept().await {
            let (route, requests) = (Arc::clone(&route), Arc::clone(&requests));
            tokio::spawn(async move { exchange(stream, &requests, |path| route(path)).await });
        }
    })
}

/// Serves these files by path, which may name the address of the server.
pub(crate) fn serve_files(files: impl FnOnce(&str) -> Vec<(String, Vec<u8>)>) -> Server {
    let known = Arc::new(OnceLock::<HashMap<String, Vec<u8>>>::new());
    let served = known.clone();
    let server = serve_routes(move |path| match served.get().and_then(|it| it.get(path)) {
        Some(body) => response("200 OK", &[], body),
        None => response("404 Not Found", &[], b""),
    });
    let _ = known.set(files(&server.origin).into_iter().collect());
    server
}

fn start<F: std::future::Future<Output = ()> + Send + 'static>(
    accept: impl FnOnce(tokio::net::TcpListener, Arc<Mutex<Vec<String>>>) -> F,
) -> Server {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let listener = tokio::net::TcpListener::from_std(listener).unwrap();
    let requests = Arc::new(Mutex::new(Vec::new()));
    let task = tokio::spawn(accept(listener, Arc::clone(&requests)));
    Server {
        origin,
        requests,
        task,
    }
}

async fn exchange(
    mut stream: tokio::net::TcpStream,
    requests: &Mutex<Vec<String>>,
    respond: impl FnOnce(&str) -> Vec<u8>,
) {
    let mut head = Vec::new();
    let mut buffer = [0_u8; 1024];
    while !head.windows(4).any(|end| end == b"\r\n\r\n") {
        match stream.read(&mut buffer).await {
            Ok(0) | Err(_) => return,
            Ok(read) => head.extend_from_slice(&buffer[..read]),
        }
    }
    let head = String::from_utf8_lossy(&head).into_owned();
    let response = respond(request_path(&head));
    requests.lock().unwrap().push(head);
    let _ = stream.write_all(&response).await;
    let _ = stream.shutdown().await;
}

fn request_path(head: &str) -> &str {
    head.split_whitespace().nth(1).unwrap_or_default()
}

impl Server {
    pub(crate) fn url(&self, path: &str) -> String {
        format!("{}{path}", self.origin)
    }

    /// Request paths received so far.
    pub(crate) fn paths(&self) -> Vec<String> {
        let requests = self.requests.lock().unwrap();
        requests
            .iter()
            .map(|head| request_path(head).to_owned())
            .collect()
    }

    pub(crate) fn finish(self) -> Vec<String> {
        self.task.abort();
        std::mem::take(&mut *self.requests.lock().unwrap())
    }
}
