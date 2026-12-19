use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

pub fn tool_use(id: &str, code: &str) -> Value {
    json!({
        "id": format!("msg_{id}"), "type": "message", "role": "assistant", "model": "claude-opus-5-5",
        "stop_reason": "tool_use",
        "content": [
            {"type": "thinking", "thinking": "", "signature": "sig"},
            {"type": "tool_use", "id": id, "name": "code", "input": {"code": code}}
        ],
        "usage": {"input_tokens": 100, "output_tokens": 50, "cache_read_input_tokens": 1000, "cache_creation_input_tokens": 10}
    })
}

type Requests = Arc<Mutex<Vec<(String, Value)>>>;
pub fn serve(responses: Vec<Value>) -> (String, Requests) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = format!("http://{}", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let seen2 = seen.clone();
    std::thread::spawn(move || {
        let mut responses = responses.into_iter();
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut headers = String::new();
            let mut len = 0usize;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap() == 0 {
                    break;
                }
                let l = line.to_ascii_lowercase();
                headers.push_str(&l);
                if let Some(v) = l.strip_prefix("content-length:") {
                    len = v.trim().parse().unwrap();
                }
                if line == "\r\n" {
                    break;
                }
            }
            // A model listing is the only request without a body.
            if len == 0 && !headers.starts_with("get ") {
                continue;
            }
            let mut body = vec![0; len];
            reader.read_exact(&mut body).unwrap();
            let body = if len == 0 { Value::Null } else { serde_json::from_slice(&body).unwrap() };
            seen2.lock().unwrap().push((headers, body));
            let response = responses.next().expect("unexpected extra request");
            let status = match response["mock_status"].as_u64() {
                Some(400) => "400 Bad Request",
                Some(422) => "422 Unprocessable Entity",
                _ => "200 OK",
            };
            let (kind, resp) = match response {
                Value::String(data) => ("text/event-stream", data),
                value => ("application/json", value.to_string()),
            };
            write!(
                stream,
                "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{resp}",
                resp.len()
            )
            .unwrap();
        }
    });
    (addr, seen)
}

pub fn tool_result_text(req: &Value) -> String {
    let last = req["messages"].as_array().unwrap().last().unwrap();
    last["content"].as_array().unwrap().iter().map(|b| b.to_string()).collect::<Vec<_>>().join("\n")
}

pub fn tempdir() -> String {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let p = std::env::temp_dir().join(format!("cody-test-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    let _ = std::fs::remove_dir_all(&p);
    p.to_string_lossy().into_owned()
}

pub fn final_reply() -> Value {
    json!({"id":"end","model":"test","content":[{"type":"text","text":"OK"}],
        "stop_reason":"end_turn","usage":{"input_tokens":20,"output_tokens":4}})
}
