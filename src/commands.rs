use crate::{
    app::App,
    http,
    session::Content,
    store::Sound,
    synthesis::{extension, valid_volume, SOUND_EXTENSIONS},
};
use anyhow::{bail, Context as _, Result};
use serenity::all::*;
use std::{path::Path, sync::Arc};

pub const CONNECT: &str = "botをボイスチャンネルに召喚";
pub const DISCONNECT: &str = "botをボイスチャットから追い出す";
pub const TOGGLE: &str = "読み上げ機能のオンオフ";
pub const READ_CHANNEL: &str = "読み上げチャンネル設定";
pub const STOP: &str = "読み上げ停止";
pub const READ: &str = "朗読";
pub const DICTIONARY: &str = "読み上げ辞書更新";
pub const SOUND: &str = "se追加";
pub const RELOAD: &str = "reload";

pub fn definitions() -> Vec<CreateCommand> {
    vec![
        CreateCommand::new(RELOAD)
            .description("運用者専用。全サーバーの読み上げ処理を無停止で更新します")
            .dm_permission(false),
        CreateCommand::new(CONNECT)
            .description("指定IDまたは参加中のVCに接続し、このチャンネルを読み上げます")
            .dm_permission(false)
            .add_option(
                CreateCommandOption::new(
                    CommandOptionType::String,
                    "vc_id",
                    "接続先VCのチャンネルID（省略時は実行者が参加中のVC）",
                )
                .min_length(1)
                .max_length(20),
            ),
        CreateCommand::new(DISCONNECT)
            .description("読み上げ待ちを破棄し、VCから退出します")
            .dm_permission(false),
        CreateCommand::new(TOGGLE)
            .description("このサーバーの読み上げを切り替えます")
            .dm_permission(false),
        CreateCommand::new(READ_CHANNEL)
            .description("このチャンネルを読み上げ対象に設定し、読み上げをオンにします")
            .dm_permission(false),
        CreateCommand::new(STOP)
            .description("再生中の音声と、このサーバーの読み上げ待ちを停止します")
            .dm_permission(false),
        CreateCommand::new(READ)
            .description("指定したテキストを読み上げます")
            .dm_permission(false)
            .add_option(
                CreateCommandOption::new(
                    CommandOptionType::String,
                    "text",
                    "読み上げるテキスト（最大100文字）",
                )
                .required(true),
            ),
        CreateCommand::new(DICTIONARY)
            .description("SQLiteから辞書を再読み込みします")
            .dm_permission(false),
        CreateCommand::new(SOUND)
            .description("読み上げ文中の単語で再生するSEを登録します")
            .dm_permission(false)
            .add_option(
                CreateCommandOption::new(
                    CommandOptionType::Attachment,
                    "音声ファイル",
                    "登録する音声ファイル",
                )
                .required(true),
            )
            .add_option(
                CreateCommandOption::new(
                    CommandOptionType::String,
                    "トリガー",
                    "文中で再生する単語",
                )
                .required(true),
            )
            .add_option(CreateCommandOption::new(
                CommandOptionType::Number,
                "音量",
                "音量（初期値0.1、0〜1）",
            ))
            .add_option(CreateCommandOption::new(
                CommandOptionType::Integer,
                "short",
                "文中再生は1、無効は0（初期値1）",
            ))
            .add_option(CreateCommandOption::new(
                CommandOptionType::Integer,
                "優先度",
                "小さい数を優先（初期値1）",
            )),
    ]
}

#[derive(Debug)]
struct CommandInputError(&'static str);

impl std::fmt::Display for CommandInputError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.0)
    }
}

impl std::error::Error for CommandInputError {}

// DiscordのInteger引数は精度上限があるため、snowflakeは文字列で受け取る。
pub(crate) fn parse_voice_channel_id(value: &str) -> Result<ChannelId> {
    let value = value.trim();
    let id = value
        .parse::<u64>()
        .ok()
        .filter(|id| *id != 0 && value.bytes().all(|byte| byte.is_ascii_digit()))
        .ok_or(CommandInputError(
            "vc_idにはVCのチャンネルIDを半角数字で指定してください。",
        ))?;
    Ok(ChannelId::new(id))
}

pub(crate) fn validate_voice_channel(channel: &GuildChannel, guild: GuildId) -> Result<ChannelId> {
    if channel.guild_id != guild {
        return Err(
            CommandInputError("このサーバー内のVCのチャンネルIDを指定してください。").into(),
        );
    }
    if channel.kind != ChannelType::Voice {
        return Err(CommandInputError("通常のボイスチャンネルのIDを指定してください。").into());
    }
    Ok(channel.id)
}

async fn connect_target(
    ctx: &Context,
    command: &CommandInteraction,
    guild: GuildId,
) -> Result<ChannelId> {
    if let Some(value) = option(command, "vc_id") {
        let CommandDataOptionValue::String(value) = value else {
            return Err(CommandInputError(
                "vc_idにはVCのチャンネルIDを半角数字で指定してください。",
            )
            .into());
        };
        let id = parse_voice_channel_id(value)?;
        let channel = id.to_channel(&ctx.http).await.map_err(|_| {
            CommandInputError(
                "指定したVCを確認できません。IDとBotのチャンネル閲覧権限を確認してください。",
            )
        })?;
        let channel = channel.guild().ok_or(CommandInputError(
            "このサーバー内のVCのチャンネルIDを指定してください。",
        ))?;
        return validate_voice_channel(&channel, guild);
    }
    let cached = ctx.cache.guild(guild).ok_or(CommandInputError(
        "サーバー情報を取得できません。少し待ってから実行してください。",
    ))?;
    let channel = cached
        .voice_states
        .get(&command.user.id)
        .and_then(|state| state.channel_id)
        .and_then(|id| cached.channels.get(&id))
        .ok_or(CommandInputError(
            "vc_idを指定するか、先にボイスチャンネルへ参加してください。",
        ))?;
    validate_voice_channel(channel, guild)
}

fn option<'a>(command: &'a CommandInteraction, name: &str) -> Option<&'a CommandDataOptionValue> {
    command
        .data
        .options
        .iter()
        .find(|o| o.name == name)
        .map(|o| &o.value)
}

fn string<'a>(command: &'a CommandInteraction, name: &str) -> Result<&'a str> {
    match option(command, name) {
        Some(CommandDataOptionValue::String(value)) => Ok(value),
        _ => bail!("必要な引数がありません。"),
    }
}

fn integer(command: &CommandInteraction, name: &str, default: i64) -> Result<i64> {
    match option(command, name) {
        None => Ok(default),
        Some(CommandDataOptionValue::Integer(value)) => Ok(*value),
        _ => bail!("整数を指定してください。"),
    }
}

fn safe_mentions() -> CreateAllowedMentions {
    CreateAllowedMentions::new()
        .everyone(false)
        .all_users(false)
        .all_roles(false)
        .replied_user(false)
}

pub async fn handle(app: &Arc<App>, ctx: &Context, command: &CommandInteraction) {
    let outcome = respond(app, ctx, command).await;
    if outcome.is_err() {
        tracing::warn!(
            event = "command_response_failed",
            command = command.data.name.as_str()
        );
    }
}

async fn respond(app: &Arc<App>, ctx: &Context, command: &CommandInteraction) -> Result<()> {
    let Some(guild) = command.guild_id else {
        command
            .create_response(
                &ctx.http,
                CreateInteractionResponse::Message(
                    CreateInteractionResponseMessage::new()
                        .content("サーバー内で実行してください。")
                        .ephemeral(true)
                        .allowed_mentions(safe_mentions()),
                ),
            )
            .await?;
        return Ok(());
    };
    let permit = app.commands.try_acquire();
    if permit.is_err() {
        command
            .create_response(
                &ctx.http,
                CreateInteractionResponse::Message(
                    CreateInteractionResponseMessage::new()
                        .content("処理が混み合っています。少し待ってから実行してください。")
                        .ephemeral(true),
                ),
            )
            .await?;
        return Ok(());
    }
    let _permit = permit?;
    // キュー追加・停止には外部通信を挟まず、受付順を保持する。
    if command.data.name == READ || command.data.name == STOP {
        let result = if command.data.name == STOP {
            app.stop(guild.get());
            Ok("読み上げを停止しました。".to_owned())
        } else {
            match string(command, "text") {
                Ok(text) if !text.trim().is_empty() && text.chars().count() <= 100 => app
                    .enqueue(guild.get(), Content::Text(text.into()))
                    .map(|_| "読み上げを受け付けました。".into()),
                _ => Err(anyhow::anyhow!("1〜100文字で入力してください。")),
            }
        };
        let content = result.unwrap_or_else(|error| error.to_string());
        command
            .create_response(
                &ctx.http,
                CreateInteractionResponse::Message(
                    CreateInteractionResponseMessage::new()
                        .content(content)
                        .ephemeral(true)
                        .allowed_mentions(safe_mentions()),
                ),
            )
            .await?;
        return Ok(());
    }
    command
        .create_response(
            &ctx.http,
            CreateInteractionResponse::Defer(
                CreateInteractionResponseMessage::new().ephemeral(command.data.name != TOGGLE),
            ),
        )
        .await?;
    let result = execute(app, ctx, command, guild).await;
    let content = match result {
        Ok(content) => content,
        Err(error) if error.downcast_ref::<CommandInputError>().is_some() => error.to_string(),
        Err(_) => {
            tracing::warn!(
                event = "command_failed",
                guild = guild.get(),
                command = command.data.name.as_str()
            );
            // APIエラーにはURLや認証関連の値が入り得るため、そのまま表示しない。
            match command.data.name.as_str() {
                CONNECT => "VCに接続できません。Botの接続・発言権限、同時VC数の上限を確認してください。",
                DICTIONARY => "辞書を更新できません。SQLiteの辞書データと容量上限を確認してください。",
                RELOAD => "更新できませんでした。現在の処理を維持します。更新ファイル・実行権限・互換性を確認してください。",
                SOUND => "SEを登録できませんでした。単語・音声形式・音量0〜1・short 0/1・20MiB以下を確認してください。",
                _ => "処理に失敗しました。設定と接続状態を確認してください。",
            }.to_owned()
        }
    };
    command
        .edit_response(
            &ctx.http,
            EditInteractionResponse::new()
                .content(content)
                .allowed_mentions(safe_mentions()),
        )
        .await?;
    Ok(())
}

async fn execute(
    app: &Arc<App>,
    ctx: &Context,
    command: &CommandInteraction,
    guild: GuildId,
) -> Result<String> {
    match command.data.name.as_str() {
        RELOAD => app.synth.reload.activate(command.user.id.get()).await,
        CONNECT => {
            let channel = connect_target(ctx, command, guild).await?;
            app.connect(guild.get(), channel, command.channel_id)
                .await?;
            Ok(format!(
                "VC <#{}> に接続しました。このチャンネルを読み上げます。",
                channel.get()
            ))
        }
        READ_CHANNEL => {
            app.set_read_channel(guild.get(), command.channel_id)
                .await?;
            Ok("このチャンネルを読み上げ対象に設定し、読み上げをオンにしました。VCへの接続には召喚コマンドを使用してください。".into())
        }
        DISCONNECT => {
            app.disconnect(guild.get()).await?;
            Ok("VCから退出しました。".into())
        }
        TOGGLE => {
            let session = app.session(guild.get())?;
            let _guard = session.control.lock().await;
            let mut settings = app.settings(guild.get());
            settings.enabled = !settings.enabled;
            settings.read_channel = if settings.enabled {
                Some(command.channel_id.get())
            } else {
                None
            };
            let enabled = settings.enabled;
            app.save(settings).await?;
            if !enabled {
                session.stop();
            }
            Ok(if enabled {
                "読み上げをオンにしました。"
            } else {
                "読み上げをオフにしました。"
            }
            .into())
        }
        DICTIONARY => {
            let count = app
                .synth
                .dictionary
                .load(&app.store, app.config.dictionary_bytes)
                .await?;
            let _ = app.reload_sounds().await;
            Ok(format!("辞書を更新しました（{count}件）。"))
        }
        SOUND => {
            let word = string(command, "トリガー")?;
            let volume = match option(command, "音量") {
                None => 0.1,
                Some(CommandDataOptionValue::Number(value)) => *value as f32,
                _ => bail!("音量が不正です"),
            };
            let short = integer(command, "short", 1)?;
            let priority = integer(command, "優先度", 1)?;
            let id = match option(command, "音声ファイル") {
                Some(CommandDataOptionValue::Attachment(id)) => id,
                _ => bail!("音声ファイルがありません"),
            };
            let attachment = command
                .data
                .resolved
                .attachments
                .get(id)
                .context("添付がありません")?;
            let suffix = extension(Path::new(&attachment.filename));
            if word.trim().is_empty()
                || !valid_volume(volume)
                || !(0..=1).contains(&short)
                || !SOUND_EXTENSIONS.contains(&suffix.as_str())
                || attachment.size > 20 * 1024 * 1024
            {
                bail!("SEの引数が不正です");
            }
            let relative = format!("audio/se_{}.{suffix}", uuid::Uuid::new_v4().simple());
            let path = app.config.data.join(&relative);
            let result = async {
                http::download(&app.synth.client, &attachment.url, &path, 20 * 1024 * 1024).await?;
                app.store
                    .add_sound(Sound {
                        word: word.trim().into(),
                        path: relative,
                        volume,
                        short,
                        priority,
                    })
                    .await?;
                app.reload_sounds().await
            }
            .await;
            if result.is_err() {
                let _ = tokio::fs::remove_file(path).await;
            }
            result?;
            Ok(format!("SEを登録しました。トリガー: {word}"))
        }
        _ => bail!("未知のコマンドです"),
    }
}
