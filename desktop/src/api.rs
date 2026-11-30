//! Talks to the local backend over HTTP on plain threads, so the UI thread never blocks.
use crate::runtime::Runtime;
use reqwest::{blocking::Client, Method};
use serde_json::Value;
use std::{
    future::Future,
    io::{BufRead, BufReader},
    path::Path,
    sync::Arc,
    time::Duration,
};

#[derive(Clone)]
pub struct Api {
    runtime: Arc<Runtime>,
    client: Client,
}

/// Runs blocking work on its own thread and hands the result back to a GPUI task.
pub fn background<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> impl Future<Output = Result<T, String>> {
    let (sender, receiver) = futures::channel::oneshot::channel();
    std::thread::spawn(move || {
        let _ = sender.send(work());
    });
    async move {
        receiver
            .await
            .unwrap_or_else(|_| Err("The request stopped unexpectedly.".into()))
    }
}

fn check(response: reqwest::blocking::Response) -> Result<reqwest::blocking::Response, String> {
    if response.status().is_success() {
        return Ok(response);
    }
    let status = response.status().as_u16();
    let detail = response
        .json::<Value>()
        .ok()
        .and_then(|body| body.get("detail")?.as_str().map(String::from));
    Err(detail.unwrap_or(format!("Error {status}")))
}

impl Api {
    pub fn new(runtime: Arc<Runtime>) -> Self {
        let client = Client::builder()
            .no_proxy()
            .connect_timeout(Duration::from_secs(10))
            .timeout(None)
            .build()
            .expect("The HTTP client could not start.");
        Self { runtime, client }
    }

    fn request(&self, method: Method, path: &str) -> Result<reqwest::blocking::RequestBuilder, String> {
        let connection = self.runtime.connection()?;
        Ok(self
            .client
            .request(method, format!("{}{}", connection.base_url, path))
            .bearer_auth(connection.token))
    }

    fn send(&self, builder: reqwest::blocking::RequestBuilder) -> Result<reqwest::blocking::Response, String> {
        check(builder.send().map_err(|e| format!("The local workspace did not answer: {e}"))?)
    }

    pub fn json(&self, method: Method, path: &str, body: Option<Value>) -> Result<Value, String> {
        let mut builder = self.request(method, path)?;
        if let Some(body) = body {
            builder = builder.json(&body);
        }
        let response = self.send(builder)?;
        let text = response.text().map_err(|e| e.to_string())?;
        if text.is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_str(&text).map_err(|e| e.to_string())
    }

    pub fn get(&self, path: &str) -> Result<Value, String> {
        self.json(Method::GET, path, None)
    }

    pub fn post(&self, path: &str, body: Option<Value>) -> Result<Value, String> {
        self.json(Method::POST, path, body)
    }

    /// Setup polling gives up after 15 seconds so a stuck backend shows an error instead of hanging.
    pub fn quick(&self, method: Method, path: &str) -> Result<Value, String> {
        let response = self.send(self.request(method, path)?.timeout(Duration::from_secs(15)))?;
        response.json().or(Ok(Value::Null))
    }

    pub fn bytes(&self, method: Method, path: &str) -> Result<Vec<u8>, String> {
        let response = self.send(self.request(method, path)?)?;
        Ok(response.bytes().map_err(|e| e.to_string())?.to_vec())
    }

    pub fn upload_file(&self, path: &str, file: &Path) -> Result<Value, String> {
        let form = reqwest::blocking::multipart::Form::new()
            .file("file", file)
            .map_err(|e| format!("{} could not be read: {e}", file.display()))?;
        let response = self.send(self.request(Method::POST, path)?.multipart(form))?;
        response.json().map_err(|e| e.to_string())
    }

    pub fn upload_bytes(&self, path: &str, name: &str, bytes: Vec<u8>) -> Result<Value, String> {
        let part = reqwest::blocking::multipart::Part::bytes(bytes).file_name(name.to_string());
        let form = reqwest::blocking::multipart::Form::new().part("file", part);
        let response = self.send(self.request(Method::POST, path)?.multipart(form))?;
        response.json().map_err(|e| e.to_string())
    }

    /// Streams a run's server-sent events; the channel closes when the run ends.
    pub fn stream(&self, path: String) -> futures::channel::mpsc::UnboundedReceiver<Result<Value, String>> {
        let (sender, receiver) = futures::channel::mpsc::unbounded();
        let api = self.clone();
        std::thread::spawn(move || {
            let result = (|| -> Result<(), String> {
                let response = api.send(api.request(Method::GET, &path)?)?;
                for line in BufReader::new(response).lines() {
                    let line = line.map_err(|e| format!("The response stream stopped: {e}"))?;
                    if let Some(data) = line.strip_prefix("data: ") {
                        let event = serde_json::from_str(data).map_err(|e| e.to_string())?;
                        if sender.unbounded_send(Ok(event)).is_err() {
                            return Ok(());
                        }
                    }
                }
                Ok(())
            })();
            if let Err(error) = result {
                let _ = sender.unbounded_send(Err(error));
            }
        });
        receiver
    }
}
