use anyhow::{anyhow, bail, Result};
use reqwest::multipart;
use serde::Serialize;
use serde_json::Value;
use std::path::Path;
use std::time::Duration;

pub struct OrchestratorClient {
    base_url: String,
    http: reqwest::Client,
}

impl OrchestratorClient {
    pub fn from_env() -> Result<Self> {
        let base_url = std::env::var("RADIOBOX_ORCHESTRATOR_URL")
            .unwrap_or_else(|_| "http://radiobox-vm.local:8080".to_string());

        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .build()?;

        Ok(Self { base_url, http })
    }

    pub async fn health(&self) -> Result<Value> {
        let response = self
            .http
            .get(self.url("/health"))
            .send()
            .await
            .map_err(|e| self.map_transport_error(e))?;
        Ok(response.json::<Value>().await?)
    }

    pub async fn play_live_radio(&self, station: &str) -> Result<Value> {
        self.post_json(
            "/mcp/tools/play_live_radio",
            &serde_json::json!({
                "station": station,
                "heard_text": format!("play {station}"),
            }),
        )
        .await
    }

    pub async fn play_podcast(&self, podcast: &str) -> Result<Value> {
        self.post_json(
            "/mcp/tools/play_podcast",
            &serde_json::json!({
                "podcast": podcast,
                "heard_text": format!("play {podcast}"),
            }),
        )
        .await
    }

    pub async fn say(&self, text: &str) -> Result<(String, Value)> {
        self.post_json_with_tool("/say", &serde_json::json!({ "text": text }))
            .await
    }

    pub async fn listen(&self, path: &Path, bytes: Vec<u8>) -> Result<(String, Value)> {
        let part = multipart::Part::bytes(bytes)
            .file_name(
                path.file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or("utterance.wav")
                    .to_string(),
            )
            .mime_str("audio/wav")?;
        let form = multipart::Form::new().part("file", part);

        self.send_with_tool(self.http.post(self.url("/listen")).multipart(form))
            .await
    }

    pub async fn voice_warmup(&self) -> Result<Value> {
        self.send(self.http.post(self.url("/voice/warmup"))).await
    }

    async fn post_json<T>(&self, path: &str, body: &T) -> Result<Value>
    where
        T: Serialize + ?Sized,
    {
        let (_, result) = self.post_json_with_tool(path, body).await?;
        Ok(result)
    }

    async fn post_json_with_tool<T>(&self, path: &str, body: &T) -> Result<(String, Value)>
    where
        T: Serialize + ?Sized,
    {
        self.send_with_tool(self.http.post(self.url(path)).json(body))
            .await
    }

    async fn send(&self, request: reqwest::RequestBuilder) -> Result<Value> {
        let (_, result) = self.send_with_tool(request).await?;
        Ok(result)
    }

    async fn send_with_tool(&self, request: reqwest::RequestBuilder) -> Result<(String, Value)> {
        let response = request
            .send()
            .await
            .map_err(|error| self.map_transport_error(error))?;
        let status = response.status();
        let envelope: Value = response.json().await?;

        if status.is_success() && envelope.get("ok").and_then(Value::as_bool) == Some(true) {
            let tool = envelope
                .get("tool")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let result = envelope.get("result").cloned().unwrap_or(Value::Null);
            return Ok((tool, result));
        }

        let message = envelope
            .get("error")
            .and_then(|error| error.get("message"))
            .and_then(Value::as_str)
            .unwrap_or("orchestrator request failed");
        bail!(message.to_string())
    }

    fn map_transport_error(&self, error: reqwest::Error) -> anyhow::Error {
        if error.is_connect() || error.is_timeout() {
            return anyhow!(
                "orchestrator unreachable at {} — set RADIOBOX_ORCHESTRATOR_URL or start the orchestrator container",
                self.base_url
            );
        }

        error.into()
    }

    fn url(&self, path: &str) -> String {
        format!("{}{}", self.base_url.trim_end_matches('/'), path)
    }
}
