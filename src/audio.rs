use crate::{config::Config, synthesis::Clip};
use anyhow::{bail, Context, Result};
use songbird::{
    input::File,
    tracks::{PlayMode, Track, TrackHandle},
    Event, EventContext, EventHandler, TrackEvent,
};
use std::{
    process::Stdio,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};
use tokio::sync::Notify;

pub struct PlaybackDone {
    pub notify: Notify,
    failed: AtomicBool,
}
struct Finished(Arc<PlaybackDone>);
#[async_trait::async_trait]
impl EventHandler for Finished {
    async fn act(&self, context: &EventContext<'_>) -> Option<Event> {
        if let EventContext::Track(tracks) = context {
            if tracks
                .iter()
                .any(|(state, _)| matches!(state.playing, PlayMode::Errored(_)))
            {
                self.0.failed.store(true, Ordering::Relaxed);
            }
        }
        self.0.notify.notify_one();
        None
    }
}

pub fn prepare(call: &mut songbird::Call, clip: &Clip) -> Result<(TrackHandle, Arc<PlaybackDone>)> {
    if !crate::synthesis::valid_volume(clip.volume) {
        bail!("保存された音量が不正です");
    }
    // 停止状態でハンドルと完了通知を先に用意するため、短い音声でもEndを取り逃さない。
    let done = Arc::new(PlaybackDone {
        notify: Notify::new(),
        failed: AtomicBool::new(false),
    });
    let track = Track::from(File::new(clip.path.clone()))
        .volume(clip.volume)
        .pause();
    let handle = call.play_only(track);
    handle.add_event(Event::Track(TrackEvent::End), Finished(done.clone()))?;
    Ok((handle, done))
}

pub async fn wait(handle: &TrackHandle, done: &PlaybackDone) -> Result<()> {
    loop {
        tokio::select! {
            _ = done.notify.notified() => {
                if done.failed.load(Ordering::Relaxed) { bail!("音声のデコード・送信に失敗しました"); }
                return Ok(());
            },
            _ = tokio::time::sleep(Duration::from_secs(1)) => {
                // ドライバー破棄等でイベントが来ない場合にもワーカーを解放する。
                let info = match tokio::time::timeout(Duration::from_secs(3), handle.get_info()).await {
                    Ok(Ok(info)) => info,
                    Ok(Err(_)) => return Ok(()),
                    Err(_) => bail!("音声ドライバーが応答しません"),
                };
                if matches!(info.playing, PlayMode::Errored(_)) { bail!("音声のデコード・送信に失敗しました"); }
                if info.playing.is_done() { return Ok(()); }
            }
        }
    }
}

// Symphoniaで開けないSEのみの互換経路。通常のgTTS MP3では起動しない。
pub async fn fallback(config: &Config, clip: &Clip) -> Result<(Clip, tempfile::NamedTempFile)> {
    const MAX_BYTES: u64 = 64 * 1024 * 1024;
    let file = tempfile::Builder::new()
        .prefix("rust-tts-fallback-")
        .suffix(".wav")
        .tempfile_in(config.data.join("cache/rust-v2"))?;
    let status = tokio::time::timeout(
        Duration::from_secs(120),
        tokio::process::Command::new(&config.ffmpeg)
            .args(["-nostdin", "-v", "error", "-threads", "1", "-y", "-i"])
            .arg(&clip.path)
            .args([
                "-vn", "-ac", "2", "-ar", "48000", "-f", "wav", "-fs", "67108864",
            ])
            .arg(file.path())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .status(),
    )
    .await
    .context("SE変換がタイムアウトしました")??;
    if !status.success() || tokio::fs::metadata(file.path()).await?.len() >= MAX_BYTES {
        bail!("SE互換変換に失敗、または変換音声が64MiBを超えました");
    }
    tracing::info!(event = "ffmpeg_fallback", "SEを互換変換しました");
    Ok((Clip::sound(file.path().to_owned(), clip.volume), file))
}
