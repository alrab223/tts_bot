// この環境では未実行。別環境でcargo testを実施する。
use crate::{
    app::App,
    cache::DiskCache,
    commands,
    config::Config,
    data_tools,
    session::{Content, Job, Session},
    store::{Settings, Sound, Store},
    text::{self, Part, TextProcessor},
};
use anyhow::{Context as _, Result};
use serenity::all::{ChannelId, ChannelType, GuildChannel, GuildId};
use std::{fs, sync::Arc, time::Instant};

#[tokio::test]
async fn dictionary_migrates_once_and_reload_keeps_order() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("dictionary.csv");
    fs::write(&path, "word,reading,priority\na,A,2\nb,B,1\nc,C,1\n")?;
    let store = Store::open(&directory.path().join("speech.sqlite3"))?;
    let csv = path.clone();
    store.run(move |db| crate::dictionary::migrate_csv_once(db, &csv, 8192)).await?;
    let dictionary = crate::dictionary::Dictionary::new();
    assert_eq!(dictionary.load(&store, 8192).await?, 3);
    let snapshot = dictionary.snapshot();
    assert_eq!(snapshot.iter().map(|rule| rule.word.as_str()).collect::<Vec<_>>(), vec!["b", "c", "a"]);
    store.run(|db| { db.execute("DELETE FROM tts_dictionary", [])?; Ok(()) }).await?;
    store.run(move |db| crate::dictionary::migrate_csv_once(db, &path, 8192)).await?;
    assert_eq!(dictionary.load(&store, 8192).await?, 0);
    Ok(())
}

#[test]
fn dictionary_import_rejects_overwrite_and_preserves_data_on_failure() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("dictionary.csv");
    let mut db = rusqlite::Connection::open_in_memory()?;
    db.execute_batch(crate::store::SCHEMA)?;
    fs::write(&path, "word,reading,priority\na,A,1\n")?;
    assert_eq!(crate::dictionary::import_csv(&mut db, &path, 8192, false)?, 1);
    fs::write(&path, [0xff])?;
    assert!(crate::dictionary::import_csv(&mut db, &path, 8192, true).is_err());
    fs::write(&path, "word,reading,priority\nb,B,1\n")?;
    assert!(crate::dictionary::import_csv(&mut db, &path, 8192, false).is_err());
    let word: String = db.query_row("SELECT word FROM tts_dictionary", [], |r| r.get(0))?;
    assert_eq!(word, "a");
    Ok(())
}

#[test]
fn voice_channel_ids_are_exact_and_invalid_inputs_are_rejected() -> Result<()> {
    assert_eq!(
        commands::parse_voice_channel_id(" 1234567890123456789 ")?.get(),
        1234567890123456789
    );
    for value in [
        "",
        "0",
        "-1",
        "+1",
        "1.5",
        "1e18",
        "<#123>",
        "１２３",
        "18446744073709551616",
    ] {
        assert!(commands::parse_voice_channel_id(value).is_err(), "{value}");
    }
    Ok(())
}

#[test]
fn explicit_voice_target_must_be_a_normal_voice_channel_in_the_same_guild() -> Result<()> {
    let mut value = serde_json::to_value(GuildChannel::default())?;
    value["id"] = serde_json::json!("200");
    value["guild_id"] = serde_json::json!("1");
    value["type"] = serde_json::json!(2);
    let mut channel: GuildChannel = serde_json::from_value(value)?;
    assert_eq!(
        commands::validate_voice_channel(&channel, GuildId::new(1))?.get(),
        200
    );
    assert!(commands::validate_voice_channel(&channel, GuildId::new(2)).is_err());
    for kind in [ChannelType::Text, ChannelType::Stage] {
        channel.kind = kind;
        assert!(commands::validate_voice_channel(&channel, GuildId::new(1)).is_err());
    }
    Ok(())
}

#[test]
fn command_schema_preserves_existing_commands_and_adds_channel_configuration() -> Result<()> {
    let definitions = serde_json::to_value(commands::definitions())?;
    let definitions = definitions
        .as_array()
        .context("Command definitions are not an array")?;
    assert_eq!(definitions.len(), 9);
    for name in [
        commands::RELOAD,
        commands::CONNECT,
        commands::DISCONNECT,
        commands::TOGGLE,
        commands::STOP,
        commands::READ,
        commands::DICTIONARY,
        commands::SOUND,
        commands::READ_CHANNEL,
    ] {
        assert!(
            definitions.iter().any(|command| command["name"] == name),
            "{name}"
        );
    }
    let connect = definitions
        .iter()
        .find(|command| command["name"] == commands::CONNECT)
        .context("Connect command is missing")?;
    assert_eq!(connect["options"][0]["name"], "vc_id");
    assert_eq!(connect["options"][0]["type"], 3);
    assert_eq!(connect["options"][0]["required"], false);
    Ok(())
}

pub(crate) fn test_config(directory: &tempfile::TempDir) -> Arc<Config> {
    Arc::new(Config {
        data: directory.path().join("data"),
        ffmpeg: "ffmpeg".into(),
        queue_limit: 32,
        max_sessions: 8,
        synthesis_concurrency: 2,
        cache_bytes: 1024 * 1024,
        cache_age_secs: 86400,
        response_bytes: 4 * 1024 * 1024,
        dictionary_bytes: 8 * 1024 * 1024,
        max_render_chars: 10000,
        command_guild: None,
    })
}

#[tokio::test]
async fn read_channel_configuration_persists_and_preserves_voice_target() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let config = test_config(&directory);
    config.prepare()?;
    let app = App::new(config, songbird::Songbird::serenity()).await?;
    app.save(Settings {
        guild: 1,
        enabled: false,
        read_channel: Some(100),
        voice_channel: Some(200),
    })
    .await?;
    let first = app.session(1)?;
    let other = app.session(2)?;
    for session in [&first, &other] {
        session.state.lock().queue.push_back(Job {
            content: Content::Text("old".into()),
            generation: 0,
            accepted: Instant::now(),
            id: 1,
        });
    }
    app.set_read_channel(1, ChannelId::new(101)).await?;
    assert!(app.settings(1).enabled);
    assert_eq!(app.settings(1).read_channel, Some(101));
    assert_eq!(app.settings(1).voice_channel, Some(200));
    assert!(first.state.lock().queue.is_empty());
    assert_eq!(other.state.lock().queue.len(), 1);
    let generation = first.state.lock().generation;
    app.set_read_channel(1, ChannelId::new(101)).await?;
    assert_eq!(first.state.lock().generation, generation);
    app.enqueue_message(1, 100, "stale channel".into())?;
    assert!(first.state.lock().queue.is_empty());
    let saved = app.store.settings().await?;
    let saved = saved
        .iter()
        .find(|s| s.guild == 1)
        .context("Settings were not saved")?;
    assert!(saved.enabled);
    assert_eq!(
        (saved.read_channel, saved.voice_channel),
        (Some(101), Some(200))
    );
    app.shutdown().await;
    Ok(())
}

#[test]
fn text_limits_and_url_replacement_match_python() -> Result<()> {
    let processor = TextProcessor::new()?;
    assert_eq!(
        processor.sanitize("https://example.test/path?a=1", false),
        "URL省略"
    );
    assert_eq!(processor.sanitize("", true), "画像が添付されました");
    assert_eq!(processor.sanitize("!command", false), "");
    assert_eq!(
        processor.sanitize(&"あ".repeat(101), false),
        "文字数が多いため省略します"
    );
    assert_eq!(
        processor.sanitize(&"あ".repeat(100), false),
        "あ".repeat(100)
    );
    assert_eq!(
        processor.sanitize("a\na\na\na\na\n", false),
        "改行が多数検出されたため、省略します"
    );
    Ok(())
}

#[test]
fn dictionary_priority_and_se_before_dictionary() -> Result<()> {
    let rules = text::normalize(vec![
        vec!["word".into(), "reading".into()],
        vec!["abc".into(), "x".into(), "10".into()],
        vec!["abcd".into(), "y".into(), "2".into()],
    ]);
    assert_eq!(text::replace("abcd", &rules, 10000)?, "y");
    let sounds = vec![
        Sound {
            word: "SE".into(),
            path: "audio/a.mp3".into(),
            volume: 0.1,
            short: 1,
            priority: 1,
        },
        Sound {
            word: "off".into(),
            path: "audio/b.mp3".into(),
            volume: 0.1,
            short: 0,
            priority: 1,
        },
    ];
    let parts = text::split_sounds("前SE後SEoff", &sounds);
    assert_eq!(parts.len(), 5);
    assert!(matches!(parts[0], Part::Text("前")));
    assert!(matches!(parts[1], Part::Sound(s) if s.word == "SE"));
    assert!(matches!(parts[4], Part::Text("off")));
    Ok(())
}

#[test]
fn gtts_preprocessing_and_unicode_chunks() -> Result<()> {
    let processor = TextProcessor::new()?;
    assert_eq!(
        processor.gtts_tokens("Dr. Esq. co-\noperate!"),
        vec!["Dr Esquire cooperate!"]
    );
    assert_eq!(processor.gtts_tokens("esq. ESQ."), vec!["Esquire Esquire"]);
    assert!(processor.gtts_tokens("？！").is_empty());
    let chunks = processor.gtts_tokens(&"あ".repeat(250));
    assert_eq!(
        chunks.iter().map(|c| c.chars().count()).collect::<Vec<_>>(),
        vec![100, 100, 50]
    );
    // 100文字超での句読点・時刻コロン・頭字語ピリオドの分割互換性を確認。
    let repeated = "あ".repeat(90);
    let long = format!("U.S.A. 12:30 note: {repeated}。次！終わり");
    let split = processor.gtts_tokens(&long);
    assert_eq!(
        split,
        vec!["U.S.A. 12:30 note", repeated.as_str(), "次！", "終わり"]
    );
    Ok(())
}

#[test]
fn cache_pins_prevent_eviction_and_quota_is_enforced() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let cache = DiskCache::new(directory.path().to_owned(), 6, 86400)?;
    let first = directory.path().join("source-first");
    fs::write(&first, b"123456")?;
    let pinned = cache.install("first", &first)?;
    let second = directory.path().join("source-second");
    fs::write(&second, b"a")?;
    assert!(cache.install("second", &second).is_err());
    assert!(pinned.path.is_file());
    drop(pinned);
    let pinned = cache.install("second", &second)?;
    assert!(pinned.path.is_file());
    assert!(!directory.path().join("first.mp3").exists());
    Ok(())
}

#[test]
fn stop_is_local_and_invalidates_inflight_generation() {
    let first = Session::new();
    let other = Session::new();
    for session in [&first, &other] {
        session.state.lock().queue.push_back(Job {
            content: Content::Text("text".into()),
            generation: 0,
            accepted: Instant::now(),
            id: 1,
        });
    }
    first.stop();
    assert_eq!(first.state.lock().queue.len(), 0);
    assert_eq!(first.state.lock().generation, 1);
    assert_eq!(other.state.lock().queue.len(), 1);
    assert_eq!(other.state.lock().generation, 0);
}

#[tokio::test]
async fn existing_sqlite_columns_and_tables_are_retained() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("speech.sqlite3");
    let db = rusqlite::Connection::open(&path)?;
    db.execute_batch("CREATE TABLE guild_settings(guild_id INTEGER PRIMARY KEY,read_enabled INTEGER,read_channel_id INTEGER,voice_channel_id INTEGER,vits_enabled INTEGER DEFAULT 1);
        INSERT INTO guild_settings VALUES (1,1,100,200,1);
        CREATE TABLE voice_profiles(user_id INTEGER); INSERT INTO voice_profiles VALUES (123);")?;
    drop(db);
    let store = Store::open(&path)?;
    let settings = store.settings().await?;
    assert_eq!(settings[0].read_channel, Some(100));
    let mut settings = settings[0].clone();
    settings.enabled = false;
    store.save(settings).await?;
    let db = rusqlite::Connection::open(path)?;
    assert_eq!(
        db.query_row(
            "SELECT vits_enabled FROM guild_settings WHERE guild_id=1",
            [],
            |r| r.get::<_, i64>(0)
        )?,
        1
    );
    assert_eq!(
        db.query_row("SELECT user_id FROM voice_profiles", [], |r| r
            .get::<_, i64>(0))?,
        123
    );
    Ok(())
}

#[test]
fn late_disconnect_from_old_driver_does_not_override_new_connection() {
    let session = Session::new();
    session.state.lock().connection_epoch = 2;
    session.connection_update(2, true);
    session.connection_update(1, false);
    assert!(session.state.lock().connected);
    session.connection_update(2, false);
    assert!(!session.state.lock().connected);
}

#[test]
fn legacy_migration_keeps_zero_volume_and_first_duplicate() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let source = directory.path().join("legacy");
    fs::create_dir_all(source.join("data"))?;
    fs::create_dir_all(source.join("music/se"))?;
    fs::write(source.join("music/se/clip.mp3"), b"audio")?;
    let db = rusqlite::Connection::open(source.join("data/bot.sqlite3"))?;
    db.execute_batch(
        "CREATE TABLE read_text_se(word,sound_path,volume,short,priority);
        INSERT INTO read_text_se VALUES ('SE','music/se/clip.mp3',0.0,1,0);
        CREATE TABLE enter_se(id,name,se,volume);
        INSERT INTO enter_se VALUES (123,'first','music/se/clip.mp3',0.3);
        INSERT INTO enter_se VALUES (123,'second','music/se/clip.mp3',0.9);
        CREATE TABLE reminders(secret); INSERT INTO reminders VALUES ('not copied');",
    )?;
    drop(db);
    let original = fs::read(source.join("data/bot.sqlite3"))?;
    let destination = directory.path().join("exported");
    let report = data_tools::migrate(&source, &destination, false, None, false)?;
    assert_eq!((report.sounds, report.entrances), (1, 1));
    let db = rusqlite::Connection::open(destination.join("speech.sqlite3"))?;
    assert_eq!(
        db.query_row("SELECT volume FROM read_text_se", [], |r| r
            .get::<_, f64>(0))?,
        0.0
    );
    assert_eq!(
        db.query_row("SELECT name FROM enter_se WHERE id=123", [], |r| r
            .get::<_, String>(0))?,
        "first"
    );
    assert_eq!(fs::read(source.join("data/bot.sqlite3"))?, original);
    assert!(data_tools::migrate(&source, &destination, false, None, false).is_err());
    Ok(())
}

#[test]
fn restore_copies_database_and_refuses_overwrite() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let source = directory.path().join("backup");
    fs::create_dir(&source)?;
    let db = rusqlite::Connection::open(source.join("speech.sqlite3"))?;
    db.execute_batch("CREATE TABLE marker(value); INSERT INTO marker VALUES (1);")?;
    drop(db);
    let target = directory.path().join("restore");
    data_tools::restore(&source, &target)?;
    assert!(data_tools::restore(&source, &target).is_err());
    let db = rusqlite::Connection::open(target.join("speech.sqlite3"))?;
    assert_eq!(
        db.query_row("SELECT value FROM marker", [], |r| r.get::<_, i64>(0))?,
        1
    );
    Ok(())
}
