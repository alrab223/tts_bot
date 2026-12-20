# Rust移行の実装記録

作業日：2026年10月30日。移植元はGit履歴 `ba31b3b` のPython実装です。GitHubの参照先とローカルremoteは一致しましたが、Web経由で対象リポジトリの内容を取得できなかったため、リモート最新との差分までは確認していません。移植後のユーザー指示により、Python実装・依存管理・専用テスト・旧Docker設定はこの作業ツリーから削除しています。以下の旧ファイル名は、移植元の履歴を示すものです。

**Rustコード・設定の作成と静的な読み合わせのみ実施しました。依存解決、コンパイル、自動テスト、Dockerビルド、Discord接続、gTTS／Google APIへの実リクエスト、性能測定は実施していません。** 「実装済み」はコードが存在する意味であり、動作確認済みではありません。導入判定は `MIGRATION_TEST.md` に従って別環境で行ってください。

静的確認として、既存ツールチェーンのrustfmtを直接使用した整形と`git diff --check`は終了コード0でした。これはRustの型検査・依存APIのコンパイル確認を意味しません。Python版の再現には削除前のGit履歴または保存イメージを使用します。

## 調査範囲

`main.py`、`ttsbot/config.py`、`store.py`、`synthesis.py`、`cogs/speech.py`、`doctor.py`、`healthcheck.py`、`scripts/migrate_legacy.py`、`scripts/restore_data.py`、`tests/test_speech.py`、README、Docker／Compose、環境変数例、pyproject／uv.lock、書式設定、旧ホストのapt記録を確認しました。

現行Botは旧統合Botから読み上げだけを独立させたものです。リマインダー、画像編集、通知、別の音声合成エンジン、Discordサウンドボード操作は実装されていません。これらを今回削除したわけではなく、Rustへの移行対象にも追加していません。旧統合Botの全機能を実装したという意味ではありません。

## 機能対応表

| 現行Python側の処理 | Rust側 | 実装内容・検証上の注意 |
|---|---|---|
| `Speech.connect` | `commands.rs` / `App::connect` | `/botをボイスチャンネルに召喚`。任意の文字列引数`vc_id`を追加し、同一サーバーの通常VCをIDで指定可能。省略時は従来どおり実行者のVC。同じVCでもキュー停止、実行テキストチャンネルを登録、自動読上げオン |
| Rust版で追加 | `commands.rs` / `App::set_read_channel` | `/読み上げチャンネル設定`。実行場所を対象として保存しオンにする。VC接続先は維持。対象が変わる場合のみ再生・待機を停止 |
| `Speech.disconnect` | `App::disconnect` | `/botをボイスチャットから追い出す`。停止・待機破棄・接続先NULL。意図的退出では再接続しない |
| `toggle_reading` | `commands.rs` | `/読み上げ機能のオンオフ`。サーバーごとの切替、オン時の実行チャンネルを対象、オフ時は停止。公開応答を維持 |
| `stop_reading` | `Session::stop` | `/読み上げ停止`。サーバーごとの世代番号を更新、生成中の古い音声も再生しない |
| `read` | `commands.rs` | `/朗読 text:`。空白のみ拒否、Unicodeの1〜100文字。通常投稿用sanitizeは適用しない。自動読上げオフ中も使用可能 |
| `reload_dictionary` | `Dictionary::load` | `/読み上げ辞書更新`。成功後のみ辞書を一括交換。失敗時は前の辞書を保持 |
| `add_sound` | `commands.rs` | `/se追加 音声ファイル: トリガー: 音量: short: 優先度:`。初期値0.1/1/1、音量0〜1、short=0/1、20MiB以下。UUID名へ保存し失敗時は新規ファイルだけ削除 |
| Cogのguild_only | コマンド定義・応答 | DM不可、未設定／VC未接続／キュー満杯は応答。TOGGLE以外はephemeral |
| `on_message` | `events.rs` | Bot、DM、対象外チャンネル、自動読上げオフを除外 |
| `message.clean_content` | `TextProcessor::clean_content` | ユーザー・ロール・チャンネル名へ置換、everyone/hereを無害化。未キャッシュのニックネームについては下記の差異あり |
| `sanitize` | `text.rs` | URL置換後に先頭`<`/`!`除外、改行5個以上・100文字超の省略、添付のみの案内。前後空白除去の順序も維持 |
| `normalize_dictionary` | `text::normalize` | UTF-8/BOM CSV、ヘッダー別名、空単語・不正優先度スキップ、優先度省略時1、数値昇順・同順位安定ソート |
| `replace_words` | `text::replace` | 辞書を順に文字列置換。後続ルールは置換結果へも適用 |
| `split_sounds` | `text::split_sounds` | 辞書置換より先にSEを分離。最初の出現位置、priority、rowidで選択し、本文→SE→本文の順序を保持。short=0は保存のみ |
| `gTTS(lang='ja', timeout=(3,15))` | `Synthesizer::gtts` | 同じTranslate RPC、日本語・通常速度・comドメイン。接続3秒、読み取り15秒、全要求20秒上限。再試行による順序逆転は行わない |
| gTTS内部の前処理 | `TextProcessor::gtts_tokens` | tone marks、行末ハイフン、既知略語、Esq.置換、句読点分割、100 code point分割を移植。英数・Unicode境界は比較試験が必要 |
| FFmpegPCMAudio | `audio.rs` / Songbird | ファイル入力、逐次デコード、音量・リサンプリング・Opus送信。通常MP3にFFmpegを起動しない |
| `Clip.volume` | `Track::volume` | TTSは0.5、SEはDB値、入室SEはユーザー値。0音量を維持 |
| 対応SE拡張子 | Symphonia + FFmpeg互換経路 | AAC/FLAC/M4A/MP3/OGG/OPUS/WAV。拡張子は受理するが、内部コーデックまでの完全互換は未確認 |
| `enqueue` / `_worker` | `Session` / `App::worker` | サーバー別上限付きFIFO。1ワーカーが合成とクリップ再生完了を順に待つ。別サーバーの再生は独立 |
| 生成中の停止 | watch世代通知 | 停止操作で生成のFutureをキャンセルし、古い世代の再生を拒否 |
| `_worker`の例外継続 | `App::worker` | 失敗したジョブをログへ記録して次へ進む。本文やエラーの生データをログへ流さない |
| ユーザー入室SE | `voice_state_update` | 他Bot除外、接続VCへの新規入室・移動で`enter_se`を照会し同じキューへ追加。ミュート変更のみではSEを再生しない |
| 入室SE登録UI | 追加なし | 現行Pythonにも存在しない。既存DBのユーザーID・se・volumeを使用 |
| `Store.settings` | `Store` + メモリ上の設定 | 初期read_enabled=1、未設定チャンネルはNULL。更新をDB確定後に反映 |
| `Store.sounds` | `Store::sounds` | priority ASC,rowid ASC。全サーバー共通SEテーブル |
| 再起動後のVC復元 | cache_ready / guild_create / 定期復旧 | 保存済み通常VCへ接続。待機メッセージそのものはPythonと同様に永続化しない |
| `restore`と接続ロック | サーバー別control mutex | 接続競合防止、20秒上限。3失敗以降は前回試行から60秒待機 |
| 自分のVoiceState更新 | `events.rs` | 管理者によるVC移動を接続先へ保存。切断後の復旧。明示的退出・終了中は抑制 |
| `SpeechBot.close` | `App::shutdown` | SIGTERM/SIGINT、停止通知、生成中断、ワーカー回収、VC退出、heartbeat削除。再起動用の接続先は残す |
| `.env`読込・コマンド登録 | `main.rs` | BOT_TOKEN、COMMAND_GUILD_ID、DATA_DIR、QUEUE_LIMIT等を維持。Sheets設定は使用しない |
| `doctor --check` | `tts-bot --check` | ログインせず保存先・SQLite・Opusエンコード・FFmpeg実行を検査。RustにはPyNaCl等のPythonパッケージ検査は不要 |
| heartbeat | `main.rs --healthcheck` | 全Gateway shard接続中に10秒周期で更新、60秒を期限。Bot Token不要の独立検査 |
| ログ | tracing JSON | イベント名・guild・内部job ID・キュー深さ・受付から開始までの遅延。本文／トークン／秘密鍵は出力しない |
| `migrate_legacy.py` | `migrate-legacy`サブコマンド | 元DB読取専用、音声SHA256名、重複先頭、有効な音量0、merge/guild-id/keep-channels、不足音声レポート |
| `restore_data.py` | `restore`サブコマンド | 空保存先のみ、SQLite backup API、辞書・audio複製、キャッシュ除外 |
| Docker運用 | Dockerfile / Compose | 同じサービス名・project名・named volume、UID10001、ログ回転、read_only、restart、healthcheck |

## ディレクトリ

```text
Cargo.toml / rust-toolchain.toml
src/
  main.rs          CLI、ランタイム、signals、heartbeat
  config.rs        環境設定・保存先の初期化
  commands.rs      9コマンドの定義・応答・SE登録
  reload.rs        /reload の権限確認、合成処理の世代管理と子プロセス通信
  events.rs        Discordイベント・VC状態・メンション
  app.rs           設定・接続・サーバー別ワーカーの統合
  session.rs       有限FIFO、世代、接続ロック、ドライバー通知
  store.rs         既存SQLiteスキーマの読み書き
  dictionary.rs    SQLite辞書読込・旧CSVからの移行
  text.rs          sanitize、辞書置換、SE分離、gTTS分割
  synthesis.rs     Translate RPCとMP3生成
  cache.rs         ディスク容量・期限・使用中ファイル保護
  audio.rs         Songbird再生とSEのFFmpeg互換変換
  http.rs          HTTPタイムアウト・容量制限・添付ストリーム保存
  data_tools.rs    旧統合Bot移行・空volume復元
  regression.rs    別環境で実行する回帰テスト
Dockerfile / compose.yaml
data/              既存配置（Git対象外）
  speech.sqlite3 / dictionary.csv / audio/
  cache/rust-v2/    Rust専用生成物
```

## 主要クレート

| クレート | 指定・理由 |
|---|---|
| Serenity | 0.12.5固定。Discord REST・Gateway・コマンド・キャッシュ。Songbird 0.6.1のSerenity依存は0.12系 |
| Songbird | 0.6.1固定。DAVEを含む現行音声接続、暗号化、Opus、音量・リサンプリング。receive機能を有効化せず他人の音声をデコードしない |
| Symphonia | 0.5.5固定・all機能。MP3と広いSE形式をファイルからデコード。Songbirdの0.5系依存と統合 |
| Tokio | 1系。非同期HTTP・VC・bounded worker、signal。ランタイム2スレッド、blocking上限4 |
| reqwest | 0.12系・rustls。SongbirdとHTTP世代を揃え、OpenSSLへの直接依存を避ける |
| rusqlite | 0.32系・bundled/backup。既存SQL・SQLite backup APIを直接扱い、ORMやDB接続プールを追加しない |
| serde / serde_json | JSON、Google応答、gTTSのネストしたRPC、レポート |
| jsonwebtoken | 既存依存として残存。Sheets連携のコードでは使用しない |
| opus2 | 0.4系。Songbirdと同じOpus経路。オフライン診断にも使用 |
| tracing | JSON構造化ログ、イベントと遅延の計測 |
| csv / regex / fancy-regex | CSVの可変列とBOM、URL・メンション置換、gTTSの後読み正規表現 |
| tempfile / sha2 / fs2 | 一時音声の所有期間、内容ハッシュ、同一DATA_DIRのRust二重起動防止 |

Serenity/Songbird/Symphoniaの版と公開APIは公式ソースで照合しました。その他を含む推移依存の解決は未実施です。**Cargo.lockは未生成**です。別環境で生成・検査・コミットし、その後は`--locked`で固定してください。Dockerfileもlockがあれば固定ビルドを選びます。Rustの推奨値は1.99.0ですが、全推移依存を含むMSRV・ネイティブリンク・各アーキテクチャの成立はビルド試験が必要です。

## 意図的に変更した設計

1. Pythonのワーカー＋FFmpeg PCMプロセスを、サーバー別Rustワーカー＋Songbirdファイル入力に置換しました。メッセージを先行合成して並び替える処理はありません。受付を直列化し、合成失敗はそのジョブを終えて次へ進みます。
2. 生成音声は容量制限付きディスクキャッシュへ保存します。TTSの声が上流で変わったときは、期限まで以前の音声を再利用する場合があります。使用中の音声をpinして削除から保護します。キャッシュ削除は新たなアクセス時に行います。クラッシュ残留の専用一時ファイルも次回起動で片付けます。
3. 読上げ本文は100文字を維持しますが、辞書展開・HTTP応答・キャッシュ・接続数にも資源上限を追加しました。上限超過はログ／コマンド応答に残します。待機上限超過時に通常投稿を受け付けない挙動はPythonにもあります。無制限受信と無損失保証を同時には提供しません。
4. 音声ネットワークの瞬断中は、現在の音声は重複再生しません。未処理の待機項目は再接続まで保留します。Pythonのように切断中のキューを順次捨てる処理から変更しています。明示的停止／退出では両版とも待機を破棄します。
5. 元の接続失敗回数・60秒抑制を保ち、15秒周期の復旧確認も追加しました。VoiceStateイベントが来ないドライバー断でも復旧を試みます。
6. DBは既存の3テーブル・列を保持し、辞書用の `tts_dictionary` と初回CSV移行記録用の `tts_dictionary_meta` を追加します。既存CSVは初回に限り、辞書が空ならトランザクションで取り込みます。元CSVは残します。Sheetsからの自動移行はなく、CSV書き出し後に `import-dictionary` で取り込みます。
7. PythonのFFmpeg検査・PyNaCl検査を、RustのSQLite・Opus・FFmpeg診断へ置換しました。`--check`はDiscord接続や実音声の全形式検査までは行いません。
8. 通常のログはJSONに変更し、例外の文字列は認証情報・URL等が混じる可能性があるため出力しません。失敗した処理はevent名とguild/job IDで追跡します。
9. ユーザーの追加要望により、召喚へ任意のVC ID引数と、読み上げチャンネルの設定コマンドを追加しました。IDは文字列で受け取り、正のu64・同じサーバー・通常VCを検査します。読み上げ先変更と通常投稿の受付は設定ロックで保護し、変更前のチャンネルから遅れて届いた受付を再確認します。設定は既存DB列へ保存し、スキーマは変更しません。

## 互換性の制約・残存リスク

- **ビルドと実接続は未検証**です。特にDAVE handshake、Songbirdの音声処理、Opus静的／動的リンク、Tokio FutureのSend条件は別環境で必ず検証してください。
- gTTSは公式Cloud TTSではなく、Google Translateの非公開RPCです。無償利用を前提にしていますが、サービス保証・無制限利用保証はありません。上流変更、403/429、地域・IP制限、音色変更で互換性が失われます。TLS証明書検証はRustで有効にしています（Python gTTS内部のverify=Falseは移植しません）。
- gTTSの100文字分割・英語略語・句読点を移植しましたが、Python正規表現とRustのUnicode判定・大文字小文字の特殊ケースやHTTP wire形式の完全一致は未確認です。日本語、絵文字、全角記号、時刻、略語、辞書で100文字を超える文章を比較してください。
- メンションはキャッシュにあるニックネームを使用し、ない場合はメッセージのユーザー表示名／ユーザー名を使います。未キャッシュのサーバー固有ニックネームはPythonのclean_contentと異なる場合があります。全メンバー取得のprivileged intentや投稿ごとのHTTP取得は追加していません。
- SEの拡張子とvolume/short/priorityを維持していますが、Symphoniaが初期化できない場合だけFFmpeg互換変換へ進みます。途中の破損によるデコードエラーでは、部分音声の重複を避けるため自動変換し直しません。必要なら事前に標準PCM WAV／MP3へ変換して再登録します。
- FFmpeg互換変換は1ファイル64MiB未満・120秒以内です。上限を超える長尺・高圧縮SEはPythonと同じようには再生できません。通常のネイティブデコードにこの変換上限はありません。長尺SEは対応コーデックへ事前変換してください。
- `/se追加`は旧版と同様、同じトリガーを置換しても旧ファイルを自動削除しません。入室SEから共有参照される可能性があるためです。永続SE総容量は運用で監視してください。
- キュー上限は待機中のみです。上限内で受け付けた順序を維持します。Gatewayイベントのコールバック配送順はSerenity側のスケジューリングにも依存します。厳密な投稿時刻順・Discord snowflake順を再構成する処理はなく、高負荷時の実順序は受入試験の必須項目です。
- 通常投稿の満杯拒否はログへ出し、朗読には拒否応答します。操作同時実行数は16です。大量のVoiceStateイベントで操作枠が埋まると、入室SE処理を`voice_event_busy`としてスキップする場合があります。これは新しい保護条件なので、高負荷の入退室も検証してください。
- 現時点のセッション管理は、一度処理したサーバーの小さな状態／待機ワーカーを終了まで保持します。実音声接続数は制限しますが、参加サーバー数やSerenityのサーバー・ロール・VC状態キャッシュに対して全体メモリの絶対上限を保証しません。
- Sheetsとの同期は廃止しました。以前シートを使用していた場合はシートをCSVへ書き出し、SQLiteへ明示的に取り込む必要があります。残っていたCSVが古い可能性にも注意してください。
- 元DBの既知スキーマは維持しますが、手作業で異なるスキーマや制約へ変更したDBは対象外です。二重起動禁止はRust間のadvisory lockです。Pythonはこのlockを見ないため同時起動しないでください。
- ネイティブ実行の相対パスと`.env`探索は実行時カレントディレクトリを基準にします。リポジトリ直下から起動するかDATA_DIRを絶対パスで指定してください。DockerではWORKDIR=/appを維持します。
- 待機メッセージや再生位置の永続化、入室SE登録UI、Discordサウンドボード操作は現行Pythonにないため追加していません。既存の読み上げ機能を意図的に未実装にした箇所はありませんが、上記の互換差異が残ります。

## 性能面で期待できる点

Pythonインタープリターと関連オブジェクト、通常TTSごとのFFmpeg起動を実行経路から除きました。音声全体をPCMへメモリ展開せず、ファイル入力と逐次デコードを使います。生成並列数・キュー・応答サイズを制限し、メッセージ履歴のキャッシュを無効化しました。ディスク上のTTS再利用はGoogleへの要求を減らす可能性があります。

これらは設計上の見込みです。Rustls/DAVE、Symphonia、Opus、ディスクページキャッシュ、参加サーバー情報もメモリとCPUを使います。キャッシュのメタデータ走査、音声再エンコード、非対応SEのFFmpeg変換には負荷が残ります。削減率・最大同時VC数・1GBでの安定性は実測していません。

## 一次資料

- [Songbird 0.6.1の依存・機能定義](https://github.com/serenity-rs/songbird/blob/v0.6.1/Cargo.toml)と[リリースのDAVE対応説明](https://github.com/serenity-rs/songbird/releases)
- [Serenity 0.12.5](https://docs.rs/serenity/0.12.5/serenity/)、[Songbirdのトラック制御](https://docs.rs/songbird/0.6.1/songbird/tracks/struct.TrackHandle.html)
- [Symphonia 0.5.5のコンテナ・コーデック対応](https://docs.rs/symphonia/0.5.5/symphonia/)
- [gTTS 2.5.4のRPC実装](https://github.com/pndurette/gTTS/blob/v2.5.4/gtts/tts.py)、[前処理](https://gtts.readthedocs.io/en/latest/_modules/gtts/tokenizer/pre_processors.html)、[分割](https://gtts.readthedocs.io/en/latest/_modules/gtts/tokenizer/tokenizer_cases.html)
- [GoogleサービスアカウントOAuth](https://developers.google.com/identity/protocols/oauth2/service-account)、[Sheets values.get](https://developers.google.com/workspace/sheets/api/reference/rest/v4/spreadsheets.values/get)、[Drive files.list](https://developers.google.com/workspace/drive/api/reference/rest/v3/files/list)
- [Rustリリース一覧](https://blog.rust-lang.org/releases/)

gTTSの前処理を参考にした実装の帰属は `THIRD_PARTY_NOTICES.md` に記載しています。
