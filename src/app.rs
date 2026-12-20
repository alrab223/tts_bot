use crate::{
    audio,
    config::Config,
    session::{Content, Job, Session},
    store::{Settings, Sound, Store},
    synthesis::{Clip, Synthesizer},
};
use anyhow::{bail, Context as _, Result};
use parking_lot::{Mutex, RwLock};
use serenity::all::{ChannelId, ChannelType, Context, GuildId};
use songbird::Songbird;
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};
use tokio::sync::Semaphore;

pub struct App {
    pub config: Arc<Config>,
    pub store: Store,
    pub synth: Synthesizer,
    pub voice: Arc<Songbird>,
    pub settings: RwLock<HashMap<u64, Settings>>,
    pub sounds: RwLock<Arc<Vec<Sound>>>,
    pub sessions: Mutex<HashMap<u64, Arc<Session>>>,
    pub commands: Semaphore,
    pub closing: AtomicBool,
    pub reconnect_task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    next_job: AtomicU64,
}

impl App {
    pub async fn new(config: Arc<Config>, voice: Arc<Songbird>) -> Result<Arc<Self>> {
        let store = Store::open(&config.data.join("speech.sqlite3")).map_err(|error| {
            tracing::error!(event = "database_open_failed");
            error
        })?;
        let settings = store.settings().await.map_err(|error| {
            tracing::error!(event = "settings_load_failed");
            error
        })?;
        if settings
            .iter()
            .any(|s| s.guild == 0 || s.read_channel == Some(0) || s.voice_channel == Some(0))
        {
            bail!("保存されたDiscord IDが不正です");
        }
        let settings = settings.into_iter().map(|s| (s.guild, s)).collect();
        let sounds = store.sounds().await.map_err(|error| {
            tracing::error!(event = "sounds_load_failed");
            error
        })?;
        let synth = Synthesizer::new(config.clone())?;
        let csv_path = config.data.join("dictionary.csv");
        let limit = config.dictionary_bytes;
        store.run(move |db| crate::dictionary::migrate_csv_once(db, &csv_path, limit)).await?;
        if synth.dictionary.load(&store, config.dictionary_bytes).await.is_err() {
            tracing::warn!(
                event = "dictionary_initial_load_failed",
                "辞書なしで起動を継続します"
            );
        }
        Ok(Arc::new(Self {
            config,
            store,
            synth,
            voice,
            settings: RwLock::new(settings),
            sounds: RwLock::new(Arc::new(sounds)),
            sessions: Mutex::new(HashMap::new()),
            commands: Semaphore::new(16),
            closing: AtomicBool::new(false),
            reconnect_task: Mutex::new(None),
            next_job: AtomicU64::new(1),
        }))
    }

    pub fn settings(&self, guild: u64) -> Settings {
        self.settings
            .read()
            .get(&guild)
            .copied()
            .unwrap_or_else(|| Settings::new(guild))
    }

    pub async fn save(&self, value: Settings) -> Result<()> {
        self.store.save(value).await?;
        self.settings.write().insert(value.guild, value);
        Ok(())
    }

    pub async fn reload_sounds(&self) -> Result<()> {
        let sounds = self.store.sounds().await?;
        *self.sounds.write() = Arc::new(sounds);
        Ok(())
    }

    pub fn session(self: &Arc<Self>, guild: u64) -> Result<Arc<Session>> {
        let mut sessions = self.sessions.lock();
        if let Some(session) = sessions.get(&guild) {
            return Ok(session.clone());
        }
        let session = Session::new();
        sessions.insert(guild, session.clone());
        let app = self.clone();
        let worker_session = session.clone();
        *session.worker.lock() = Some(tokio::spawn(async move {
            app.worker(guild, worker_session).await;
        }));
        Ok(session)
    }

    fn reserve(&self, guild: u64, session: &Session) -> Result<()> {
        let sessions = self.sessions.lock();
        if !session.state.lock().reserved
            && sessions
                .iter()
                .filter(|(id, s)| **id != guild && s.state.lock().reserved)
                .count()
                >= self.config.max_sessions
        {
            bail!("同時VC数が上限です。別のサーバーでBotを退出させてください。");
        }
        session.state.lock().reserved = true;
        Ok(())
    }

    pub fn enqueue(&self, guild: u64, content: Content) -> Result<()> {
        let session = self
            .sessions
            .lock()
            .get(&guild)
            .cloned()
            .context("先に `/botをボイスチャンネルに召喚` でBotを参加させてください。")?;
        let mut state = session.state.lock();
        if self.closing.load(Ordering::Relaxed) || !state.connected || state.manual {
            bail!("先に `/botをボイスチャンネルに召喚` でBotを参加させてください。");
        }
        if state.queue.len() >= self.config.queue_limit {
            tracing::warn!(event = "queue_full", guild, "読み上げ待ちが満杯です");
            bail!("読み上げ待ちが満杯です。少し待ってから実行してください。");
        }
        let generation = state.generation;
        let id = self.next_job.fetch_add(1, Ordering::Relaxed);
        state.queue.push_back(Job {
            content,
            generation,
            accepted: Instant::now(),
            id,
        });
        tracing::info!(
            event = "enqueued",
            guild,
            job = id,
            depth = state.queue.len()
        );
        drop(state);
        session.wake.notify_one();
        Ok(())
    }

    pub fn enqueue_message(&self, guild: u64, channel: u64, text: String) -> Result<()> {
        let values = self.settings.read();
        let Some(settings) = values.get(&guild) else {
            return Ok(());
        };
        if !settings.enabled || settings.read_channel != Some(channel) {
            return Ok(());
        }
        // 対象変更と受付を同じ設定ロックで保護し、旧チャンネルの投稿が遅れて入るのを防ぐ。
        self.enqueue(guild, Content::Text(text))
    }

    pub async fn set_read_channel(self: &Arc<Self>, guild: u64, channel: ChannelId) -> Result<()> {
        let session = self.session(guild)?;
        let _control = session.control.lock().await;
        let mut value = self.settings(guild);
        let changed = value.read_channel != Some(channel.get());
        value.read_channel = Some(channel.get());
        value.enabled = true;
        self.store.save(value).await?;
        let mut settings = self.settings.write();
        if changed {
            session.stop();
        }
        settings.insert(guild, value);
        Ok(())
    }

    pub fn stop(&self, guild: u64) {
        if let Some(session) = self.sessions.lock().get(&guild) {
            session.stop();
        }
    }

    pub async fn connect(
        self: &Arc<Self>,
        guild: u64,
        channel: ChannelId,
        read: ChannelId,
    ) -> Result<()> {
        let session = self.session(guild)?;
        let _control = session.control.lock().await;
        self.reserve(guild, &session)?;
        session.stop();
        {
            let mut state = session.state.lock();
            state.manual = false;
            state.failures = 0;
        }
        self.join(guild, channel, &session).await?;
        let mut settings = self.settings(guild);
        settings.voice_channel = Some(channel.get());
        settings.read_channel = Some(read.get());
        settings.enabled = true;
        self.save(settings).await
    }

    async fn join(
        &self,
        guild: u64,
        channel: ChannelId,
        session: &Arc<Session>,
    ) -> Result<()> {
        let call = self.voice.get_or_insert(GuildId::new(guild));
        {
            let mut call = call.lock().await;
            session.install_events(&mut call);
        }
        let result = tokio::time::timeout(
            Duration::from_secs(20),
            self.voice.join(GuildId::new(guild), channel),
        )
        .await;
        match result {
            Ok(Ok(_)) => {
                session.state.lock().connected = true;
                session.wake.notify_one();
                tracing::info!(event = "voice_connected", guild);
                Ok(())
            }
            _ => {
                {
                    let mut state = session.state.lock();
                    state.connected = false;
                    state.reserved = false;
                }
                let _ = self.voice.remove(GuildId::new(guild)).await;
                tracing::warn!(event = "voice_connect_failed", guild);
                bail!("VCに接続できません。Botの接続・発言権限を確認してください。");
            }
        }
    }

    pub async fn disconnect(&self, guild: u64) -> Result<()> {
        let session = self.sessions.lock().get(&guild).cloned();
        if let Some(session) = &session {
            // controlロック待ちの間も直ちに再生と再接続を止める。
            session.state.lock().manual = true;
            session.stop();
        }
        let _control = match &session {
            Some(session) => Some(session.control.lock().await),
            None => None,
        };
        if let Some(session) = &session {
            // 先行していたconnectがmanual=falseへ戻した競合を確実に上書きする。
            session.state.lock().manual = true;
            session.stop();
        }
        let mut settings = self.settings(guild);
        settings.voice_channel = None;
        self.save(settings).await?;
        if self.voice.get(GuildId::new(guild)).is_some() {
            self.voice.remove(GuildId::new(guild)).await?;
        }
        if let Some(session) = session.as_ref() {
            let mut state = session.state.lock();
            state.connected = false;
            state.reserved = false;
        }
        Ok(())
    }

    pub async fn restore(self: &Arc<Self>, ctx: &Context, guild: u64) -> Result<()> {
        if self.closing.load(Ordering::Relaxed) {
            return Ok(());
        }
        let Some(target) = self.settings(guild).voice_channel else {
            return Ok(());
        };
        if target == 0 {
            bail!("保存されたVCのIDが不正です");
        }
        let session = self.session(guild)?;
        let Ok(_control) = session.control.try_lock() else {
            return Ok(());
        };
        {
            let mut state = session.state.lock();
            if state.manual || state.connected {
                return Ok(());
            }
            if state.failures >= 3
                && state
                    .last_attempt
                    .is_some_and(|last| last.elapsed() < Duration::from_secs(60))
            {
                return Ok(());
            }
            state.last_attempt = Some(Instant::now());
        }
        let channel = ChannelId::new(target).to_channel(&ctx.http).await?;
        if channel.guild().is_none_or(|channel| {
            channel.kind != ChannelType::Voice || channel.guild_id.get() != guild
        }) {
            bail!("保存されたVCがありません");
        }
        self.reserve(guild, &session)?;
        let _ = self.voice.remove(GuildId::new(guild)).await;
        match self.join(guild, ChannelId::new(target), &session).await {
            Ok(()) => session.state.lock().failures = 0,
            Err(_) => {
                session.state.lock().failures += 1;
                tracing::warn!(event = "voice_reconnect_failed", guild);
            }
        }
        Ok(())
    }

    async fn worker(self: Arc<Self>, guild: u64, session: Arc<Session>) {
        let mut changes = session.change.subscribe();
        loop {
            let notified = session.wake.notified();
            let job = {
                let mut state = session.state.lock();
                if state.connected && !state.manual {
                    state.queue.pop_front()
                } else {
                    None
                }
            };
            let Some(job) = job else {
                if self.closing.load(Ordering::Relaxed) {
                    break;
                }
                notified.await;
                continue;
            };
            changes.borrow_and_update();
            if session.state.lock().generation != job.generation {
                continue;
            }
            let id = job.id;
            tokio::select! {
                biased;
                _ = changes.changed() => {},
                result = self.process(guild, &session, job) => {
                    if result.is_err() { tracing::warn!(event = "speech_failed", guild, job = id); }
                }
            }
            if let Some(track) = session.state.lock().track.take() {
                let _ = track.stop();
            }
        }
    }

    async fn process(&self, guild: u64, session: &Arc<Session>, job: Job) -> Result<()> {
        let clips = match job.content {
            Content::Entrance(clip) => vec![clip],
            Content::Text(text) => {
                let sounds = self.sounds.read().clone();
                self.synth.render(&text, &sounds).await?
            }
        };
        for (index, clip) in clips.iter().enumerate() {
            if session.state.lock().generation != job.generation {
                return Ok(());
            }
            let (handle, done) = self.track(guild, session, job.generation, clip).await?;
            let mut fallback_file = None;
            let (handle, done) = if handle.make_playable_async().await.is_err() {
                let _ = handle.stop();
                // gTTS自体の応答異常ではFFmpegを起動しない。
                if clip._cached.is_some() {
                    bail!("gTTS MP3を開けません");
                }
                let (converted, file) = audio::fallback(&self.config, clip).await?;
                fallback_file = Some(file);
                let (handle, done) = self
                    .track(guild, session, job.generation, &converted)
                    .await?;
                handle.make_playable_async().await?;
                (handle, done)
            } else {
                (handle, done)
            };
            if session.state.lock().generation != job.generation {
                let _ = handle.stop();
                return Ok(());
            }
            handle.play()?;
            if index == 0 {
                tracing::info!(
                    event = "play_started",
                    guild,
                    job = job.id,
                    latency_ms = job.accepted.elapsed().as_millis() as u64
                );
            }
            let result = audio::wait(&handle, &done).await;
            let _ = handle.stop();
            session.state.lock().track = None;
            drop(fallback_file);
            result?;
        }
        tracing::info!(event = "speech_finished", guild, job = job.id);
        Ok(())
    }

    async fn track(
        &self,
        guild: u64,
        session: &Session,
        generation: u64,
        clip: &Clip,
    ) -> Result<(songbird::tracks::TrackHandle, Arc<audio::PlaybackDone>)> {
        let call = self
            .voice
            .get(GuildId::new(guild))
            .context("VCから切断されています")?;
        let mut call = call.lock().await;
        let mut state = session.state.lock();
        if state.generation != generation || !state.connected {
            bail!("再生は停止されています");
        }
        let result = audio::prepare(&mut call, clip)?;
        state.track = Some(result.0.clone());
        Ok(result)
    }

    pub async fn shutdown(&self) {
        self.closing.store(true, Ordering::Relaxed);
        let reconnect = self.reconnect_task.lock().take();
        if let Some(reconnect) = reconnect {
            reconnect.abort();
            let _ = reconnect.await;
        }
        let sessions: Vec<_> = self
            .sessions
            .lock()
            .iter()
            .map(|(id, session)| (*id, session.clone()))
            .collect();
        for (_, session) in &sessions {
            session.state.lock().manual = true;
            session.stop();
            session.wake.notify_one();
        }
        for (guild, session) in sessions {
            let worker = session.worker.lock().take();
            if let Some(mut worker) = worker {
                if tokio::time::timeout(Duration::from_secs(5), &mut worker)
                    .await
                    .is_err()
                {
                    worker.abort();
                    let _ = worker.await;
                }
            }
            let _ = self.voice.remove(GuildId::new(guild)).await;
        }
    }
}
