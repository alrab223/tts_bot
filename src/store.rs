use anyhow::Result;
use parking_lot::Mutex;
use rusqlite::{params, Connection, OptionalExtension};
use std::{path::Path, sync::Arc, time::Duration};

pub const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS guild_settings (
 guild_id INTEGER PRIMARY KEY, read_enabled INTEGER NOT NULL DEFAULT 1,
 read_channel_id INTEGER, voice_channel_id INTEGER);
CREATE TABLE IF NOT EXISTS read_text_se (
 word TEXT PRIMARY KEY, sound_path TEXT NOT NULL, volume REAL NOT NULL DEFAULT 0.1,
 short INTEGER NOT NULL DEFAULT 1, priority INTEGER NOT NULL DEFAULT 1);
CREATE TABLE IF NOT EXISTS enter_se (
 id INTEGER PRIMARY KEY, name TEXT, se TEXT NOT NULL, volume REAL NOT NULL DEFAULT 0.3);
CREATE TABLE IF NOT EXISTS tts_dictionary (
 id INTEGER PRIMARY KEY, word TEXT NOT NULL, reading TEXT NOT NULL,
 priority INTEGER NOT NULL DEFAULT 1);
CREATE TABLE IF NOT EXISTS tts_dictionary_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);";

#[derive(Clone, Copy, Debug)]
pub struct Settings {
    pub guild: u64,
    pub enabled: bool,
    pub read_channel: Option<u64>,
    pub voice_channel: Option<u64>,
}

impl Settings {
    pub fn new(guild: u64) -> Self {
        Self {
            guild,
            enabled: true,
            read_channel: None,
            voice_channel: None,
        }
    }
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Sound {
    pub word: String,
    pub path: String,
    pub volume: f32,
    pub short: i64,
    pub priority: i64,
}

#[derive(Clone)]
pub struct Store(Arc<Mutex<Connection>>);

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        let db = Connection::open(path)?;
        db.busy_timeout(Duration::from_secs(5))?;
        db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA cache_size=-2048;")?;
        // 旧版の追加列・テーブルは削除せず、必要な列だけを明示して読み書きする。
        db.execute_batch(SCHEMA)?;
        Ok(Self(Arc::new(Mutex::new(db))))
    }

    pub async fn run<T, F>(&self, operation: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&mut Connection) -> Result<T> + Send + 'static,
    {
        let db = self.0.clone();
        tokio::task::spawn_blocking(move || operation(&mut db.lock())).await?
    }

    pub async fn settings(&self) -> Result<Vec<Settings>> {
        self.run(|db| {
            let mut statement = db.prepare(
                "SELECT guild_id,read_enabled,read_channel_id,voice_channel_id FROM guild_settings",
            )?;
            let rows = statement.query_map([], |r| {
                Ok(Settings {
                    guild: r.get(0)?,
                    enabled: r.get::<_, i64>(1)? != 0,
                    read_channel: r.get(2)?,
                    voice_channel: r.get(3)?,
                })
            })?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
    }

    pub async fn save(&self, value: Settings) -> Result<()> {
        self.run(move |db| {
            let transaction = db.transaction()?;
            transaction.execute("INSERT OR IGNORE INTO guild_settings(guild_id) VALUES (?)", [value.guild])?;
            transaction.execute("UPDATE guild_settings SET read_enabled=?,read_channel_id=?,voice_channel_id=? WHERE guild_id=?",
                params![value.enabled, value.read_channel, value.voice_channel, value.guild])?;
            transaction.commit()?;
            Ok(())
        }).await
    }

    pub async fn sounds(&self) -> Result<Vec<Sound>> {
        self.run(|db| {
            let mut statement = db.prepare("SELECT word,sound_path,volume,short,priority FROM read_text_se ORDER BY priority ASC,rowid ASC")?;
            let rows = statement.query_map([], |r| Ok(Sound {
                word: r.get(0)?, path: r.get(1)?, volume: r.get(2)?,
                short: r.get(3)?, priority: r.get(4)?,
            }))?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        }).await
    }

    pub async fn entrance(&self, user: u64) -> Result<Option<(String, f32)>> {
        self.run(move |db| {
            Ok(db
                .query_row(
                    "SELECT se,volume FROM enter_se WHERE id=? ORDER BY rowid LIMIT 1",
                    [user],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?)
        })
        .await
    }

    pub async fn add_sound(&self, sound: Sound) -> Result<()> {
        self.run(move |db| {
            db.execute("INSERT OR REPLACE INTO read_text_se(word,sound_path,volume,short,priority) VALUES (?,?,?,?,?)",
                params![sound.word, sound.path, sound.volume, sound.short, sound.priority])?;
            Ok(())
        }).await
    }
}
