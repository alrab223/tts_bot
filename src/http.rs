use anyhow::{bail, Result};
use futures_util::StreamExt;
use std::{path::Path, time::Duration};
use tokio::io::AsyncWriteExt;

pub fn client() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(3))
        .timeout(Duration::from_secs(20))
        .read_timeout(Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::limited(5))
        .build()?)
}

pub async fn send(request: reqwest::RequestBuilder) -> Result<reqwest::Response> {
    match request.send().await {
        Ok(response) => {
            if !response.status().is_success() {
                tracing::warn!(
                    event = "http_status_failed",
                    status = response.status().as_u16()
                );
            }
            Ok(response.error_for_status()?)
        }
        Err(error) => {
            tracing::warn!(
                event = "http_request_failed",
                timeout = error.is_timeout(),
                connect = error.is_connect()
            );
            Err(error.into())
        }
    }
}

pub async fn bytes(response: reqwest::Response, limit: usize) -> Result<Vec<u8>> {
    if response
        .content_length()
        .is_some_and(|size| size > limit as u64)
    {
        bail!("HTTP応答の容量上限を超えました");
    }
    let mut data = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        if data.len().saturating_add(chunk.len()) > limit {
            bail!("HTTP応答の容量上限を超えました");
        }
        data.extend_from_slice(&chunk);
    }
    Ok(data)
}

pub async fn download(client: &reqwest::Client, url: &str, path: &Path, limit: u64) -> Result<()> {
    let response = send(client.get(url)).await?;
    if response.content_length().is_some_and(|size| size > limit) {
        bail!("音声ファイルの容量上限を超えました");
    }
    let mut file = tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .await?;
    let mut total = 0u64;
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        total = total.saturating_add(chunk.len() as u64);
        if total > limit {
            bail!("音声ファイルの容量上限を超えました");
        }
        file.write_all(&chunk).await?;
    }
    file.flush().await?;
    Ok(())
}
