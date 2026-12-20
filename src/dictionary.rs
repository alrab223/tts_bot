use crate::{store::Store, text::{normalize, Rule}};
use anyhow::{bail, Context, Result};
use parking_lot::RwLock;
use rusqlite::{params, Connection, OptionalExtension};
use std::{io::Read, path::Path, sync::Arc};
use tokio::sync::Mutex;

pub struct Dictionary {
    rules: RwLock<Arc<Vec<Rule>>>,
    reload: Mutex<()>,
}

impl Dictionary {
    pub fn new() -> Self {
        Self { rules: RwLock::new(Arc::new(Vec::new())), reload: Mutex::new(()) }
    }

    pub fn snapshot(&self) -> Arc<Vec<Rule>> {
        self.rules.read().clone()
    }

    pub async fn load(&self, store: &Store, limit: usize) -> Result<usize> {
        let _guard = self.reload.try_lock().context("辞書は更新中です")?;
        let rules = store.run(move |db| {
            let mut statement = db.prepare(
                "SELECT word,reading,priority FROM tts_dictionary ORDER BY priority,id"
            )?;
            let mut rows = statement.query([])?;
            let mut rules = Vec::new();
            let mut bytes = 0usize;
            while let Some(row) = rows.next()? {
                let rule = Rule { word: row.get(0)?, reading: row.get(1)?, priority: row.get(2)? };
                bytes = bytes.saturating_add(rule.word.len()).saturating_add(rule.reading.len())
                    .saturating_add(std::mem::size_of::<Rule>());
                if bytes > limit { bail!("辞書の容量上限を超えました"); }
                if rule.word.trim().is_empty() { bail!("空の辞書単語は使用できません"); }
                rules.push(rule);
            }
            Ok(rules)
        }).await?;
        let count = rules.len();
        *self.rules.write() = Arc::new(rules);
        Ok(count)
    }
}

fn read_csv(path: &Path, limit: usize) -> Result<Vec<Rule>> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)?.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > limit { bail!("辞書CSVの容量上限を超えました"); }
    let content = std::str::from_utf8(&bytes)?.trim_start_matches('\u{feff}');
    let mut reader = csv::ReaderBuilder::new().has_headers(false).flexible(true)
        .from_reader(content.as_bytes());
    let rows = reader.records()
        .map(|row| Ok(row?.iter().map(String::from).collect()))
        .collect::<Result<Vec<Vec<String>>>>()?;
    Ok(normalize(rows))
}

fn insert_rules(db: &Connection, rules: &[Rule]) -> Result<()> {
    let mut statement = db.prepare("INSERT INTO tts_dictionary(word,reading,priority) VALUES (?,?,?)")?;
    for rule in rules {
        statement.execute(params![rule.word, rule.reading, rule.priority])?;
    }
    Ok(())
}

// 一度だけ移行する。空辞書の意図的な削除後にもCSVから復活させない。
pub fn migrate_csv_once(db: &mut Connection, path: &Path, limit: usize) -> Result<()> {
    let tx = db.transaction()?;
    let done = tx.query_row("SELECT value FROM tts_dictionary_meta WHERE key='csv_migrated'", [], |r| r.get::<_, String>(0)).optional()?.is_some();
    if !done {
        let count: i64 = tx.query_row("SELECT COUNT(*) FROM tts_dictionary", [], |r| r.get(0))?;
        if count == 0 && path.exists() {
            let rules = read_csv(path, limit)?;
            insert_rules(&tx, &rules)?;
            tracing::info!(event = "dictionary_csv_migrated", count = rules.len());
        }
        tx.execute("INSERT INTO tts_dictionary_meta(key,value) VALUES ('csv_migrated','1')", [])?;
    }
    tx.commit()?;
    Ok(())
}

// 明示したCSVだけを読み、失敗時には既存辞書をトランザクションで保持する。
pub fn import_csv(db: &mut Connection, path: &Path, limit: usize, replace: bool) -> Result<usize> {
    let rules = read_csv(path, limit)?;
    let tx = db.transaction()?;
    let count: i64 = tx.query_row("SELECT COUNT(*) FROM tts_dictionary", [], |r| r.get(0))?;
    if count > 0 && !replace { bail!("辞書は既に存在します。置き換えるには --replace を指定してください"); }
    if replace { tx.execute("DELETE FROM tts_dictionary", [])?; }
    insert_rules(&tx, &rules)?;
    tx.execute("INSERT OR REPLACE INTO tts_dictionary_meta(key,value) VALUES ('csv_migrated','1')", [])?;
    tx.commit()?;
    Ok(rules.len())
}
