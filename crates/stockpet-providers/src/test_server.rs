//! 시험용 가짜 증권사 서버. 실제 증권사 서버는 시험에서 부르지 않는다 (설계서 11장).

use futures_util::{SinkExt, StreamExt};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::Message;

pub struct RestRequest {
    /// 쿼리를 뺀 주소.
    pub path: String,
    pub auth: String,
    pub account: String,
    pub body: String,
}

pub struct Reply {
    status: u16,
    headers: String,
    body: String,
}

impl Reply {
    pub fn status(status: u16) -> Self {
        Self {
            status,
            headers: String::new(),
            body: String::new(),
        }
    }

    pub fn ok(body: &str) -> Self {
        Self {
            body: body.into(),
            ..Self::status(200)
        }
    }

    /// `n`번째 토큰 발급 응답.
    pub fn token(n: usize) -> Self {
        Self::ok(&format!(
            r#"{{"access_token":"token-{n}","token_type":"Bearer","expires_in":86400}}"#
        ))
    }

    pub fn header(mut self, name: &str, value: &str) -> Self {
        self.headers += &format!("{name}: {value}\r\n");
        self
    }
}

pub struct RestServer {
    port: u16,
    paths: Arc<Mutex<Vec<String>>>,
}

fn issued(paths: &[String]) -> usize {
    paths.iter().filter(|p| *p == "/oauth2/token").count()
}

impl RestServer {
    /// `handler`는 요청과 지금까지의 토큰 발급 횟수(이번 포함)를 받는다.
    pub async fn start(
        handler: impl Fn(&RestRequest, usize) -> Reply + Send + Sync + 'static,
    ) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let paths = Arc::new(Mutex::new(Vec::new()));
        let seen = paths.clone();
        let handler = Arc::new(handler);
        tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                tokio::spawn(serve(socket, handler.clone(), seen.clone()));
            }
        });
        Self { port, paths }
    }

    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    pub fn paths(&self) -> Vec<String> {
        self.paths.lock().unwrap().clone()
    }

    pub fn issued(&self) -> usize {
        issued(&self.paths())
    }
}

async fn serve(
    mut socket: TcpStream,
    handler: Arc<impl Fn(&RestRequest, usize) -> Reply>,
    seen: Arc<Mutex<Vec<String>>>,
) {
    let mut data = Vec::new();
    let mut chunk = [0; 4096];
    let (head, start, length) = loop {
        let Ok(n @ 1..) = socket.read(&mut chunk).await else {
            return;
        };
        data.extend_from_slice(&chunk[..n]);
        let text = String::from_utf8_lossy(&data).into_owned();
        if let Some(end) = text.find("\r\n\r\n") {
            let head = text[..end].to_string();
            let length: usize = field(&head, "content-length").parse().unwrap_or(0);
            break (head, end + 4, end + 4 + length);
        }
    };
    while data.len() < length {
        let Ok(n @ 1..) = socket.read(&mut chunk).await else {
            return;
        };
        data.extend_from_slice(&chunk[..n]);
    }
    let target = head.split(' ').nth(1).unwrap_or_default();
    let request = RestRequest {
        path: target.split('?').next().unwrap_or_default().into(),
        auth: field(&head, "authorization"),
        account: field(&head, "x-tossinvest-account"),
        body: String::from_utf8_lossy(&data[start..]).into_owned(),
    };
    let count = {
        let mut seen = seen.lock().unwrap();
        seen.push(request.path.clone());
        issued(&seen)
    };
    let reply = handler(&request, count);
    let response = format!(
        "HTTP/1.1 {} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n{}\r\n{}",
        reply.status,
        reply.body.len(),
        reply.headers,
        reply.body
    );
    let _ = socket.write_all(response.as_bytes()).await;
}

fn field(head: &str, name: &str) -> String {
    head.lines()
        .filter_map(|line| line.split_once(": "))
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.into())
        .unwrap_or_default()
}

pub struct StreamServer {
    port: u16,
    auths: Arc<Mutex<Vec<String>>>,
}

impl StreamServer {
    /// 연결마다 구독 선언을 받은 뒤 정해진 프레임을 차례로 보낸다.
    pub async fn start(scripts: Vec<Vec<&'static str>>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let auths = Arc::new(Mutex::new(Vec::new()));
        let seen = auths.clone();
        tokio::spawn(async move {
            for script in scripts {
                let (socket, _) = listener.accept().await.unwrap();
                #[allow(clippy::result_large_err)] // tungstenite가 정한 콜백 형식
                let on_request =
                    |request: &Request, response: Response| -> Result<Response, ErrorResponse> {
                        let auth = request.headers()["authorization"].to_str().unwrap();
                        seen.lock().unwrap().push(auth.to_string());
                        Ok(response)
                    };
                let mut socket = tokio_tungstenite::accept_hdr_async(socket, on_request)
                    .await
                    .unwrap();
                let _declaration = socket.next().await;
                for frame in script {
                    let _ = socket.send(Message::text(frame)).await;
                }
                // 상대가 끊을 때까지 기다린다.
                while let Some(Ok(_)) = socket.next().await {}
            }
        });
        Self { port, auths }
    }

    pub fn url(&self) -> String {
        format!("ws://127.0.0.1:{}", self.port)
    }

    pub fn auths(&self) -> Vec<String> {
        self.auths.lock().unwrap().clone()
    }
}
