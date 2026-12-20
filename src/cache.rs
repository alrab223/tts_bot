use anyhow::{bail, Result};
use parking_lot::Mutex;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime},
};

struct State {
    pins: HashMap<PathBuf, usize>,
}
pub struct DiskCache {
    root: PathBuf,
    limit: u64,
    age: Duration,
    state: Mutex<State>,
}

pub struct CachedAudio {
    pub path: PathBuf,
    cache: Arc<DiskCache>,
}
impl Drop for CachedAudio {
    fn drop(&mut self) {
        let mut state = self.cache.state.lock();
        if let Some(count) = state.pins.get_mut(&self.path) {
            *count -= 1;
            if *count == 0 {
                state.pins.remove(&self.path);
            }
        }
    }
}

impl DiskCache {
    pub fn new(root: PathBuf, limit: u64, age_secs: u64) -> Result<Arc<Self>> {
        std::fs::create_dir_all(&root)?;
        let cache = Arc::new(Self {
            root,
            limit,
            age: Duration::from_secs(age_secs),
            state: Mutex::new(State {
                pins: HashMap::new(),
            }),
        });
        // 専用ディレクトリの、自分で作った一時ファイルだけを掃除する。
        for item in std::fs::read_dir(&cache.root)? {
            let item = item?;
            if item.file_type()?.is_file()
                && item.file_name().to_string_lossy().starts_with("rust-tts-")
            {
                std::fs::remove_file(item.path())?;
            }
        }
        cache.prune(&cache.state.lock(), 0)?;
        Ok(cache)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn prune(&self, state: &State, needed: u64) -> Result<()> {
        let now = SystemTime::now();
        let mut entries = Vec::new();
        let mut size = 0u64;
        for item in std::fs::read_dir(&self.root)? {
            let item = item?;
            let path = item.path();
            if !item.file_type()?.is_file() || path.extension().is_none_or(|e| e != "mp3") {
                continue;
            }
            let metadata = item.metadata()?;
            let modified = metadata.modified()?;
            if !state.pins.contains_key(&path)
                && now.duration_since(modified).unwrap_or_default() > self.age
            {
                std::fs::remove_file(path)?;
                continue;
            }
            size = size.saturating_add(metadata.len());
            entries.push((modified, path, metadata.len()));
        }
        entries.sort_by_key(|entry| entry.0);
        let mut count = entries.len();
        for (_, path, bytes) in entries {
            if size.saturating_add(needed) <= self.limit && count + usize::from(needed > 0) <= 1024
            {
                break;
            }
            if !state.pins.contains_key(&path) {
                std::fs::remove_file(path)?;
                size = size.saturating_sub(bytes);
                count -= 1;
            }
        }
        if size.saturating_add(needed) > self.limit || count + usize::from(needed > 0) > 1024 {
            bail!("使用中の音声を含むキャッシュが容量上限に達しました");
        }
        Ok(())
    }

    pub fn find(self: &Arc<Self>, key: &str) -> Result<Option<CachedAudio>> {
        let mut state = self.state.lock();
        let path = self.root.join(format!("{key}.mp3"));
        let Ok(metadata) = std::fs::metadata(&path) else {
            return Ok(None);
        };
        if !metadata.is_file() {
            return Ok(None);
        }
        if !state.pins.contains_key(&path)
            && SystemTime::now()
                .duration_since(metadata.modified()?)
                .unwrap_or_default()
                > self.age
        {
            let _ = std::fs::remove_file(&path);
            return Ok(None);
        }
        *state.pins.entry(path.clone()).or_default() += 1;
        Ok(Some(CachedAudio {
            path,
            cache: self.clone(),
        }))
    }

    pub async fn find_async(self: &Arc<Self>, key: String) -> Result<Option<CachedAudio>> {
        let cache = self.clone();
        tokio::task::spawn_blocking(move || cache.find(&key)).await?
    }

    pub fn install(self: &Arc<Self>, key: &str, source: &Path) -> Result<CachedAudio> {
        let mut state = self.state.lock();
        let path = self.root.join(format!("{key}.mp3"));
        if !path.is_file() {
            self.prune(&state, std::fs::metadata(source)?.len())?;
            std::fs::rename(source, &path)?;
        }
        *state.pins.entry(path.clone()).or_default() += 1;
        Ok(CachedAudio {
            path,
            cache: self.clone(),
        })
    }

    pub async fn install_async(
        self: &Arc<Self>,
        key: String,
        temporary: tempfile::NamedTempFile,
    ) -> Result<CachedAudio> {
        let cache = self.clone();
        tokio::task::spawn_blocking(move || cache.install(&key, temporary.path())).await?
    }
}
