use crate::{app::App, commands, session::Content, synthesis::Clip};
use serenity::{all::*, async_trait, gateway::ShardStageUpdateEvent};
use std::{
    sync::{atomic::Ordering, Arc},
    time::Duration,
};

pub struct Handler(pub Arc<App>);

#[async_trait]
impl EventHandler for Handler {
    async fn ready(&self, ctx: Context, _ready: Ready) {
        tracing::info!(event = "gateway_ready");
        let commands = commands::definitions();
        let result = if let Some(guild) = self.0.config.command_guild {
            GuildId::new(guild).set_commands(&ctx.http, commands).await
        } else {
            Command::set_global_commands(&ctx.http, commands).await
        };
        if result.is_err() {
            tracing::error!(event = "command_registration_failed");
        }
        let mut task = self.0.reconnect_task.lock();
        if task.as_ref().is_none_or(|task| task.is_finished()) {
            let app = self.0.clone();
            *task = Some(tokio::spawn(async move {
                let mut ticks = tokio::time::interval(Duration::from_secs(15));
                // 起動直後は guild_create / cache_ready 側で復元するため、定期巡回は15秒後から開始する。
                ticks.tick().await;
                loop {
                    ticks.tick().await;
                    if app.closing.load(Ordering::Relaxed) {
                        break;
                    }
                    let guilds: Vec<_> = app
                        .settings
                        .read()
                        .values()
                        .filter(|s| s.voice_channel.is_some())
                        .map(|s| s.guild)
                        .collect();
                    for guild in guilds {
                        if app.restore(&ctx, guild).await.is_err() {
                            tracing::warn!(event = "voice_restore_failed", guild);
                        }
                    }
                }
            }));
        }
    }

    async fn cache_ready(&self, ctx: Context, guilds: Vec<GuildId>) {
        for guild in guilds {
            if self.0.restore(&ctx, guild.get()).await.is_err() {
                tracing::warn!(event = "voice_restore_failed", guild = guild.get());
            }
        }
    }

    async fn guild_create(&self, ctx: Context, guild: Guild, _is_new: Option<bool>) {
        if self.0.restore(&ctx, guild.id.get()).await.is_err() {
            tracing::warn!(event = "voice_restore_failed", guild = guild.id.get());
        }
    }

    async fn interaction_create(&self, ctx: Context, interaction: Interaction) {
        if let Interaction::Command(command) = interaction {
            commands::handle(&self.0, &ctx, &command).await;
        }
    }

    async fn message(&self, ctx: Context, message: Message) {
        if message.author.bot || self.0.closing.load(Ordering::Relaxed) {
            return;
        }
        let Some(guild) = message.guild_id else {
            return;
        };
        let settings = self.0.settings(guild.get());
        if !settings.enabled || settings.read_channel != Some(message.channel_id.get()) {
            return;
        }
        // キャッシュ内の名前だけを使い、投稿ごとのHTTP問い合わせを避ける。
        let clean = {
            let cached = message
                .content
                .contains('<')
                .then(|| ctx.cache.guild(guild))
                .flatten();
            self.0
                .synth
                .text
                .clean_content(&message.content, |kind, id| match kind {
                    "#" => cached
                        .as_ref()
                        .and_then(|g| g.channels.get(&ChannelId::new(id)))
                        .map(|c| format!("#{}", c.name)),
                    "@&" => cached
                        .as_ref()
                        .and_then(|g| g.roles.get(&RoleId::new(id)))
                        .map(|r| format!("@{}", r.name)),
                    _ => {
                        if let Some(member) = cached
                            .as_ref()
                            .and_then(|g| g.members.get(&UserId::new(id)))
                        {
                            return Some(format!("@{}", member.display_name()));
                        }
                        message.mentions.iter().find(|u| u.id.get() == id).map(|u| {
                            format!("@{}", u.global_name.as_deref().unwrap_or(&u.name))
                        })
                    }
                })
        };
        let text = self
            .0
            .synth
            .text
            .sanitize(&clean, !message.attachments.is_empty());
        if !text.is_empty() {
            let _ = self
                .0
                .enqueue_message(guild.get(), message.channel_id.get(), text);
        }
    }

    async fn voice_state_update(&self, ctx: Context, old: Option<VoiceState>, new: VoiceState) {
        if self.0.closing.load(Ordering::Relaxed) {
            return;
        }
        let Some(guild) = new.guild_id else {
            return;
        };
        let bot = ctx.cache.current_user().id;
        if new.user_id == bot {
            let session = self.0.sessions.lock().get(&guild.get()).cloned();
            if let Some(channel) = new.channel_id {
                if let Some(session) = session {
                    // join中に待っているvoice gateway処理自体はSongbirdへ先に配送される。
                    let Ok(_guard) = session.control.try_lock() else {
                        return;
                    };
                    if session.state.lock().manual || self.0.closing.load(Ordering::Relaxed) {
                        return;
                    }
                    let mut settings = self.0.settings(guild.get());
                    settings.voice_channel = Some(channel.get());
                    if self.0.save(settings).await.is_err() {
                        tracing::warn!(event = "settings_save_failed", guild = guild.get());
                    }
                }
            } else if old.and_then(|state| state.channel_id).is_some() {
                if let Some(session) = session {
                    session.state.lock().connected = false;
                }
                tokio::time::sleep(Duration::from_secs(3)).await;
                if self.0.restore(&ctx, guild.get()).await.is_err() {
                    tracing::warn!(event = "voice_restore_failed", guild = guild.get());
                }
            }
            return;
        }
        // 退出や同一VC内の状態変更（ミュート等）では入室SE不要のため早期終了。
        let Some(joined) = new.channel_id else {
            return;
        };
        if old.and_then(|state| state.channel_id) == Some(joined) {
            return;
        }
        let is_bot = new
            .member
            .as_ref()
            .map(|member| member.user.bot)
            .or_else(|| ctx.cache.user(new.user_id).map(|user| user.bot))
            .unwrap_or(false);
        if is_bot {
            return;
        }
        let Ok(_permit) = self.0.commands.try_acquire() else {
            tracing::warn!(event = "voice_event_busy", guild = guild.get());
            return;
        };
        let channel = self.0.voice.get(guild);
        let current = match channel {
            Some(call) => {
                let call = call.lock().await;
                call.current_channel().map(|channel| channel.0.get())
            }
            None => None,
        };
        if current != Some(joined.get()) {
            return;
        }
        match self.0.store.entrance(new.user_id.get()).await {
            Ok(Some((path, volume))) => match self.0.synth.audio_path(&path) {
                Ok(path) => {
                    let _ = self
                        .0
                        .enqueue(guild.get(), Content::Entrance(Clip::sound(path, volume)));
                }
                Err(_) => tracing::warn!(event = "missing_entrance_sound", guild = guild.get()),
            },
            Ok(None) => {}
            Err(_) => tracing::warn!(event = "entrance_lookup_failed", guild = guild.get()),
        }
    }

    async fn shard_stage_update(&self, _ctx: Context, event: ShardStageUpdateEvent) {
        // heartbeatには現在の全shard接続状態をメインループが反映する。
        tracing::info!(event = "gateway_stage", stage = ?event.new);
    }
}
