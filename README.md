# Discord読み上げBot（Rust版）

Python版の読み上げ専用Botを、Serenity・Songbird・Tokioへ移行した実装です。日本語gTTS、8つのスラッシュコマンド、サーバー別キュー、辞書、文中SE、ユーザー別入室SE、SQLite設定とVC接続先の復元を提供します。Rustの実行イメージにPythonは含みません。

**この変更ではビルド・テスト・Discord接続・性能測定を行っていません。導入前に [MIGRATION_TEST.md](MIGRATION_TEST.md) の手順を別環境で実施してください。** 機能対応・設計変更・互換性上の制約は [MIGRATION_NOTES.md](MIGRATION_NOTES.md) に記載しています。1GB環境での安定動作や削減率は未確認です。

## Dockerで起動

以下は別の検証・運用環境で実行するコマンドです。Linux amd64を主対象とし、arm64は対象CPUでのビルド・検証が必要です。コンパイルはメモリに余裕がある別ホストで行い、1GBインスタンスには実行イメージを転送する運用を推奨します。

```bash
cp .env.example .env
# .envのBOT_TOKENを設定
docker compose build
docker compose run --rm --no-deps tts-bot --check
docker compose up -d
docker compose logs -f --tail=100
```

Windows PowerShellで設定ファイルを用意する場合は `Copy-Item .env.example .env` を使います。Docker DesktopはLinuxコンテナへ設定してください。

既存のnamed volume `gekiatsu-tts_tts-data` はそのまま使用します。既存データがある場合は、先にPython版を停止してバックアップし、空データへの復元コマンドは実行しません。新しいvolumeへ復元する場合は **`--check`やBotの初回起動より先** に行います。

```bash
docker compose build
docker compose run --rm --no-deps --volume ./backup-data:/import:ro tts-bot restore
docker compose up -d
```

`restore`は空の保存先だけを受け付け、SQLite backup APIでWALの確定データも取り込みます。DB・`audio/`・`dictionary.csv`をコピーし、キャッシュや秘密情報はコピーしません。中断した復元先へ再実行する場合も自動上書きしません。

Discord Developer Portalで **Message Content Intent** を有効にしてください。招待scopeは`bot`と`applications.commands`、権限は「チャンネルを見る」「接続」「発言」です。DiscordへのHTTPS/WebSocket/UDPとGoogleへのHTTPS接続が必要です。読み上げたいテキストチャンネルで `/botをボイスチャンネルに召喚 vc_id:接続先VCのID` を実行します。IDを省略した場合は実行者が参加中のVCを使用します。

## コマンド

| コマンド | 動作・引数 |
|---|---|
| `/botをボイスチャンネルに召喚 vc_id:` | 指定IDの通常VCへ接続・移動し、実行チャンネルの自動読み上げを有効化。ID省略時は実行者のVC |
| `/読み上げチャンネル設定` | 実行したチャンネルを読み上げ対象として保存し、読み上げをオンにする。VC接続先は維持 |
| `/botをボイスチャットから追い出す` | 現在の音声・待機キューを停止し、接続先を消して退出 |
| `/読み上げ機能のオンオフ` | サーバー単位の切替。オンにしたチャンネルを対象にする |
| `/読み上げ停止` | 現在の音声とサーバー内の待機キューを停止 |
| `/朗読 text:` | 1〜100文字の文章をキューへ追加。自動読み上げオフ中も使用可能 |
| `/読み上げ辞書更新` | SQLiteから辞書を再読み込み |
| `/reload` | 指定した運用者が、全サーバーの読み上げ処理を新ビルドへ切り替える |
| `/se追加` | 必須：`音声ファイル`・`トリガー`。任意：`音量`（0.1）・`short`（1）・`優先度`（1） |

自動読み上げはBot・DM・別チャンネルを除外し、URLを「URL省略」へ置換します。`<`・`!`開始の文章を無視し、100文字超・改行5個以上は省略文へ置換します。添付のみの投稿は「画像が添付されました」と読みます。朗読コマンドはこの省略処理を通しません。

SE・辞書・入室SEのユーザー設定は全サーバー共通です。VC・読み上げチャンネル・オンオフ・キューはサーバー別です。`short=1`のみ文中再生、同じ出現位置では数値優先度とDBのrowid順を使います。入室SEは既存DBの`enter_se`を読み込みます。入室SE登録コマンドは現行Python版にもありません。

VCのIDはDiscordの「ユーザー設定 → 詳細設定 → 開発者モード」を有効にし、対象VCのメニューから「チャンネルIDをコピー」で取得します。`vc_id`はIDの桁落ちを避けるため文字列の引数です。同じサーバー内の通常VCだけを指定できます。ID指定時は実行者自身のVC参加は不要です。

読み上げ先だけを変える場合は、新しい対象チャンネル内で `/読み上げチャンネル設定` を実行します。別チャンネルへ変更すると現在の音声と待機を停止します。同じ対象への再設定では停止せず、読み上げをオンにします。VC未接続でも対象の保存はできますが、実際の読み上げにはVC接続が必要です。召喚コマンドも実行チャンネルを対象にするため、再召喚時は実行場所に注意してください。

起動時の自動参加先は `DATA_DIR/speech.sqlite3` の `guild_settings.voice_channel_id`、読み上げ対象は同じテーブルの `read_channel_id` に保存されます。VC接続先がNULLなら起動時には参加しません。召喚成功時に接続先を保存し、通常の再起動ではそのVCへ再接続します。退出コマンドは接続先をNULLにします。

## 辞書

辞書は `data/speech.sqlite3` の `tts_dictionary` テーブルで管理します。小さい優先度から順に文字列置換し、同順位は `id` 順です。Botの初回起動時、既存DBの辞書が空で `data/dictionary.csv` が存在すれば、一度だけCSVから取り込みます。CSV自体は変更・削除しません。以後CSVを編集しても自動反映されません。

Botを停止し、SQLiteで追加・変更できます。変更後にBotを起動すると反映され、起動中にDBを変更した場合はDiscordの `/読み上げ辞書更新` で再読み込みします。

```sql
INSERT INTO tts_dictionary(word, reading, priority) VALUES ('Discord', 'ディスコード', 1);
SELECT id, word, reading, priority FROM tts_dictionary ORDER BY priority, id;
```

CSVを明示的に取り込む場合はBot停止後に実行します。列は `word,reading,priority` で、従来と同じヘッダー別名・優先度の省略に対応します。既存辞書があると上書きを拒否します。意図的に全置換する場合だけ `--replace` を付けてください。

```bash
./tts-bot import-dictionary --file ./dictionary.csv
# 既存辞書を全置換する場合
./tts-bot import-dictionary --file ./dictionary.csv --replace
```

Google Sheets連携は廃止しました。シートのデータは自動移行されません。使用していたシートをUTF-8のCSVとして保存し、上記コマンドで取り込んでください。Google関連の旧環境変数は辞書の取得に使用しません。

Docker Composeでの取込例です。ホストの `dictionary.csv` はコンテナのUID 10001が読めるようにします。

```bash
docker compose stop tts-bot
docker compose run --rm --no-deps --volume "$(pwd)/dictionary.csv:/import/dictionary.csv:ro" tts-bot import-dictionary --file /import/dictionary.csv
docker compose up -d
```

既存辞書を置き換える場合は、取込コマンドの末尾に `--replace` を追加します。旧Sheets利用時に古いローカルCSVが残っていた場合、初回起動時にそのCSVが取り込まれることがあります。内容を確認したうえで、シートから書き出したCSVを明示的に取り込んでください。初回CSVが不正・読取不可・容量超過の場合、移行を中断してBotの起動を停止します。

再読み込みに失敗した場合は、動作中の直前の辞書を維持します。SQLiteの更新時はDBをバックアップし、トランザクションを使ってください。

## 読み上げ処理のホットリロード

1. 初回は、この機能を含む本体に入れ替え、起動時の環境変数または `.env` に `RELOAD_USER_ID=123456789012345678` のように運用者自身の Discord ユーザー ID を設定して起動します。未設定・不正値の場合は全員の実行を拒否します。
2. 更新時は、同じ OS・CPU と互換性のある新しいビルドを用意します。稼働中の **実行ファイルと同じディレクトリ** に Linux では `tts-bot.next`（実行権限が必要）、Windows では `tts-bot.next.exe` として置きます。別名で転送してからリネームし、転送途中のファイルを使わないでください。通常の配布パッケージで DB や設定を上書きする必要はありません。
3. Discord サーバー内で `/reload` を実行します。新しい合成用プロセスで試験用の文字列を処理できた場合に切り替わり、応答にビルドの SHA-256 の先頭 12 桁が表示されます。ファイルがない場合や試験に失敗した場合は現在の処理を継続します。旧ビルドを同じ候補名で置き直して再実行することもできます。

更新ファイルは Bot と同じ OS 権限で実行されます。配置先は運用者と Bot だけが書き込めるようにし、信頼できるビルドだけを置いてください。Bot は同じディレクトリに世代ごとの一時コピーを作成するため、書き込み権限と空き容量が必要です。読み取り専用のコンテナでは書き込み・実行可能な専用ディレクトリに本体を配置してください。

切り替えの対象は SE 分割、辞書置換、gTTS 前処理・音声取得です。再生中の音声と合成に入ったジョブはそのまま完了し、待ち行列の次の合成から新しい処理を使用します。合成用の子プロセスは並列数に応じて増え、辞書を各プロセスに保持します。子の処理に失敗したジョブは再生前に常駐側の内蔵処理で再試行します。

Discord 接続、投稿の整形、コマンド、キュー、再生、設定、プロセス間通信仕様の変更は本体の再起動が必要です。切り替えは今回の稼働中のみ有効です。次回起動時にも変更を使うには、停止時に検証済みのビルドを通常の本体へ反映してください。起動時に候補ファイルを自動実行することはありません。

## 環境変数

| 変数 | 初期値・用途 |
|---|---|
| `BOT_TOKEN` | 必須。ソースへ書き込まない |
| `COMMAND_GUILD_ID` | 空ならグローバル登録。開発サーバーへ即時登録するときだけ指定 |
| `RELOAD_USER_ID` | `/reload` を許可する Discord ユーザー ID 1件。未設定時は無効 |
| `DATA_DIR` | `./data`。Dockerでは`/app/data`へ上書き |
| `QUEUE_LIMIT` | 32。サーバー別の待機件数、再生中1件は別枠 |
| `MAX_VOICE_SESSIONS` | 8。同時VC接続・接続試行の上限。1GBで8接続を保証する値ではない |
| `SYNTHESIS_CONCURRENCY` | 2。全サーバー合計の同時音声生成数 |
| `CACHE_MAX_BYTES` | 134217728（128MiB）。生成MP3のディスク容量上限 |
| `CACHE_MAX_AGE_SECS` | 86400。期限切れキャッシュを次回アクセス時に削除 |
| `HTTP_RESPONSE_MAX_BYTES` | 4194304（4MiB）。TTS応答・1クリップのMP3上限 |
| `DICTIONARY_MAX_BYTES` | 8388608（8MiB）。CSV取込とSQLite辞書の読み込み容量の上限 |
| `MAX_RENDER_CHARS` | 10000。辞書による展開後の文字数上限 |
| `FFMPEG_EXECUTABLE` | `ffmpeg`。ネイティブデコード不能なSEのみの互換変換 |
| `RUST_LOG` | `warn,tts_bot=info`。通常は本文・トークンをログに含めない |

Composeは768MiBメモリ上限、128MiB予約、非root UID/GID 10001、読み取り専用rootfs、永続volume、ログローテーション、`unless-stopped`を設定しています。768MiBは調整用の初期設定であり実測に基づく必要量ではありません。ファイルキャッシュもコンテナのメモリ制限へ算入されます。

## 音声処理と保存

gTTSと同じGoogle Translateの非公式な日本語TTSへRustからHTTP要求します。有料のCloud TTS APIやPythonプロセスは使いません。このサービスは仕様・可用性・レート制限を保証せず、上流の変更で動かなくなる可能性があります。[gTTS公式説明](https://github.com/pndurette/gTTS)を参照してください。

通常のMP3はSongbird／Symphoniaでファイルから読み、音量調整・リサンプリング・Opus送信を行います。AAC/FLAC/M4A/MP3/OGG/OPUS/WAVの登録を受け付けます。Symphoniaが開けないSEはFFmpegでWAVへ変換します。互換変換は1ファイル64MiB未満・120秒以内です。未対応プロファイルや壊れた音声を含むすべてのファイルの互換性は未確認です。

生成MP3は `data/cache/rust-v2/` に最大1024ファイルまで保存し、容量・保存期間で掃除します。使用中の音声は削除せず、満杯ならその合成を失敗としてログに記録します。変換中の一時音声は別枠で最大64MiB×同時VC数、生成中は最大4MiB×同時生成数が追加で必要です。SEの永続保存容量はこの制限に含まれません。

## 停止・更新・バックアップ

```bash
docker compose ps
docker compose logs --tail=100
docker compose stop
docker compose cp tts-bot:/app/data ./backup-data
docker compose up -d --build
```

`down -v`は保存データを消すため通常運用では使用しません。`.env`とGoogle認証JSONは別に保管します。heartbeatはDiscord Gateway接続中に更新します。`unhealthy`だけではDockerは自動再起動しないため、ログとネットワークを調査してください。

旧統合Botの `data/bot.sqlite3` を移行する場合は、Rustバイナリの `migrate-legacy --source /path/to/old-bot --destination ./exported-data` を使用できます。既存の読み上げ専用 `speech.sqlite3` は変換不要です。詳細とPython版への切り戻しは [MIGRATION_TEST.md](MIGRATION_TEST.md) を参照してください。

## 開発・検証

### WSLでARM64向けにビルド

Windowsから、WSLでのビルドから配布フォルダの作成までまとめて実行できます。Debian 10の実行先には、[ビルド用Debian 10 WSLの準備手順](MIGRATION_TEST.md#debian-10互換のwslビルド環境)で作成したディストリビューションを指定します。Ubuntu 24.04ではglibc 2.39を要求する実行ファイルになるため、Debian 10では起動できません。通常パッケージにはDB・設定等を含むため、実行前にBotを停止してください。

```powershell
.\build-and-package-arm64.bat -Distribution Debian10-TTS

# WSLディストリビューション名と並列数を指定
.\build-and-package-arm64.bat -Distribution Debian10-TTS -Jobs 4

# LTOを無効にしてコンパイル時間を優先
.\build-and-package-arm64.bat -Distribution Debian10-TTS -FastBuild

# 実行ファイルの更新用（DB、設定、音声は含めない）
.\build-and-package-arm64.bat -Distribution Debian10-TTS -UpdateOnly
```

このバッチは毎回Windows側にソースのスナップショットを作成し、WindowsドライブがWSLから参照可能なことを前提にWSLのLinuxファイルシステムでビルドします。WSL側はソース内容が同じ場合に同一パスを再利用し、Cargoターゲットとダウンロード済み依存も `~/.cache/tts-bot-arm64/target` 等で再利用します。ソースや設定変更時には必要な再コンパイルが発生します。配布先は実行結果の `Output:` に表示します。ビルド後、ELFが要求するglibcが既定の2.28を超える場合はパッケージ作成を中止します（対象OSが異なれば `-MaxGlibc 2.39` のように指定可能）。これは実行先での全ライブラリ互換性を保証しません。実行時にAPT設定の変更や依存パッケージのインストールは行いません。

並列数の初期値は自動です。WSLから見えるCPU数と使用可能メモリを基に、1ジョブあたり約2GiBを目安として最大16に制限し、決定した値を表示します。これは目安であり、メモリ上限を保証しません。`-Jobs` を指定すれば手動で変更できます。`-FastBuild` は最適化レベルを保ったままLTOを無効化し、コード生成単位を増やします。ビルド速度が上がる可能性がありますが、実行時性能やファイルサイズは変わる可能性があり、実測はしていません。通常ビルドと高速ビルドの切り替え後は再コンパイルが発生します。Rustのバージョンや依存関係が変わった場合も再ビルドされます。

ビルドのみをWSLで行う場合：

Windows PowerShellで `.\prepare-wsl-arm64.bat` を実行すると、`wsl-arm64-builds` の下にソースとビルドスクリプトをまとめた新しいフォルダを作成します。既存のビルドフォルダは変更しません。表示されたフォルダへWSLで移動し、次を実行します。

```sh
sh ./build-arm64.sh
```

初回のAPT依存関係や以前のARM64 404の対処、配布ファイルの作成方法は、ビルドフォルダ内のREADMEを参照してください。準備バッチはビルド、Botの起動、データのコピーを行いません。

### 配布用パッケージ

Linux版をビルドした後、Windows PowerShellで `./package-linux.bat` を実行すると、実行に必要なファイルを `dist/tts-bot-linux-amd64-full-日時-識別子/` へまとめます。再ビルドは行わず、`target/x86_64-unknown-linux-gnu/release/tts-bot` を使います。

通常パッケージはBotを停止してから作成します。`.env`・DB・旧CSV・SEを含み、DBはWindows標準のSQLiteライブラリでスナップショットを作成します。Google認証ファイルは明示指定した場合のみ含みます。WSLへの`sqlite3`の追加インストールは不要です。`deps`・ビルドキャッシュ・生成音声・heartbeat等は含みません。既存の出力や元データを上書き・削除せず、毎回新しいフォルダを作ります。

```powershell
# 初回配置用：Botを停止して実行
.\package-linux.bat

# 更新用：実行ファイルと起動スクリプト等だけ。設定・データ・認証は含めない
.\package-linux.bat -UpdateOnly

# 別のデータ保存先を使う場合
.\package-linux.bat -DataDirectory "D:\tts-data"

# ARM64版をビルド済みの場合
.\package-linux.bat -Target aarch64-unknown-linux-gnu
```

通常パッケージでは `DATA_DIR=./data`、`GOOGLE_SERVICE_ACCOUNT_FILE=./secrets/service_account.json`、`FFMPEG_EXECUTABLE=ffmpeg` に揃え、その他の`.env`設定を保持します。複雑なdotenv変数展開やLinuxの絶対パスをコピー元に使う場合は、`-DataDirectory`・`-ServiceAccountFile`でWindowsから読めるパスを明示してください。配布先は任意の `-OutputRoot` で変更できます。実行先の手順は同梱の [README_LINUX.md](tools/package/README_LINUX.md) を参照してください。

Linuxでの起動には、プロジェクト直下の [start.sh](start.sh) を使います。このファイルはパッケージにもコピーされます。配布先では、そのフォルダ内で `chmod +x tts-bot` を実行してから `sh ./start.sh` で起動します。プロジェクト直下で使う場合は、同じCPU向けの `target/<target>/release/tts-bot`、または `target/release/tts-bot` を探して起動します。

完成したファイルは `dist` の直下ではなく、実行結果の `Output:` に表示される新しいサブフォルダ内にあります。出力に`INCOMPLETE`が残る場合はパッケージ作成が途中で止まっています。バッチのエラーを解消して実行し直し、新しい出力を使用してください。必須ファイル等のチェックは出力作成前に行います。失敗時はエラーを確認できるよう、対話的なウィンドウを閉じる前に入力を待ちます。

推奨ツールチェーンは `rust-toolchain.toml` のRust 1.99.0です。実行時はPython・uv・PyNaCl・libsodiumを必要としません。ビルド用依存、Cargo.lock生成、テスト、CPU/RSS/cgroup計測、移行判定は [MIGRATION_TEST.md](MIGRATION_TEST.md) にまとめています。

この作業ツリーはRust版専用です。Python実装・依存管理・専用テスト・旧Docker設定は削除しています。旧版との比較やロールバックには、Git履歴の `ba31b3b` を別の場所へチェックアウトするか、保管済みの旧イメージを使用してください。手順は [MIGRATION_TEST.md](MIGRATION_TEST.md) に記載しています。
