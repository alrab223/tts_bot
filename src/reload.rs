//! Discord とキャッシュは親だけが所有する。合成中のジョブは Arc で旧版を保持する。
use crate::{
    http,
    store::Sound,
    synthesis,
    text::{self, Part, Rule, TextProcessor},
};
use anyhow::{bail, ensure, Context, Result};
use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, Weak},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::Command,
    time::timeout,
};

pub const PROTOCOL: &str = "--speech-worker-v1";
const MAX_FRAME: usize = 64 * 1024 * 1024;

pub struct Reload {
    owner: Option<u64>,
    active: RwLock<Option<Arc<Version>>>,
    updating: tokio::sync::Mutex<()>,
}

impl Reload {
    pub fn new() -> Self {
        let owner = std::env::var("RELOAD_USER_ID")
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .filter(|id| *id != 0);
        Self {
            owner,
            active: RwLock::new(None),
            updating: tokio::sync::Mutex::new(()),
        }
    }

    pub fn current(&self) -> Option<Arc<Version>> {
        self.active.read().clone()
    }

    pub async fn activate(&self, user: u64) -> Result<String> {
        if self.owner != Some(user) {
            return Ok("この操作は指定された運用者だけが実行できます。".into());
        }
        let Ok(_guard) = self.updating.try_lock() else {
            return Ok("すでに更新中です。".into());
        };
        let path = std::env::current_exe()?
            .with_file_name(format!("tts-bot.next{}", std::env::consts::EXE_SUFFIX));
        self.install(path).await
    }

    async fn install(&self, path: PathBuf) -> Result<String> {
        let version = tokio::task::spawn_blocking(move || Version::snapshot(&path)).await??;
        let id = &version.hash[..12];
        let mut worker = version.checkout().await?;
        let probe = worker
            .plan("test", &Arc::default(), &Arc::default(), 100)
            .await?;
        ensure!(
            matches!(&probe[..], [Piece::Text(s)] if s == "test"),
            "互換性テストに失敗"
        );
        version.recycle(worker);
        let message = format!("読み上げ処理を更新しました（{id}）。次の合成から反映します。");
        tracing::info!(event = "speech_reload", build = id);
        let previous = self.active.write().replace(Arc::new(version));
        drop(previous);
        Ok(message)
    }
}

pub struct Version {
    idle: Mutex<Vec<Engine>>,
    dir: Arc<tempfile::TempDir>,
    hash: String,
}

impl Version {
    fn snapshot(source: &Path) -> Result<Self> {
        ensure!(
            source.symlink_metadata()?.is_file(),
            "更新ファイルが不正です"
        );
        let dir = tempfile::Builder::new()
            .prefix(".speech-")
            .tempdir_in(source.parent().context("更新先不明")?)?;
        let file = dir
            .path()
            .join(format!("worker{}", std::env::consts::EXE_SUFFIX));
        std::fs::copy(source, &file)?;
        let mut hash = Sha256::new();
        std::io::copy(&mut std::fs::File::open(file)?, &mut hash)?;
        Ok(Self {
            idle: Mutex::new(Vec::new()),
            dir: Arc::new(dir),
            hash: format!("{:x}", hash.finalize()),
        })
    }

    pub async fn checkout(&self) -> Result<Engine> {
        if let Some(worker) = self.idle.lock().pop() {
            return Ok(worker);
        }
        let file = self
            .dir
            .path()
            .join(format!("worker{}", std::env::consts::EXE_SUFFIX));
        let mut child = Command::new(file)
            .arg(PROTOCOL)
            .env_remove("BOT_TOKEN")
            .env_remove("RELOAD_USER_ID")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()?;
        let stdin = child.stdin.take().context("worker stdin")?;
        let stdout = child.stdout.take().context("worker stdout")?;
        // Windows は実行中のファイルを削除できない。子の終了までコピーを保持する。
        let dir = self.dir.clone();
        let (stop, stopped) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            tokio::select! {
                _ = stopped => { let _ = child.kill().await; }
                _ = child.wait() => {}
            }
            drop(dir);
        });
        Ok(Engine::Remote(Box::new(Worker {
            stdin,
            stdout,
            _stop: stop,
            hash: self.hash.clone(),
            sounds: Weak::new(),
            rules: Weak::new(),
        })))
    }

    // 完了した通信だけを再利用する。停止・タイムアウト時は子ごと破棄する。
    pub fn recycle(&self, worker: Engine) {
        self.idle.lock().push(worker);
    }
}

#[derive(Serialize, Deserialize)]
pub enum Piece {
    Text(String),
    Sound(Sound),
}

fn make_plan(input: &str, sounds: &[Sound], rules: &[Rule], limit: usize) -> Result<Vec<Piece>> {
    let mut plan = Vec::new();
    for part in text::split_sounds(input, sounds) {
        match part {
            Part::Sound(sound) => plan.push(Piece::Sound(sound.clone())),
            Part::Text(part) => {
                let value = text::replace(part, rules, limit)?;
                if !value.trim().is_empty() {
                    plan.push(Piece::Text(value));
                }
            }
        }
    }
    Ok(plan)
}

pub enum Engine {
    Builtin,
    Remote(Box<Worker>),
}

impl Engine {
    pub fn cache_namespace(&self) -> &str {
        match self {
            Self::Builtin => "gtts-2.5.4-ja-com-normal-v1",
            Self::Remote(worker) => &worker.hash,
        }
    }

    pub async fn plan(
        &mut self,
        input: &str,
        sounds: &Arc<Vec<Sound>>,
        rules: &Arc<Vec<Rule>>,
        limit: usize,
    ) -> Result<Vec<Piece>> {
        match self {
            Self::Builtin => make_plan(input, sounds, rules, limit),
            Self::Remote(worker) => {
                let request = Request::Plan {
                    input: input.to_owned(),
                    limit,
                    sounds: (!worker.sounds.ptr_eq(&Arc::downgrade(sounds)))
                        .then(|| sounds.as_ref().clone()),
                    rules: (!worker.rules.ptr_eq(&Arc::downgrade(rules)))
                        .then(|| rules.as_ref().clone()),
                };
                let Reply::Plan(plan) =
                    timeout(Duration::from_secs(10), worker.send(request)).await??
                else {
                    bail!("読み上げ計画の応答が不正です");
                };
                worker.sounds = Arc::downgrade(sounds);
                worker.rules = Arc::downgrade(rules);
                Ok(plan)
            }
        }
    }
}

pub struct Worker {
    stdin: tokio::process::ChildStdin,
    stdout: tokio::process::ChildStdout,
    _stop: tokio::sync::oneshot::Sender<()>,
    hash: String,
    sounds: Weak<Vec<Sound>>,
    rules: Weak<Vec<Rule>>,
}

#[derive(Serialize, Deserialize)]
enum Request {
    Plan {
        input: String,
        sounds: Option<Vec<Sound>>,
        rules: Option<Vec<Rule>>,
        limit: usize,
    },
    Audio {
        text: String,
        output: PathBuf,
        limit: usize,
    },
}
#[derive(Serialize, Deserialize)]
enum Reply {
    Plan(Vec<Piece>),
    Written,
}

impl Worker {
    async fn send(&mut self, request: Request) -> Result<Reply> {
        let frame = tokio::task::spawn_blocking(move || serde_json::to_vec(&request)).await??;
        ensure!(frame.len() <= MAX_FRAME);
        let stdin = &mut self.stdin;
        stdin.write_u32(frame.len() as u32).await?;
        stdin.write_all(&frame).await?;
        stdin.flush().await?;
        let stdout = &mut self.stdout;
        let size = stdout.read_u32().await? as usize;
        ensure!(size <= MAX_FRAME);
        let mut bytes = vec![0; size];
        stdout.read_exact(&mut bytes).await?;
        Ok(serde_json::from_slice(&bytes)?)
    }

    pub async fn synthesize(&mut self, text: &str, path: &Path, limit: usize) -> Result<()> {
        let request = Request::Audio {
            text: text.into(),
            output: path.into(),
            limit,
        };
        let reply = timeout(Duration::from_secs(120), self.send(request)).await??;
        ensure!(matches!(reply, Reply::Written));
        let size = tokio::fs::metadata(path).await?.len();
        ensure!(size > 0 && size <= limit as u64);
        Ok(())
    }
}

pub fn serve() -> Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let _guard = runtime.enter();
    let client = http::client()?;
    let processor = TextProcessor::new()?;
    ensure!(!processor.gtts_tokens("test").is_empty());
    let mut sounds = Vec::new();
    let mut rules = Vec::new();
    let mut stdin = std::io::stdin().lock();
    let mut stdout = std::io::stdout().lock();
    let mut header = [0; 4];
    while stdin.read_exact(&mut header).is_ok() {
        let size = u32::from_be_bytes(header) as usize;
        ensure!(size <= MAX_FRAME);
        let mut bytes = vec![0; size];
        stdin.read_exact(&mut bytes)?;
        let reply = match serde_json::from_slice(&bytes)? {
            Request::Plan {
                input,
                sounds: s,
                rules: r,
                limit,
            } => {
                if let Some(s) = s {
                    sounds = s;
                }
                if let Some(r) = r {
                    rules = r;
                }
                Reply::Plan(make_plan(&input, &sounds, &rules, limit)?)
            }
            Request::Audio {
                text,
                output,
                limit,
            } => {
                runtime.block_on(synthesis::synthesize(
                    &client, &processor, &text, &output, limit,
                ))?;
                Reply::Written
            }
        };
        let frame = serde_json::to_vec(&reply)?;
        ensure!(frame.len() <= MAX_FRAME);
        stdout.write_all(&(frame.len() as u32).to_be_bytes())?;
        stdout.write_all(&frame)?;
        stdout.flush()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn only_operator_can_reload_and_updates_are_serialized() -> Result<()> {
        let mut reload = Reload::new();
        reload.owner = None;
        assert!(reload.activate(1).await?.contains("運用者"));
        reload.owner = Some(42);
        assert!(reload.activate(1).await?.contains("運用者"));
        let _guard = reload.updating.lock().await;
        assert!(reload.activate(42).await?.contains("更新中"));
        assert!(reload.current().is_none());
        Ok(())
    }

    #[tokio::test]
    #[ignore = "TTS_TEST_BINARY にビルド済みの tts-bot を指定"]
    async fn swap_preserves_queue_and_active_clip() -> Result<()> {
        use crate::{
            app::App,
            session::{Content, Job},
        };
        let binary = PathBuf::from(std::env::var_os("TTS_TEST_BINARY").context("TTS_TEST_BINARY")?);
        let dir = tempfile::tempdir()?;
        let config = crate::regression::test_config(&dir);
        config.prepare()?;
        let app = App::new(config.clone(), songbird::Songbird::serenity()).await?;
        let session = app.session(1)?;
        // VC未接続のままワーカーを待機させ、再生中と同じキャッシュ参照を保持する。
        let key = Sha256::digest(b"gtts-2.5.4-ja-com-normal-v1\0playing");
        let path = config.data.join(format!("cache/rust-v2/{key:x}.mp3"));
        std::fs::write(&path, b"cached")?;
        let clips = app.synth.render("playing", &Arc::default()).await?;
        for id in 1..=2 {
            session.state.lock().queue.push_back(Job {
                content: Content::Text(id.to_string()),
                generation: 0,
                accepted: std::time::Instant::now(),
                id,
            });
        }
        app.synth.reload.install(binary).await?;
        assert!(Arc::ptr_eq(&session, &app.session(1)?));
        assert_eq!(session.state.lock().generation, 0);
        assert_eq!(
            session
                .state
                .lock()
                .queue
                .iter()
                .map(|j| j.id)
                .collect::<Vec<_>>(),
            [1, 2]
        );
        assert_eq!(std::fs::read(&clips[0].path)?, b"cached");
        let version = app.synth.reload.current().unwrap();
        let worker_dir = version.dir.path().to_owned();
        let path = config.data.join(format!(
            "cache/rust-v2/{:x}.mp3",
            Sha256::digest(format!("{}\0next", version.hash))
        ));
        std::fs::write(&path, b"updated")?;
        let next = app.synth.render("next", &Arc::default()).await?;
        assert_eq!(std::fs::read(&next[0].path)?, b"updated");
        drop(version);
        app.shutdown().await;
        drop(app);
        timeout(Duration::from_secs(5), async {
            while worker_dir.exists() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await?;
        Ok(())
    }

    #[tokio::test]
    #[ignore = "TTS_TEST_BINARY にビルド済みの tts-bot を指定"]
    async fn live_worker_swap() -> Result<()> {
        let binary = PathBuf::from(std::env::var_os("TTS_TEST_BINARY").context("TTS_TEST_BINARY")?);
        let reload = Reload::new();
        reload.install(binary.clone()).await?;
        let old = reload.current().unwrap();
        let old_dir = old.dir.path().to_owned();
        let mut busy = old.checkout().await?;
        let sounds = Arc::new(vec![Sound {
            word: "bell".into(),
            path: "audio/bell.wav".into(),
            volume: 0.5,
            short: 1,
            priority: 1,
        }]);
        let rules = Arc::new(vec![Rule {
            word: "a".into(),
            reading: "あ".into(),
            priority: 1,
        }]);
        let plan = busy.plan("abell", &sounds, &rules, 100).await?;
        assert!(matches!(&plan[..], [Piece::Text(s), Piece::Sound(_)] if s == "あ"));
        reload.install(binary).await?;
        let new = reload.current().unwrap();
        assert!(!Arc::ptr_eq(&old, &new));
        let plan = busy.plan("a", &sounds, &rules, 100).await?;
        assert!(matches!(&plan[..], [Piece::Text(s)] if s == "あ"));
        drop(busy);
        drop(old);

        let invalid = tempfile::NamedTempFile::new()?;
        assert!(reload.install(invalid.path().to_owned()).await.is_err());
        assert!(Arc::ptr_eq(&new, &reload.current().unwrap()));
        let mut next = new.checkout().await?;
        let plan = next.plan("a", &sounds, &rules, 100).await?;
        assert!(matches!(&plan[..], [Piece::Text(s)] if s == "あ"));
        let plan = next.plan("a", &sounds, &Arc::default(), 100).await?;
        assert!(matches!(&plan[..], [Piece::Text(s)] if s == "a"));
        let new_dir = new.dir.path().to_owned();
        drop(next);
        drop(new);
        drop(reload);
        timeout(Duration::from_secs(5), async {
            while old_dir.exists() || new_dir.exists() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await?;
        Ok(())
    }
}
