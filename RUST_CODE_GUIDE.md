# Rust版 Discord読み上げBot コード解説

この文書は、`src/` の現在の実装を、Pythonとdiscord.pyを読める人向けに説明します。Rustの文法を一から網羅するのではなく、このBotのコードを追うために必要な部分を取り上げます。実行方法や環境変数の詳細は [README.md](README.md) を参照してください。

## 1. 全体像

このBotはDiscordのメッセージを受け取り、読み上げ対象なら文章を整え、音声を作ってボイスチャンネル（VC）で再生します。スラッシュコマンドでVCへの参加や設定変更も行います。

```text
Discordの投稿
  → events.rs: messageイベントを受信、対象の投稿か判定
  → text.rs: メンションやURLなどを読み上げ用に整形
  → app.rs / session.rs: サーバー別の待ち行列に追加
  → synthesis.rs: 文中SEと文章に分割、辞書適用、音声生成
  → audio.rs / Songbird: 順番にVCへ再生
```

Discordの通信は **Serenity**、VCへの接続と再生は **Songbird**、非同期処理は **Tokio** を使います。discord.pyでは一つのライブラリで扱っていたイベントやVC周りが、ここでは複数のライブラリに分かれています。音声合成にはGoogle翻訳の非公式な日本語TTSをHTTPで呼び出します。

### ファイルの役割

| ファイル | 役割 |
| --- | --- |
| `main.rs` | 起動、設定読み込み、Discordクライアント作成、終了処理 |
| `config.rs` | 環境変数の読み込みと値の検証 |
| `events.rs` | Discordのイベントを受け取り、処理を振り分ける |
| `commands.rs` | スラッシュコマンドの定義、引数の確認、実行と応答 |
| `app.rs` | 共有状態、VC接続、キュー受付、再生ワーカーの管理 |
| `session.rs` | サーバーごとのキューや再生・接続状態、停止通知 |
| `text.rs` | 投稿の整形、辞書置換、文中SEへの分割、TTS用の分割 |
| `synthesis.rs` | 音声生成、SEの参照、キャッシュの利用 |
| `audio.rs` | Songbirdでの再生と完了待ち、必要なSEのFFmpeg変換 |
| `cache.rs` | 生成済みMP3の保存、容量管理、使用中ファイルの保護 |
| `store.rs` | SQLiteのテーブル定義と設定・SEの読み書き |
| `dictionary.rs` | 辞書のSQLiteからの読み込みとCSV取り込み |
| `http.rs` | HTTPクライアント、応答やダウンロードの容量制限 |
| `data_tools.rs` | 辞書インポート、復元、旧データ移行のCLI処理 |
| `regression.rs` | 辞書、キューなどの回帰テスト。通常の実行バイナリには含まれない |

## 2. Rustのコードを読むための基礎

### モジュールと依存ライブラリ

`main.rs` の `mod events;` は `src/events.rs` をこのプログラムのモジュールとして読み込みます。`use crate::app::App;` は自分のプログラム内の `App` を参照する宣言で、Pythonの `from ... import ...` に近いものです。外部ライブラリとそのバージョンは `Cargo.toml` に記載され、`Cargo.lock` は解決済みの依存バージョンを固定します。

### struct、impl、enum

```rust
pub struct Settings {
    pub guild: u64,
    pub enabled: bool,
    pub read_channel: Option<u64>,
}
```

`struct` は名前付きフィールドをまとめた型で、Pythonのdataclassに近い存在です。上は説明用に一部を抜粋しています。`pub` は他のモジュールから参照できること、`u64` は符号なし64ビット整数を表します。`impl Settings { ... }` はその型の関数やメソッドの定義です。`&self` は自分自身を借りて参照するメソッドの引数です。

`enum` は複数の種類を一つの型で表します。`session.rs` の `Content` は `Text(String)` または `Entrance(Clip)` で、キューに文章か入室音声のどちらかを入れます。`match` は種類ごとに中身を取り出して分岐します。

### Option、Result、`?`

`Option<T>` は値がある `Some(value)` とない `None` を表します。たとえば `read_channel: Option<u64>` は、読み上げチャンネルが未設定の場合を型で表しています。

`Result<T>` は成功の `Ok(value)` と失敗の `Err(error)` です。このプロジェクトでは主に `anyhow::Result` を使用します。`?` は成功なら中身を取り出し、失敗なら呼び出し元へエラーを返します。例：

```rust
let store = Store::open(&config.data.join("speech.sqlite3"))?;
let settings = store.settings().await?;
```

最初はDBを開き、次に設定を取得します。どちらかが失敗すると、その関数はそこでエラーを返します。Pythonの例外伝播に似ていますが、戻り値の型に失敗する可能性が現れる点が異なります。`let Some(guild) = message.guild_id else { return; };` は、値があれば取り出し、なければ処理を終了する書き方です。

### 所有、借用、clone

Rustでは値の寿命と使用方法をコンパイラが検査します。`String` は所有する文字列、`&str` は借りて読む文字列です。`&value` は値を借り、`&mut value` は変更可能に借ります。所有権を渡すと、元の変数は原則としてその値を使えなくなります。

`clone()` は複製です。ただし `Arc<T>` の `clone()` は通常、内側のデータ全体を複製するのではなく、同じデータを共有する参照を増やします。コード中の `Arc<App>` は複数のイベントやタスクからアプリの状態を共有するために使います。

### asyncと並行処理

`async fn` と `.await` はPythonの `async def` / `await` と同様、非同期処理の待機を表します。Tokioが実行を管理し、`tokio::spawn` で別の非同期タスクを開始します。`async move` は必要な値の所有権をタスク側に移すクロージャです。

共有データの保護には `Mutex`（一度に一つの処理がアクセス）や `RwLock`（複数の読み取りまたは一つの書き込み）を使います。`Semaphore` は同時実行数の制限、`Notify` は待機中のタスクへの通知、`watch` は状態変化の通知に使います。`tokio::select!` は複数の非同期処理を同時に待ち、先に完了した分岐を処理します。

### よく出る記号

- `::` はモジュールや型の中の項目へのアクセス。例：`Session::new()`。
- `!` はマクロ呼び出し。例：`vec![]`、`format!()`、`tracing::info!()`。
- `#[derive(...)]` は型に実装を自動生成する指定。`Clone` は複製、`Debug` はデバッグ表示など。
- `|value| ...` はクロージャで、Pythonの `lambda` に近い無名関数。
- `-> Result<()>` は、成功時に意味のある値を返さない処理。`()` は空の値です。
- `self.0` は、`Handler(pub Arc<App>)` のように名前のないフィールドを持つ型の、0番目のフィールドです。

## 3. 起動からDiscord接続まで

`main.rs` の `main()` はTokioランタイムとJSON形式のログを初期化し、`runtime.block_on(entry())` で非同期処理を実行します。`entry()` は `.env` と引数、環境変数を読み込みます。

- `--healthcheck` はheartbeatファイルの時刻を調べて終了します。Discordには接続しません。
- `--check` は保存先、SQLite、Opusのエンコード、FFmpegを確認します。Discordへの実接続は確認しません。
- `import-dictionary`、`restore`、`migrate-legacy` は `data_tools.rs` の処理を実行して終了します。
- 通常起動では `run()` に進みます。

`run()` は保存先を準備し、同じデータディレクトリを使うRust Botの重複起動をファイルロックで防ぎます。その後 `BOT_TOKEN`、Songbird、`App`、Serenityの `Client` を準備します。Intentはサーバー、メッセージ、メッセージ本文、VC状態を対象にしています。メッセージ本文のキャッシュ件数は0です。

`client.start()` と終了シグナルを `tokio::select!` で待ち、終了時は `App::shutdown()` でワーカーとVCを片付けます。別タスクはGatewayの全シャードが接続中なら10秒ごとにheartbeatを更新します。

## 4. Discordイベントとコマンド

`events.rs` の `Handler` は `EventHandler` traitを実装しています。traitは「その型が提供する振る舞い」の定義で、discord.pyのイベントハンドラに近い役割です。

- `ready`: コマンドを登録し、保存されたVCへの再接続を定期的に試みるタスクを開始します。`COMMAND_GUILD_ID` があればそのサーバー、なければグローバルに登録します。
- `cache_ready` / `guild_create`: 対象サーバーのVC接続先の復元を試みます。
- `interaction_create`: スラッシュコマンドを `commands::handle` に渡します。
- `message`: Botの投稿、DM、対象外チャンネル、無効設定などを除外してから文章を整形し、キューへ追加します。
- `voice_state_update`: Bot自身の接続状態の変化を処理し、ユーザーの入室時には登録済みの入室SEをキューへ追加します。

`commands.rs` の `definitions()` がDiscordに登録するコマンドの名前・説明・引数を作ります。`respond()` は受付数の制限、応答、エラー表示を担当し、多くの処理は `execute()` の `match` に振り分けます。時間がかかるコマンドは先に応答を延期し、処理後に編集します。`朗読` と `読み上げ停止` は先にキュー追加・停止を行い、すぐ応答します。

主な操作はVCへの召喚・退出、読み上げオンオフ、対象チャンネル変更、停止、朗読、辞書再読み込み、SE登録です。具体的な引数はREADMEのコマンド表を参照してください。

## 5. 投稿が再生されるまで

1. `events::Handler::message` が対象の投稿を選びます。メンションの名前は主にSerenityのキャッシュから解決します。
2. `TextProcessor::sanitize` はURLを「URL省略」に置換します。`<` または `!` で始まる文章は除外し、100文字超または改行5個以上は省略文にします。本文が空で添付があれば「画像が添付されました」とします。
3. `App::enqueue_message` は設定を再確認し、`enqueue` がサーバーの `Session` の `VecDeque<Job>` に追加します。接続状態や待ち行列の上限も確認します。
4. サーバーごとの `App::worker` がFIFO順にジョブを取り出します。`Notify` を使うため、キューが空の間は待機します。
5. 文章の場合、`Synthesizer::render` はまず文中SEのトリガーで分割し、残った文章に辞書を順に適用します。各文章部分についてキャッシュを探し、なければTTSに問い合わせます。入室SEの場合は生成せず既存の音声を使います。
6. `audio::prepare` がSongbirdのトラックを停止状態で作成し、再生完了イベントを登録します。その後 `App::process` が再生し、完了を待って次のクリップへ進みます。

例として `こんにちは、拍手です` の「拍手」が文中SEに登録されている場合、概念的には「こんにちは、」の合成音声 → 拍手のSE → 「です」の合成音声の順になります。SE分割は辞書置換より先です。同じ位置に複数のトリガーがある場合はDBから読み出した優先度・順序が使われます。

`/朗読` は文章を直接キューに入れるため、通常投稿向けの `sanitize` は通りません。ただしコマンド側で1〜100文字を確認し、その後のSE分割・辞書・合成は同じです。

## 6. キュー、停止、再接続

`App` はサーバーIDをキーとした `sessions` を持ち、各 `Session` がキュー、接続状態、現在のトラック、ワーカーを持ちます。つまり、同じサーバー内の音声は順番に処理され、別サーバーはそれぞれのワーカーで処理できます。一方、音声生成の同時数は全サーバー共通の `Semaphore` で制限されます。

`Session::stop()` は待ち行列を空にし、再生中のトラックを停止します。また `generation` を増やして変更を通知します。ジョブが持つ世代と現在の世代を比較することで、停止前の作業が後から再生されるのを防ぎます。ワーカーは合成・再生処理と変更通知を `tokio::select!` で待ち、停止通知を受けると処理を中断します。

VC接続先はSQLiteに保存されます。`App::restore` は保存された接続先への再接続を試し、連続失敗時は再試行の頻度を抑えます。明示的な退出では接続先を消し、勝手に再接続しないよう `manual` を設定します。`connection_epoch` は古い接続から遅れて届いた切断イベントが、新しい接続の状態を誤って変更するのを防ぐ番号です。

## 7. 音声合成とキャッシュ

`synthesis.rs` は文章のハッシュをキーに `data/cache/rust-v2/` のMP3を探します。なければ文章をTTS向けに分割し、Google翻訳の非公式エンドポイントへHTTP POSTします。応答内のBase64音声をデコードし、連結してキャッシュに保存します。合成応答には容量上限があります。この外部サービスは仕様変更などで使えなくなる可能性があります。

`cache.rs` は期限、容量、最大ファイル数を管理します。`CachedAudio` を保持している間はファイルを使用中として保護し、値が破棄されると `Drop` 実装が使用数を減らします。これはRustの所有権と、スコープ終了時の後片付けを利用した例です。

通常はSongbirdとSymphoniaで音声を開きます。開けない登録SEには `audio::fallback` がFFmpegでWAVへ変換する経路を用意しています。生成済みTTSのMP3が開けない場合には、このFFmpeg経路を使わずエラーにします。

## 8. SQLiteと辞書

`Store` はSQLite接続を `Arc<Mutex<Connection>>` で共有します。SQLite操作は同期処理なので、`Store::run` は `tokio::task::spawn_blocking` で実行し、非同期ランタイムの通常のワーカーを長時間塞がないようにします。

| テーブル | 保存内容 |
| --- | --- |
| `guild_settings` | サーバー別の読み上げ状態、テキストチャンネル、VC |
| `read_text_se` | 文中SEの単語、音声パス、音量、設定、優先度 |
| `enter_se` | ユーザーIDに対応する入室SE |
| `tts_dictionary` | 単語、読み、優先度 |
| `tts_dictionary_meta` | 辞書移行などの管理情報 |

辞書とSEはサーバー共通、設定とキューはサーバー別です。辞書は `dictionary.rs` でDBからメモリに読み込み、再読み込みに成功した場合に更新します。条件を満たす初回起動時には `dictionary.csv` を一度取り込みます。CSVを後から編集しても自動反映されません。DB変更後は `/読み上げ辞書更新` を使います。辞書適用後の文章には長さの上限もあります。

## 9. 変更するときの読み進め方

- 投稿の読み方を変える：`events.rs` の `message` → `text.rs` の `sanitize`、`split_sounds`、`replace`。
- コマンドを追加する：`commands.rs` の `definitions` と `execute`、必要なら `App` や `Store`。Discordへの応答方法や引数の検証も確認します。
- VC接続・停止を調べる：`app.rs` の `connect`、`disconnect`、`restore`、`worker` と `session.rs`。
- 合成・再生を調べる：`synthesis.rs` の `render` / `gtts` → `audio.rs`。
- 設定や保存項目を変える：`config.rs` または `store.rs`。既存DBとの互換性にも注意します。

`regression.rs` には `#[test]` や `#[tokio::test]` を使ったテストがあります。`cargo test` で実行できますが、テストの存在だけでDiscordへの実接続や運用環境での動作が保証されるわけではありません。実環境での検証手順は [MIGRATION_TEST.md](MIGRATION_TEST.md) にあります。
