use anyhow::{bail, Context, Result};
use std::{env, path::PathBuf};

#[derive(Clone)]
pub struct Config {
    pub data: PathBuf,
    pub ffmpeg: String,
    pub queue_limit: usize,
    pub max_sessions: usize,
    pub synthesis_concurrency: usize,
    pub cache_bytes: u64,
    pub cache_age_secs: u64,
    pub response_bytes: usize,
    pub dictionary_bytes: usize,
    pub max_render_chars: usize,
    pub command_guild: Option<u64>,
}

fn number<T: std::str::FromStr>(name: &str, default: T) -> Result<T> {
    match env::var(name) {
        Ok(value) => value
            .parse()
            .map_err(|_| anyhow::anyhow!("{name}が不正です")),
        Err(_) => Ok(default),
    }
}

impl Config {
    pub fn from_env() -> Result<Self> {
        let command_guild = env::var("COMMAND_GUILD_ID").unwrap_or_default();
        let command_guild = if command_guild.trim().is_empty() {
            None
        } else {
            Some(
                command_guild
                    .trim()
                    .parse()
                    .context("COMMAND_GUILD_IDが不正です")?,
            )
        };
        let value = Self {
            data: env::var_os("DATA_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|| "./data".into()),
            ffmpeg: env::var("FFMPEG_EXECUTABLE").unwrap_or_else(|_| "ffmpeg".into()),
            queue_limit: number("QUEUE_LIMIT", 32)?,
            max_sessions: number("MAX_VOICE_SESSIONS", 8)?,
            synthesis_concurrency: number("SYNTHESIS_CONCURRENCY", 2)?,
            cache_bytes: number("CACHE_MAX_BYTES", 128 * 1024 * 1024)?,
            cache_age_secs: number("CACHE_MAX_AGE_SECS", 86400)?,
            response_bytes: number("HTTP_RESPONSE_MAX_BYTES", 4 * 1024 * 1024)?,
            dictionary_bytes: number("DICTIONARY_MAX_BYTES", 8 * 1024 * 1024)?,
            max_render_chars: number("MAX_RENDER_CHARS", 10000)?,
            command_guild,
        };
        if value.queue_limit == 0
            || value.queue_limit > 4096
            || value.max_sessions == 0
            || value.synthesis_concurrency == 0
            || value.cache_bytes == 0
            || value.response_bytes == 0
            || value.dictionary_bytes == 0
            || value.max_render_chars == 0
            || value.command_guild == Some(0)
        {
            bail!(
                "キュー・接続数・並列数・容量には正の値を指定してください（QUEUE_LIMIT上限4096）"
            );
        }
        Ok(value)
    }

    pub fn prepare(&self) -> Result<()> {
        for directory in [
            self.data.clone(),
            self.data.join("audio"),
            self.data.join("cache/rust-v2"),
        ] {
            std::fs::create_dir_all(directory)?;
        }
        Ok(())
    }
}
