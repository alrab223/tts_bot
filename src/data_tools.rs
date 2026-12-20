use crate::{config::Config, store::SCHEMA};
use anyhow::{bail, Context, Result};
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs,
    io::Read,
    path::{Path, PathBuf},
    time::Duration,
};

pub enum DataCommand {
    /// CSVをSQLiteの読み上げ辞書へ取り込む（Bot停止中に実行）
    ImportDictionary { file: PathBuf, replace: bool },
    /// 停止中のDB・SE・辞書を空の保存先へ復元
    Restore {
        source: PathBuf,
        target: Option<PathBuf>,
    },
    /// 旧統合Botのbot.sqlite3から読み上げデータを複製
    MigrateLegacy {
        source: PathBuf,
        destination: Option<PathBuf>,
        merge: bool,
        guild_id: Option<u64>,
        keep_channels: bool,
    },
}

pub fn execute(command: DataCommand, config: &Config) -> Result<()> {
    match command {
        DataCommand::ImportDictionary { file, replace } => {
            config.prepare()?;
            let lock = fs::OpenOptions::new().create(true).truncate(false).read(true).write(true)
                .open(config.data.join(".rust-bot.lock"))?;
            lock.try_lock().context("Botを停止してから辞書を取り込んでください")?;
            let mut db = Connection::open(config.data.join("speech.sqlite3"))?;
            db.busy_timeout(Duration::from_secs(5))?;
            db.execute_batch(SCHEMA)?;
            let count = crate::dictionary::import_csv(&mut db, &file, config.dictionary_bytes, replace)?;
            println!("SQLite辞書へ{count}件取り込みました。");
        }
        DataCommand::Restore { source, target } => {
            restore(&source, &target.unwrap_or_else(|| config.data.clone()))?;
            println!("読み上げ設定・音声ファイル・辞書を復元しました。");
        }
        DataCommand::MigrateLegacy {
            source,
            destination,
            merge,
            guild_id,
            keep_channels,
        } => {
            let report = migrate(
                &source,
                &destination.unwrap_or_else(|| config.data.clone()),
                merge,
                guild_id,
                keep_channels,
            )?;
            println!("{}", serde_json::to_string_pretty(&report)?);
            println!("元Botの認証情報・読み上げ以外のデータ・生成音声はコピーしていません。");
        }
    }
    Ok(())
}

fn readonly(path: &Path) -> Result<Connection> {
    Ok(Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?)
}

fn copy_tree(source: &Path, target: &Path, allowed_root: &Path) -> Result<()> {
    for item in fs::read_dir(source)? {
        let item = item?;
        let resolved = item.path().canonicalize()?;
        if !resolved.starts_with(allowed_root) || item.file_type()?.is_symlink() {
            bail!("復元対象外の場所を参照するファイルがあります");
        }
        let destination = target.join(item.file_name());
        if item.file_type()?.is_dir() {
            fs::create_dir(&destination)?;
            copy_tree(&resolved, &destination, allowed_root)?;
        } else if item.file_type()?.is_file() {
            fs::copy(resolved, destination)?;
        }
    }
    Ok(())
}

pub fn restore(source: &Path, target: &Path) -> Result<()> {
    let source = source.canonicalize()?;
    if !source.join("speech.sqlite3").is_file() {
        bail!("移行元にspeech.sqlite3がありません");
    }
    if target.exists() && fs::read_dir(target)?.next().is_some() {
        bail!("復元先が空ではありません。上書きは行いません");
    }
    fs::create_dir_all(target)?;
    let target = target.canonicalize()?;
    if target.starts_with(&source) || source.starts_with(&target) {
        bail!("移行元と復元先は別の場所にしてください");
    }
    let original = readonly(&source.join("speech.sqlite3"))?;
    let mut destination = Connection::open(target.join("speech.sqlite3"))?;
    rusqlite::backup::Backup::new(&original, &mut destination)?.run_to_completion(
        64,
        Duration::from_millis(10),
        None,
    )?;
    drop(destination);
    if source.join("dictionary.csv").is_file() {
        fs::copy(source.join("dictionary.csv"), target.join("dictionary.csv"))?;
    }
    if source.join("audio").exists() {
        let audio = source.join("audio").canonicalize()?;
        if !audio.starts_with(&source) {
            bail!("音声フォルダが保存先の外部を参照しています");
        }
        fs::create_dir(target.join("audio"))?;
        copy_tree(&audio, &target.join("audio"), &source)?;
    }
    Ok(())
}

#[derive(Default, Serialize)]
pub struct MigrationReport {
    pub sounds: usize,
    pub entrances: usize,
    pub missing_audio: usize,
    pub missing_paths: Vec<String>,
}

fn table_exists(db: &Connection, name: &str) -> Result<bool> {
    Ok(db
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type='table' AND name=?",
            [name],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

fn copy_audio(
    source: &Path,
    target: &Path,
    value: &str,
    report: &mut MigrationReport,
) -> Result<Option<String>> {
    let path = source.join(value).canonicalize().ok();
    let Some(path) = path.filter(|p| p.starts_with(source) && p.is_file()) else {
        report.missing_audio += 1;
        report.missing_paths.push(value.into());
        return Ok(None);
    };
    let mut file = fs::File::open(&path)?;
    let mut hash = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let size = file.read(&mut buffer)?;
        if size == 0 {
            break;
        }
        hash.update(&buffer[..size]);
    }
    let digest = format!("{:x}", hash.finalize());
    let suffix = crate::synthesis::extension(&path);
    let relative = format!("audio/import_{}.{}", &digest[..24], suffix);
    let destination = target.join(&relative);
    if !destination.exists() {
        fs::copy(path, destination)?;
    }
    Ok(Some(relative))
}

pub fn migrate(
    source: &Path,
    target: &Path,
    merge: bool,
    guild: Option<u64>,
    keep_channels: bool,
) -> Result<MigrationReport> {
    if keep_channels && guild.is_none() {
        bail!("--keep-channelsには--guild-idが必要です");
    }
    if guild == Some(0) {
        bail!("guild-idには正の整数を指定してください");
    }
    let source = source.canonicalize()?;
    let original = readonly(&source.join("data/bot.sqlite3"))
        .context("元Botのdata/bot.sqlite3を開けません")?;
    fs::create_dir_all(target)?;
    let target = target.canonicalize()?;
    if target == source.join("data") {
        bail!("元DBと同じ保存先には移行できません");
    }
    fs::create_dir_all(target.join("audio"))?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(target.join(".rust-bot.lock"))?;
    lock.try_lock().context("移行先のRust Botが稼働中です")?;
    let mut db = Connection::open(target.join("speech.sqlite3"))?;
    db.busy_timeout(Duration::from_secs(5))?;
    db.execute_batch(SCHEMA)?;
    let populated: i64 = db.query_row("SELECT (SELECT COUNT(*) FROM guild_settings)+(SELECT COUNT(*) FROM read_text_se)+(SELECT COUNT(*) FROM enter_se)", [], |r| r.get(0))?;
    if populated > 0 && !merge {
        bail!("移行先に設定があります。空の保存先または--mergeを指定してください");
    }
    original.execute_batch("BEGIN")?;
    let transaction = db.transaction()?;
    let mut report = MigrationReport::default();
    if table_exists(&original, "read_text_se")? {
        let mut statement = original.prepare("SELECT word,sound_path,volume,short,priority FROM read_text_se ORDER BY priority,rowid")?;
        let mut rows = statement.query([])?;
        let mut seen = HashSet::new();
        while let Some(row) = rows.next()? {
            let word: String = row.get(0)?;
            if seen.contains(&word) {
                continue;
            }
            let path: String = row.get(1)?;
            if let Some(path) = copy_audio(&source, &target, &path, &mut report)? {
                transaction.execute("INSERT OR REPLACE INTO read_text_se(word,sound_path,volume,short,priority) VALUES (?,?,?,?,?)",
                    params![word, path, row.get::<_, Option<f64>>(2)?.unwrap_or(0.1), row.get::<_, Option<i64>>(3)?.unwrap_or(1), row.get::<_, Option<i64>>(4)?.unwrap_or(1)])?;
                seen.insert(word);
                report.sounds += 1;
            }
        }
    }
    if table_exists(&original, "enter_se")? {
        let mut statement = original.prepare(
            "SELECT id,name,se,volume FROM enter_se WHERE se IS NOT NULL AND se<>'' ORDER BY rowid",
        )?;
        let mut rows = statement.query([])?;
        let mut seen = HashSet::new();
        while let Some(row) = rows.next()? {
            let id: i64 = row.get(0)?;
            if seen.contains(&id) {
                continue;
            }
            let path: String = row.get(2)?;
            if let Some(path) = copy_audio(&source, &target, &path, &mut report)? {
                transaction.execute(
                    "INSERT OR REPLACE INTO enter_se(id,name,se,volume) VALUES (?,?,?,?)",
                    params![
                        id,
                        row.get::<_, Option<String>>(1)?,
                        path,
                        row.get::<_, Option<f64>>(3)?.unwrap_or(0.3)
                    ],
                )?;
                seen.insert(id);
                report.entrances += 1;
            }
        }
    }
    if let Some(guild) = guild {
        let enabled = if table_exists(&original, "flag_control")? {
            original
                .query_row(
                    "SELECT flag FROM flag_control WHERE flag_name='read_text' LIMIT 1",
                    [],
                    |r| r.get::<_, i64>(0),
                )
                .optional()?
                .unwrap_or(1)
        } else {
            1
        };
        let channel: Option<u64> = if keep_channels
            && table_exists(&original, "channel_flag_control")?
        {
            original.query_row("SELECT channel_id FROM channel_flag_control WHERE flag_name='read_text' LIMIT 1", [], |r| r.get(0)).optional()?.flatten()
        } else {
            None
        };
        transaction.execute(
            "INSERT OR IGNORE INTO guild_settings(guild_id) VALUES (?)",
            [guild],
        )?;
        if keep_channels {
            transaction.execute(
                "UPDATE guild_settings SET read_enabled=?,read_channel_id=? WHERE guild_id=?",
                params![enabled, channel, guild],
            )?;
        } else {
            transaction.execute(
                "UPDATE guild_settings SET read_enabled=? WHERE guild_id=?",
                params![enabled, guild],
            )?;
        }
    }
    transaction.commit()?;
    original.execute_batch("ROLLBACK")?;
    fs::write(
        target.join("migration-report.json"),
        serde_json::to_vec_pretty(&report)?,
    )?;
    Ok(report)
}
