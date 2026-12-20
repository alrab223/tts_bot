mod app;
mod audio;
mod cache;
mod commands;
mod config;
mod data_tools;
mod dictionary;
mod events;
mod http;
mod reload;
#[cfg(test)]
mod regression;
mod session;
mod store;
mod synthesis;
mod text;

use anyhow::{bail, Context as _, Result};
use config::Config;
use serenity::{all::*, gateway::ConnectionStage};
use songbird::SerenityInit;
use std::{
    path::PathBuf,
    sync::{atomic::Ordering, Arc},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const HELP: &str = "\
Discord日本語読み上げBot（Rust版）

使い方:
  tts-bot [オプション]
  tts-bot <サブコマンド> [オプション]

オプション:
  --check        Discordへ接続せず、保存先・SQLite・Opus・FFmpegを確認
  --healthcheck  heartbeatを検査して終了（Bot Token不要）
  -h, --help     ヘルプを表示
  -V, --version  バージョンを表示

サブコマンド:
  import-dictionary --file <PATH> [--replace]
  restore [--source <PATH>] [--target <PATH>]
  migrate-legacy --source <PATH> [--destination <PATH>] [--merge] [--guild-id <ID>] [--keep-channels]";

enum Action {
    Run,
    Check,
    Healthcheck,
    Data(data_tools::DataCommand),
    Help,
    Version,
}

fn take_value(args: &[String], index: &mut usize, inline: Option<&str>, flag: &str) -> Result<String> {
    if let Some(value) = inline {
        return Ok(value.to_owned());
    }
    *index += 1;
    args.get(*index)
        .cloned()
        .with_context(|| format!("{flag} の値を指定してください"))
}

fn parse_args(args: &[String]) -> Result<Action> {
    let Some(first) = args.first() else {
        return Ok(Action::Run);
    };
    match first.as_str() {
        "-h" | "--help" => return Ok(Action::Help),
        "-V" | "--version" => return Ok(Action::Version),
        "--check" if args.len() == 1 => return Ok(Action::Check),
        "--healthcheck" if args.len() == 1 => return Ok(Action::Healthcheck),
        "import-dictionary" => {
            let mut file = None;
            let mut replace = false;
            let mut i = 1;
            while i < args.len() {
                let (flag, inline) = match args[i].split_once('=') {
                    Some((k, v)) => (k, Some(v)),
                    None => (args[i].as_str(), None),
                };
                match flag {
                    "-h" | "--help" => return Ok(Action::Help),
                    "--file" => file = Some(PathBuf::from(take_value(args, &mut i, inline, flag)?)),
                    "--replace" if inline.is_none() => replace = true,
                    _ => bail!("不明な引数です: {}", args[i]),
                }
                i += 1;
            }
            let file = file.context("--file を指定してください")?;
            return Ok(Action::Data(data_tools::DataCommand::ImportDictionary {
                file,
                replace,
            }));
        }
        "restore" => {
            let mut source = PathBuf::from("/import");
            let mut target = None;
            let mut i = 1;
            while i < args.len() {
                let (flag, inline) = match args[i].split_once('=') {
                    Some((k, v)) => (k, Some(v)),
                    None => (args[i].as_str(), None),
                };
                match flag {
                    "-h" | "--help" => return Ok(Action::Help),
                    "--source" => source = PathBuf::from(take_value(args, &mut i, inline, flag)?),
                    "--target" => {
                        target = Some(PathBuf::from(take_value(args, &mut i, inline, flag)?));
                    }
                    _ => bail!("不明な引数です: {}", args[i]),
                }
                i += 1;
            }
            return Ok(Action::Data(data_tools::DataCommand::Restore {
                source,
                target,
            }));
        }
        "migrate-legacy" => {
            let mut source = None;
            let mut destination = None;
            let mut merge = false;
            let mut guild_id = None;
            let mut keep_channels = false;
            let mut i = 1;
            while i < args.len() {
                let (flag, inline) = match args[i].split_once('=') {
                    Some((k, v)) => (k, Some(v)),
                    None => (args[i].as_str(), None),
                };
                match flag {
                    "-h" | "--help" => return Ok(Action::Help),
                    "--source" => {
                        source = Some(PathBuf::from(take_value(args, &mut i, inline, flag)?));
                    }
                    "--destination" => {
                        destination = Some(PathBuf::from(take_value(args, &mut i, inline, flag)?));
                    }
                    "--merge" if inline.is_none() => merge = true,
                    "--guild-id" => {
                        let raw = take_value(args, &mut i, inline, flag)?;
                        guild_id = Some(
                            raw.parse::<u64>()
                                .context("--guild-id は正の整数で指定してください")?,
                        );
                    }
                    "--keep-channels" if inline.is_none() => keep_channels = true,
                    _ => bail!("不明な引数です: {}", args[i]),
                }
                i += 1;
            }
            let source = source.context("--source を指定してください")?;
            if keep_channels && guild_id.is_none() {
                bail!("--keep-channels には --guild-id が必要です");
            }
            return Ok(Action::Data(data_tools::DataCommand::MigrateLegacy {
                source,
                destination,
                merge,
                guild_id,
                keep_channels,
            }));
        }
        _ => bail!("不明な引数または組み合わせです: {}", args.join(" ")),
    }
}

fn healthy(config: &Config) -> bool {
    let result = (|| -> Result<bool> {
        let value: f64 = std::fs::read_to_string(config.data.join("heartbeat"))?
            .trim()
            .parse()?;
        let elapsed = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs_f64() - value;
        Ok((0.0..60.0).contains(&elapsed))
    })();
    result.unwrap_or(false)
}

async fn check(config: &Config) -> Result<()> {
    config.prepare()?;
    let store = store::Store::open(&config.data.join("speech.sqlite3"))?;
    let _ = store.settings().await?;
    let mut encoder =
        opus2::Encoder::new(48000, opus2::Channels::Stereo, opus2::Application::Audio)?;
    let packet = encoder.encode(&[0i16; 1920], &mut [0u8; 4000])?;
    if packet == 0 {
        bail!("Opusエンコードに失敗しました");
    }
    let mut command = tokio::process::Command::new(&config.ffmpeg);
    command
        .arg("-version")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    let status = command.status();
    if !tokio::time::timeout(Duration::from_secs(10), status)
        .await??
        .success()
    {
        bail!("FFmpegが使えません");
    }
    println!(
        "{}",
        serde_json::json!({"ok": true, "sqlite": "read/write", "opus": "encoded", "ffmpeg": "available", "discord": "not_connected", "dave": "Songbird 0.6.1組込み・実接続は未検証"})
    );
    Ok(())
}

async fn shutdown_signal() -> Result<()> {
    #[cfg(unix)]
    {
        let mut terminate =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
        tokio::select! { result = tokio::signal::ctrl_c() => result?, _ = terminate.recv() => {} }
    }
    #[cfg(not(unix))]
    tokio::signal::ctrl_c().await?;
    Ok(())
}

async fn run(config: Arc<Config>) -> Result<()> {
    config.prepare()?;
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(config.data.join(".rust-bot.lock"))?;
    lock.try_lock()
        .context("同じDATA_DIRを使うRustプロセスが稼働中です")?;
    let _ = tokio::fs::remove_file(config.data.join("heartbeat")).await;
    let token = std::env::var("BOT_TOKEN").unwrap_or_default();
    if token.trim().is_empty() {
        tracing::error!(event = "missing_bot_token", "BOT_TOKENを設定してください");
        bail!("BOT_TOKENを設定してください");
    }
    let mut voice_config = songbird::Config::default();
    voice_config.gateway_timeout = Some(Duration::from_secs(20).into());
    voice_config.driver_timeout = Some(Duration::from_secs(20).into());
    let voice = songbird::Songbird::serenity_from_config(voice_config);
    let app = app::App::new(config.clone(), voice.clone()).await?;
    let intents = GatewayIntents::GUILDS
        | GatewayIntents::GUILD_MESSAGES
        | GatewayIntents::MESSAGE_CONTENT
        | GatewayIntents::GUILD_VOICE_STATES;
    let mut client = Client::builder(token.trim(), intents)
        .event_handler(events::Handler(app.clone()))
        .register_songbird_with(voice)
        .await?;
    // 本文・履歴を保存せず、VC状態と名前解決に必要なサーバー情報だけをキャッシュ。
    client.cache.set_max_messages(0);
    let manager = client.shard_manager.clone();
    let maintenance_app = app.clone();
    let maintenance_manager = manager.clone();
    let maintenance = tokio::spawn(async move {
        let heartbeat = maintenance_app.config.data.join("heartbeat");
        let mut ticks = tokio::time::interval(Duration::from_secs(10));
        loop {
            ticks.tick().await;
            let connected = {
                let runners = maintenance_manager.runners.lock().await;
                !runners.is_empty()
                    && runners
                        .values()
                        .all(|runner| runner.stage == ConnectionStage::Connected)
            };
            if connected && !maintenance_app.closing.load(Ordering::Relaxed) {
                if let Ok(now) = SystemTime::now().duration_since(UNIX_EPOCH) {
                    if tokio::fs::write(&heartbeat, now.as_secs_f64().to_string())
                        .await
                        .is_err()
                    {
                        tracing::warn!(event = "heartbeat_write_failed");
                    }
                }
            }
        }
    });
    let result = tokio::select! {
        result = client.start() => result.map_err(anyhow::Error::from),
        result = shutdown_signal() => result,
    };
    app.shutdown().await;
    maintenance.abort();
    let _ = maintenance.await;
    manager.shutdown_all().await;
    let _ = tokio::fs::remove_file(config.data.join("heartbeat")).await;
    drop(lock);
    result
}

async fn entry() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let action = match parse_args(&args) {
        Ok(action) => action,
        Err(error) => {
            eprintln!("{error}\n\n{HELP}");
            return Err(error);
        }
    };
    match action {
        Action::Help => {
            println!("{HELP}");
            return Ok(());
        }
        Action::Version => {
            println!("tts-bot {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        _ => {}
    }
    let config = Arc::new(Config::from_env().map_err(|error| {
        // Configのエラーは変数名と検査理由のみで、値や認証情報を含まない。
        tracing::error!(event = "configuration_invalid", reason = %error);
        error
    })?);
    match action {
        Action::Healthcheck => {
            if !healthy(&config) {
                bail!("heartbeatが期限切れ、またはありません");
            }
            Ok(())
        }
        Action::Data(command) => data_tools::execute(command, &config),
        Action::Check => check(&config).await,
        Action::Run => run(config).await,
        Action::Help | Action::Version => unreachable!(),
    }
}

fn main() {
    // 合成専用プロセスは .env、Discord、DB、常駐タスクを初期化しない。
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new(reload::PROTOCOL)) {
        if reload::serve().is_err() {
            std::process::exit(1);
        }
        return;
    }
    let _ = dotenvy::dotenv();
    // 低CPU環境向け。音声ミキサーはSongbird側のスケジューラーが管理する。
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .max_blocking_threads(4)
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(_) => {
            eprintln!("非同期ランタイムの初期化に失敗しました");
            std::process::exit(1);
        }
    };
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn,tts_bot=info"));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .json()
        .init();
    if runtime.block_on(entry()).is_err() {
        // HTTPエラー文字列や本文・トークン・秘密鍵を出さない。
        tracing::error!(
            event = "process_failed",
            "処理に失敗しました。設定・権限・ネットワークと直前のイベントログを確認してください"
        );
        std::process::exit(1);
    }
}
