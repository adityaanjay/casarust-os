use serde_json::Value;
use std::path::PathBuf;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;

/// Minimal Docker Engine API client over the unix socket.
/// Implements only the HTTP/1.1 subset Docker needs: request line, Host header,
/// Content-Length bodies, and both Content-Length and chunked responses.
pub struct DockerClient {
    socket: PathBuf,
    pub api_version: String,
}

#[derive(Debug)]
pub struct HttpResponse {
    pub status: u16,
    pub body: Vec<u8>,
}

impl DockerClient {
    pub fn detect() -> Option<Self> {
        let candidates = ["/var/run/docker.sock", "/run/docker.sock"];
        for c in candidates {
            if PathBuf::from(c).exists() {
                return Some(Self {
                    socket: PathBuf::from(c),
                    api_version: "v1.43".to_string(),
                });
            }
        }
        None
    }

    #[cfg(test)]
    pub fn for_testing(socket: PathBuf) -> Self {
        Self {
            socket,
            api_version: "v1.43".to_string(),
        }
    }

    pub async fn request(
        &self,
        method: &str,
        path: &str,
        body: Option<&Value>,
    ) -> Result<HttpResponse, String> {
        let payload = body.map(|b| b.to_string());
        self.raw_request(method, path, payload.as_deref(), "application/json")
            .await
    }

    pub async fn raw_request(
        &self,
        method: &str,
        path: &str,
        body: Option<&str>,
        content_type: &str,
    ) -> Result<HttpResponse, String> {
        let mut stream = UnixStream::connect(&self.socket).await.map_err(|e| {
            format!(
                "cannot connect to docker socket {}: {e}",
                self.socket.display()
            )
        })?;
        let payload = body.unwrap_or("");
        let req = format!(
            "{method} {path} HTTP/1.1\r\nHost: docker\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            payload.len()
        );
        stream
            .write_all(req.as_bytes())
            .await
            .map_err(|e| e.to_string())?;
        if !payload.is_empty() {
            stream
                .write_all(payload.as_bytes())
                .await
                .map_err(|e| e.to_string())?;
        }
        read_http_response(stream).await
    }

    // ---- Docker endpoints ----

    pub async fn version(&self) -> Result<Value, String> {
        let r = self
            .request("GET", &format!("/{}/version", self.api_version), None)
            .await?;
        expect_json(r)
    }

    pub async fn info(&self) -> Result<Value, String> {
        let r = self
            .request("GET", &format!("/{}/info", self.api_version), None)
            .await?;
        expect_json(r)
    }

    pub async fn containers(&self, all: bool) -> Result<Value, String> {
        let r = self
            .request(
                "GET",
                &format!("/{}/containers/json?all={}", self.api_version, all),
                None,
            )
            .await?;
        expect_json(r)
    }

    pub async fn container_start(&self, id: &str) -> Result<(), String> {
        let r = self
            .request(
                "POST",
                &format!("/{}/containers/{}/start", self.api_version, id),
                None,
            )
            .await?;
        if r.status == 204 || r.status == 304 {
            Ok(())
        } else {
            Err(format!(
                "start failed with status {}: {}",
                r.status,
                String::from_utf8_lossy(&r.body)
            ))
        }
    }

    pub async fn container_stop(&self, id: &str) -> Result<(), String> {
        let r = self
            .request(
                "POST",
                &format!("/{}/containers/{}/stop?t=10", self.api_version, id),
                None,
            )
            .await?;
        if r.status == 204 || r.status == 304 {
            Ok(())
        } else {
            Err(format!(
                "stop failed with status {}: {}",
                r.status,
                String::from_utf8_lossy(&r.body)
            ))
        }
    }

    pub async fn container_restart(&self, id: &str) -> Result<(), String> {
        let r = self
            .request(
                "POST",
                &format!("/{}/containers/{}/restart", self.api_version, id),
                None,
            )
            .await?;
        if r.status == 204 {
            Ok(())
        } else {
            Err(format!("restart failed with status {}", r.status))
        }
    }

    pub async fn container_remove(&self, id: &str, force: bool) -> Result<(), String> {
        let r = self
            .request(
                "DELETE",
                &format!(
                    "/{}/containers/{}?force={}&v=true",
                    self.api_version, id, force
                ),
                None,
            )
            .await?;
        if r.status == 204 {
            Ok(())
        } else {
            Err(format!(
                "remove failed with status {}: {}",
                r.status,
                String::from_utf8_lossy(&r.body)
            ))
        }
    }

    pub async fn container_logs(&self, id: &str, tail: u32) -> Result<String, String> {
        let r = self
            .raw_request(
                "GET",
                &format!(
                    "/{}/containers/{}/logs?stdout=true&stderr=true&tail={}",
                    self.api_version, id, tail
                ),
                None,
                "text/plain",
            )
            .await?;
        if r.status != 200 {
            return Err(format!("logs failed with status {}", r.status));
        }
        Ok(decode_docker_log_stream(&r.body))
    }

    pub async fn images(&self) -> Result<Value, String> {
        let r = self
            .request("GET", &format!("/{}/images/json", self.api_version), None)
            .await?;
        expect_json(r)
    }

    /// Pull an image; Docker streams progress as JSON lines. Returns the final status.
    pub async fn image_pull(&self, image: &str) -> Result<Value, String> {
        let r = self
            .raw_request(
                "POST",
                &format!(
                    "/{}/images/create?fromImage={}",
                    self.api_version,
                    urlencode(image)
                ),
                None,
                "application/json",
            )
            .await?;
        if r.status != 200 {
            return Err(format!(
                "pull failed with status {}: {}",
                r.status,
                String::from_utf8_lossy(&r.body)
            ));
        }
        let text = String::from_utf8_lossy(&r.body);
        let mut last = Value::Null;
        for line in text.lines() {
            if line.trim().is_empty() {
                continue;
            }
            if let Ok(v) = serde_json::from_str::<Value>(line) {
                last = v;
            }
        }
        if last.get("error").is_some() {
            return Err(last["error"].as_str().unwrap_or("pull failed").to_string());
        }
        Ok(last)
    }

    #[allow(dead_code)]
    pub async fn image_remove(&self, image: &str) -> Result<(), String> {
        let r = self
            .request(
                "DELETE",
                &format!("/{}/images/{}", self.api_version, urlencode(image)),
                None,
            )
            .await?;
        if r.status == 200 {
            Ok(())
        } else {
            Err(format!("image remove failed with status {}", r.status))
        }
    }

    /// Create a container for an app and return its id.
    pub async fn create_container(
        &self,
        name: &str,
        image: &str,
        ports: &[(u16, u16)],
        volumes: &[(String, String)],
        envs: &[(String, String)],
    ) -> Result<String, String> {
        let mut port_bindings = serde_json::Map::new();
        let mut exposed = serde_json::Map::new();
        for (host, container) in ports {
            let key = format!("{}/tcp", container);
            exposed.insert(key.clone(), Value::Object(serde_json::Map::new()));
            port_bindings.insert(
                key,
                Value::Array(vec![Value::Object({
                    let mut m = serde_json::Map::new();
                    m.insert("HostPort".to_string(), Value::String(host.to_string()));
                    m
                })]),
            );
        }
        let mut binds: Vec<Value> = Vec::new();
        for (host, container) in volumes {
            binds.push(Value::String(format!("{host}:{container}")));
        }
        let env_list: Vec<Value> = envs
            .iter()
            .map(|(k, v)| Value::String(format!("{k}={v}")))
            .collect();

        let payload = serde_json::json!({
            "Image": image,
            "HostConfig": {
                "PortBindings": Value::Object(port_bindings),
                "Binds": binds,
                "RestartPolicy": { "Name": "unless-stopped" },
                "Privileged": false,
            },
            "ExposedPorts": Value::Object(exposed),
            "Env": env_list,
        });
        let r = self
            .request(
                "POST",
                &format!(
                    "/{}/containers/create?name={}",
                    self.api_version,
                    urlencode(name)
                ),
                Some(&payload),
            )
            .await?;
        if r.status != 201 {
            return Err(format!(
                "container create failed with status {}: {}",
                r.status,
                String::from_utf8_lossy(&r.body)
            ));
        }
        let v = serde_json::from_slice::<Value>(&r.body).map_err(|e| e.to_string())?;
        v.get("Id")
            .and_then(|i| i.as_str())
            .map(|s| s.to_string())
            .ok_or_else(|| "no container id in response".to_string())
    }
}

fn expect_json(r: HttpResponse) -> Result<Value, String> {
    if r.status != 200 {
        return Err(format!("docker api returned status {}", r.status));
    }
    serde_json::from_slice(&r.body).map_err(|e| format!("invalid docker response: {e}"))
}

fn urlencode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z'
            | b'a'..=b'z'
            | b'0'..=b'9'
            | b'-'
            | b'_'
            | b'.'
            | b'~'
            | b':'
            | b'/'
            | b'@' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Decode Docker's multiplexed stdout/stderr stream (0x01/0x02 frame headers)
/// into plain text; returns raw text when the body is not framed.
pub fn decode_docker_log_stream(body: &[u8]) -> String {
    let mut out = String::new();
    let mut pos = 0usize;
    while pos < body.len() {
        let b = body[pos];
        if b == 0x01 || b == 0x02 {
            if pos + 8 > body.len() {
                break;
            }
            let len =
                u32::from_be_bytes([body[pos + 4], body[pos + 5], body[pos + 6], body[pos + 7]])
                    as usize;
            let start = pos + 8;
            let end = (start + len).min(body.len());
            out.push_str(&String::from_utf8_lossy(&body[start..end]));
            pos = end;
        } else {
            out.push_str(&String::from_utf8_lossy(&body[pos..]));
            break;
        }
    }
    out
}

async fn read_http_response(mut stream: UnixStream) -> Result<HttpResponse, String> {
    let mut buf: Vec<u8> = Vec::with_capacity(8 * 1024);
    let mut chunk = [0u8; 8192];
    // read headers first
    let header_end;
    loop {
        let n = stream.read(&mut chunk).await.map_err(|e| e.to_string())?;
        if n == 0 {
            return Err("connection closed before headers".to_string());
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = find_header_end(&buf) {
            header_end = pos;
            break;
        }
        if buf.len() > 1024 * 1024 {
            return Err("headers too large".to_string());
        }
    }
    let head = String::from_utf8_lossy(&buf[..header_end]).into_owned();
    let status: u16 = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| "invalid status line".to_string())?;

    let mut body: Vec<u8> = buf[header_end + 4..].to_vec();
    let lower = head.to_ascii_lowercase();
    let chunked = lower.contains("transfer-encoding: chunked");
    if chunked {
        loop {
            if let Some(decoded) = try_decode_chunked(&body) {
                return Ok(HttpResponse {
                    status,
                    body: decoded,
                });
            }
            let n = stream.read(&mut chunk).await.map_err(|e| e.to_string())?;
            if n == 0 {
                return Ok(HttpResponse {
                    status,
                    body: try_decode_chunked(&body).unwrap_or(body),
                });
            }
            body.extend_from_slice(&chunk[..n]);
        }
    } else if let Some(len) = content_length(&head) {
        while body.len() < len {
            let n = stream.read(&mut chunk).await.map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            body.extend_from_slice(&chunk[..n]);
        }
        body.truncate(len);
    } else {
        // read until EOF (Connection: close)
        loop {
            let n = stream.read(&mut chunk).await.map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            body.extend_from_slice(&chunk[..n]);
        }
    }
    Ok(HttpResponse { status, body })
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

fn content_length(head: &str) -> Option<usize> {
    head.to_ascii_lowercase()
        .lines()
        .find(|l| l.starts_with("content-length:"))
        .and_then(|l| l.split(':').nth(1))
        .and_then(|v| v.trim().parse().ok())
}

fn try_decode_chunked(body: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    loop {
        let line_end = body[pos..].windows(2).position(|w| w == b"\r\n")? + pos;
        let size_str = String::from_utf8_lossy(&body[pos..line_end]).into_owned();
        let size = usize::from_str_radix(size_str.trim().split(';').next()?, 16).ok()?;
        pos = line_end + 2;
        if size == 0 {
            return Some(out);
        }
        if pos + size + 2 > body.len() {
            return None;
        }
        out.extend_from_slice(&body[pos..pos + size]);
        pos += size + 2;
    }
}
