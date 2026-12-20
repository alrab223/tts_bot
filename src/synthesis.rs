use crate::{
    cache::{CachedAudio, DiskCache},
    config::Config,
    dictionary::Dictionary,
    http,
    store::Sound,
    text::{self, Part, TextProcessor},
};
use anyhow::{bail, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};
use tokio::{io::AsyncWriteExt, sync::Semaphore};

pub const SOUND_EXTENSIONS: &[&str] = &["aac", "flac", "m4a", "mp3", "ogg", "opus", "wav"];

pub struct Clip {
    pub path: PathBuf,
    pub volume: f32,
    // pinを再生終了まで所有し、他サーバーの掃除から保護する。
    pub _cached: Option<CachedAudio>,
}

impl Clip {
    pub fn sound(path: PathBuf, volume: f32) -> Self {
        Self {
            path,
            volume,
            _cached: None,
        }
    }
}

pub struct Synthesizer {
    pub config: Arc<Config>,
    pub client: reqwest::Client,
    pub dictionary: Dictionary,
    pub text: TextProcessor,
    audio_root: PathBuf,
    cache: Arc<DiskCache>,
    permits: Semaphore,
}

impl Synthesizer {
    pub fn new(config: Arc<Config>) -> Result<Self> {
        let audio_root = config.data.join("audio");
        std::fs::create_dir_all(&audio_root)?;
        let audio_root = audio_root.canonicalize()?;
        Ok(Self {
            cache: DiskCache::new(
                config.data.join("cache/rust-v2"),
                config.cache_bytes,
                config.cache_age_secs,
            )?,
            permits: Semaphore::new(config.synthesis_concurrency),
            audio_root,
            config,
            client: http::client()?,
            dictionary: Dictionary::new(),
            text: TextProcessor::new()?,
        })
    }

    pub fn audio_path(&self, value: &str) -> Result<PathBuf> {
        let path = self.config.data.join(value).canonicalize()?;
        if !path.starts_with(&self.audio_root) || !path.is_file() {
            bail!("SEがdata/audio内に見つかりません");
        }
        Ok(path)
    }

    pub async fn render(&self, text: &str, sounds: &[Sound]) -> Result<Vec<Clip>> {
        let _permit = self.permits.acquire().await?;
        let rules = self.dictionary.snapshot();
        let mut clips = Vec::new();
        for part in text::split_sounds(text, sounds) {
            match part {
                Part::Sound(sound) => match self.audio_path(&sound.path) {
                    Ok(path) => clips.push(Clip::sound(path, sound.volume)),
                    Err(_) => {
                        tracing::warn!(event = "missing_sound", "登録されたSEが見つかりません")
                    }
                },
                Part::Text(part) => {
                    let replaced = text::replace(part, &rules, self.config.max_render_chars)?;
                    if !replaced.trim().is_empty() {
                        let cached = self.gtts(&replaced).await?;
                        clips.push(Clip {
                            path: cached.path.clone(),
                            volume: 0.5,
                            _cached: Some(cached),
                        });
                    }
                }
            }
        }
        Ok(clips)
    }

    async fn gtts(&self, text: &str) -> Result<CachedAudio> {
        let key = format!(
            "{:x}",
            Sha256::digest(format!("gtts-2.5.4-ja-com-normal-v1\0{text}").as_bytes())
        );
        if let Some(cached) = self.cache.find_async(key.clone()).await? {
            return Ok(cached);
        }
        let tokens = self.text.gtts_tokens(text);
        if tokens.is_empty() {
            bail!("前処理後に読み上げ可能な文字がありません");
        }
        let cache_root = self.cache.root().to_owned();
        let temporary = tokio::task::spawn_blocking(move || {
            tempfile::Builder::new()
                .prefix("rust-tts-")
                .tempfile_in(cache_root)
        })
        .await??;
        let mut file = tokio::fs::OpenOptions::new()
            .write(true)
            .open(temporary.path())
            .await?;
        let mut written = 0usize;
        for token in tokens {
            let parameter = serde_json::to_string(&json!([token, "ja", null, "null"]))?;
            let rpc = serde_json::to_string(&json!([[["jQ1olc", parameter, null, "generic"]]]))?;
            let request = self.client.post("https://translate.google.com/_/TranslateWebserverUi/data/batchexecute")
                .header("Referer", "http://translate.google.com/")
                .header("User-Agent", "Mozilla/5.0 (Windows NT 10.0; WOW64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/47.0.2526.106 Safari/537.36")
                .form(&[("f.req", rpc)]);
            let response =
                http::bytes(http::send(request).await?, self.config.response_bytes).await?;
            let response = std::str::from_utf8(&response)?;
            let mut found = false;
            // batchexecuteのXSSI prefixと長さ行を飛ばし、RPCのJSON行だけを読む。
            for line in response.lines().filter(|line| line.contains("jQ1olc")) {
                let value: Value = serde_json::from_str(line)?;
                let rows = value.as_array().context("gTTS応答が変更されています")?;
                for row in rows {
                    if row.get(1).and_then(Value::as_str) != Some("jQ1olc") {
                        continue;
                    }
                    let inner: Value = serde_json::from_str(
                        row.get(2)
                            .and_then(Value::as_str)
                            .context("gTTS音声がありません")?,
                    )?;
                    let encoded = inner
                        .get(0)
                        .and_then(Value::as_str)
                        .context("gTTS音声がありません")?;
                    let audio = STANDARD.decode(encoded)?;
                    written = written.saturating_add(audio.len());
                    if written > self.config.response_bytes {
                        bail!("合成音声の容量上限を超えました");
                    }
                    file.write_all(&audio).await?;
                    found |= !audio.is_empty();
                }
            }
            if !found {
                bail!("gTTS応答に音声がありません");
            }
        }
        file.flush().await?;
        drop(file);
        self.cache.install_async(key, temporary).await
    }
}

pub fn valid_volume(volume: f32) -> bool {
    volume.is_finite() && (0.0..=1.0).contains(&volume)
}
pub fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|v| v.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
}
