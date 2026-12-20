# 別環境での移行検証手順

**この作業環境では以下のコマンドを実行していません。** ビルド成功、テスト成功、DAVE接続、メモリ削減、1GBでの安定運用は未確認です。この文書は別の検証用Linuxホストで使う手順です。例はBash、Debian Bookworm、Docker Engine＋Compose v2、cgroup v2を想定します。実データは最初に複製し、専用Bot／サーバーで検証してください。同じBot TokenのPython版とRust版を同時に起動しません。

## 1. 検証環境の記録

1GBインスタンス上でコンパイルする必要はありません。まずメモリに余裕のあるamd64 Linuxホストでビルドし、実行イメージをOCIへ移します。arm64は別途ネイティブビルドまたはBuildxで作成し、対象CPUで実接続を確認します。

```bash
mkdir -p measurements
uname -a > measurements/uname.txt
lscpu > measurements/lscpu.txt
free -h > measurements/memory.txt
docker version > measurements/docker-version.txt
docker compose version > measurements/compose-version.txt
git rev-parse HEAD > measurements/revision.txt
```

Rustは`rust-toolchain.toml`に合わせ1.99.0を推奨します。ビルドにはC/C++ツールチェーン、pkg-config、CMake、Opus開発ファイルが必要です。SQLiteはbundledでビルドします。実行時はOpusと、SE互換変換用FFmpeg、CA証明書を用意します。

```bash
sudo apt-get update
sudo apt-get install -y build-essential pkg-config cmake libopus-dev \
  libopus0 ffmpeg ca-certificates sqlite3 jq sysstat
rustup toolchain install 1.99.0 --profile minimal --component rustfmt --component clippy
rustc --version
cargo --version
pkg-config --modversion opus
ffmpeg -version
```

Opusの静的リンクが成立するかは選択されたlibopus_sysとOSパッケージに依存します。リンクエラー時は`pkg-config --libs --static opus`、libopus.aの有無、Cargo依存木を記録して調査します。実バイナリで`ldd`を確認し、Docker runtimeに不足ライブラリがないことを検証してください。

## 2. 依存固定・ビルド・オフライン回帰

この変更には未検証のCargo.lockを捏造して含めていません。別環境で初回の依存解決を行い、そのlockを保存してください。ビルド失敗があれば先に修正し、成功するまで本番へ切り替えません。

```bash
cargo generate-lockfile
cargo tree --locked > measurements/cargo-tree.txt
cargo tree --locked -i serenity
cargo tree --locked -i songbird
cargo tree --locked -i symphonia
cargo build --release --locked --jobs 1
cargo test --locked --jobs 1
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
ldd target/release/tts-bot
```

期待する主要依存はSerenity 0.12.5、Songbird 0.6.1、Symphonia 0.5.5です。Songbirdのdriver依存にdaveyが含まれ、receiveを有効にしていないことを`cargo tree -e features`で確認します。初回解決後のCargo.lockはレビューしてコミットし、以後の検証／配布は同じlockを使用します。

`src/regression.rs`にはURL・文字数、辞書の数値優先度、SE分離順、gTTS前処理・Unicode分割、キャッシュpin／容量、停止のサーバー分離、DBの未知列保持、旧Bot移行、空保存先復元のテストを用意しています。未実行のため、件数・成功結果は実行環境で記録してください。音声プロトコル、TTS通信、複数サーバーの実再生はこの単体テストだけでは確認できません。

追加したチャンネル指定についても、IDの桁落ち・不正入力、通常VCと同一サーバーの検査、9コマンドの定義、読み上げ先だけを変更した場合のVC接続先保持・DB保存・旧対象の待機破棄を回帰テストへ追加しています。

Windows で合成用プロセスの切り替えを含めて検証する場合は次の手順を使います。実行ファイルを使うテストでは音声キャッシュの代替データを使い、外部への音声合成要求や Discord 接続は行いません。

```powershell
cargo build --locked --features rusqlite/bundled
if ($LASTEXITCODE -ne 0) { throw 'Build failed' }
$env:TTS_TEST_BINARY = (Resolve-Path 'target/debug/tts-bot.exe').Path
cargo test --locked --features rusqlite/bundled -- --include-ignored
```

実機ではテスト用 VC で長い発言と後続の発言を順に投入し、最初の再生中に運用者が `/reload` を実行します。VC が切れず、先頭が最後まで流れ、後続の発言が新しい合成処理で順に1回ずつ流れることを確認します。

Python関連ファイルはこの作業ツリーから削除しています。比較用の旧版はGit履歴から別ディレクトリへ展開し、その中でuvを使用します。以下も別環境で実施する手順です。

```bash
git worktree add --detach ../tts-bot-python ba31b3b
(
  cd ../tts-bot-python
  uv sync --locked --no-install-project
  uv run --frozen --no-sync python -m unittest discover -s tests -v
)
```

## 3. 環境変数と起動

```bash
cp .env.example .env
chmod 600 .env
# エディターでBOT_TOKEN、必要ならCOMMAND_GUILD_IDを設定する
# .envをsourceしない。dotenv/Composeのenv_fileで読み込む
./target/release/tts-bot --check
./target/release/tts-bot
```

`--check`は外部ログインなしで保存先、SQLite、Opusによる無音エンコード、FFmpegの起動可否を確認します。保存先を初期化するため、空volumeへの復元前には実行しません。`--healthcheck`は起動済みBotのheartbeatの期限だけを見ます。

Developer PortalでMessage Content Intentを有効にし、`bot`・`applications.commands`で招待します。Botにチャンネル閲覧・VC接続・発言権限を付けます。COMMAND_GUILD_ID指定時はそのサーバーへ登録し、空の場合はグローバル登録を待ちます。テスト先指定を変更すると旧登録が残る可能性があるため、同じ範囲で比較します。

現在の辞書はSQLiteのみを使用します。旧Google Sheetsのデータは事前にUTF-8 CSVへ書き出してから取り込んでください。シートの自動取得は行いません。

Google認証JSONは現在の辞書には不要です。

## 4. Dockerのビルド・配布

```bash
docker compose build
docker compose run --rm --no-deps tts-bot --check
docker compose up -d
docker compose ps
docker compose logs --tail=100
docker compose exec tts-bot tts-bot --healthcheck
docker compose exec tts-bot id
docker compose exec tts-bot sh -c 'command -v python || true'
docker compose exec tts-bot cat /usr/local/share/tts-os-packages.txt
```

期待結果はUID/GID10001、Pythonなし、heartbeat正常、Discordで9コマンドが登録されることです。`docker compose config --quiet`で構文を確認できます。`docker compose config`をそのまま共有すると展開されたトークンが含まれる可能性があるため保存しません。

同じCPUのOCIへビルド済みイメージを転送する例：

```bash
docker image save -o gekiatsu-tts-rust-amd64.tar gekiatsu-tts:2.0.0-rust
# 移行先へtar、Compose、.env、必要なデータを別途転送する
docker image load -i gekiatsu-tts-rust-amd64.tar
docker compose up -d --no-build
```

両アーキテクチャを配布する場合は、手元の専用レジストリ名へ変更して実行します。

```bash
docker buildx build --platform linux/amd64,linux/arm64 \
  -t YOUR_REGISTRY/tts-bot:2.0.0-rust --push .
```

実イメージとCargo.lock、ベースイメージdigest、OSパッケージ一覧を保管します。マルチステージの実行側にソース、Cコンパイラ、Cargo、Python、認証JSONが含まれないことを確認します。

## 5. SQLite・既存データの移行

### 現行読み上げ専用Bot：同じnamed volumeを使用

既存の`gekiatsu-tts_tts-data`をそのまま使用する場合、データ変換・restoreは不要です。Rustも`/app/data/speech.sqlite3`、`audio/`、`dictionary.csv`を使います。停止後にバックアップしてから切り替えます。

```bash
# 現行Python版のComposeが存在する場所で実行
docker compose stop
docker compose cp tts-bot:/app/data ./backup-data
docker image save -o python-rollback-image.tar gekiatsu-tts:1.0.0

# 読み取り用コピーで整合性と既存スキーマを確認
sqlite3 backup-data/speech.sqlite3 'PRAGMA integrity_check;'
sqlite3 backup-data/speech.sqlite3 '.schema' > measurements/schema-before.sql
sqlite3 backup-data/speech.sqlite3 \
  'SELECT * FROM guild_settings; SELECT word,volume,short,priority FROM read_text_se; SELECT id,name,se,volume FROM enter_se;' \
  > measurements/settings-before.txt

# Rust版ファイルへ更新した後、同じproject名とvolumeを使う
docker compose up -d --build
```

バックアップ先が既に存在する場合は別名を使います。停止せずDB本体だけをコピーするとWALの確定内容が抜ける可能性があります。停止状態のdataフォルダ全体をコピーし、DB・WAL・SHMを不整合な時点で混ぜません。

### 別ホスト／新しいvolumeへ復元

空のvolumeに限り、起動や`--check`より前に実行します。

```bash
docker compose build
docker compose run --rm --no-deps --volume ./backup-data:/import:ro tts-bot restore
docker compose up -d
```

`restore --source /import --target /app/data`を明示しても同じです。復元先が空でない場合は失敗すること、既存データを削除しないことを確認します。中断した復元は新しい空の保存先でやり直します。

### さらに古い統合Botからの移行

読み上げ専用DBがまだない場合だけ使用します。移行元の`data/bot.sqlite3`を読み取り専用で開き、読み上げSE・入室SEと参照音声だけを複製します。

```bash
./target/release/tts-bot migrate-legacy \
  --source /path/to/old-bot --destination ./exported-data
# 同じDiscordサーバーで読上げオンオフ・旧テキストチャンネルも継承する場合
./target/release/tts-bot migrate-legacy \
  --source /path/to/old-bot --destination ./another-export \
  --guild-id 123456789012345678 --keep-channels
cat exported-data/migration-report.json
```

既存の移行先への更新は意図した場合だけ`--merge`を指定します。VC接続先は移行せず、召喚して決めます。元の`.env`、Google認証、生成済み音声、リマインダー等は複製しません。辞書は既存CSVまたはシートから書き出したCSVをSQLiteへ取り込んでください。

期待結果：重複トリガーはpriority/rowid順の有効音声の先頭、重複入室設定は有効音声の先頭、音量0・priority0を維持、存在しない／ルート外音声はスキップして報告。移行元の行数・ファイルハッシュが変わらず、移行先に秘密情報・他機能のテーブルが増えないことを確認します。

## 6. Python版へのロールバック

この作業ツリーにはPythonソースや旧版用Composeを残していません。セクション2の方法で `../tts-bot-python` に履歴 `ba31b3b` をチェックアウトし、その旧版の `compose.yaml` と保管済みイメージを使います。旧版用の `.env` とGoogle認証JSONも別途用意してください。旧版のproject名・volume名が元の運用と一致することを確認します。

Rustを停止した後、同じ保存先で旧版を起動できます。Rust側は旧DBの追加列・テーブルを削除していません。ただし、旧Python Storeには旧音声エンジン設定の削除処理があるため、その設定まで完全に戻す場合は事前バックアップを別volumeへ復元します。

```bash
docker compose stop
# 稼働後に追加したSE・辞書・設定も保全する
docker compose cp tts-bot:/app/data ./rust-before-rollback
# 最優先は保存済みの動作実績があるPythonイメージ
docker image load -i python-rollback-image.tar
docker compose --project-directory ../tts-bot-python -f ../tts-bot-python/compose.yaml up -d --no-build
docker compose --project-directory ../tts-bot-python -f ../tts-bot-python/compose.yaml logs --tail=100
```

Google辞書を使う場合はさらに `-f ../tts-bot-python/compose.google.yaml` を付けます。保存イメージがなければ、別環境で旧チェックアウトのDockerfileから再ビルドします。

```bash
docker compose --project-directory ../tts-bot-python -f ../tts-bot-python/compose.yaml build
docker compose --project-directory ../tts-bot-python -f ../tts-bot-python/compose.yaml up -d
```

移行前バックアップに完全に戻す場合は、既存volumeを削除せず別名のvolumeへ復元します。例として`compose.recovery.yaml`を作成します。

```yaml
volumes:
  tts-data:
    name: gekiatsu-tts_recovery-data
```

```bash
# Pythonは停止したまま。空のrecovery volumeへRustの復元ツールだけを実行
docker compose -f compose.yaml -f compose.recovery.yaml \
  run --rm --no-deps --volume ./backup-data:/import:ro tts-bot restore
docker compose --project-directory ../tts-bot-python -f ../tts-bot-python/compose.yaml -f ./compose.recovery.yaml up -d --no-build
```

復元データのSELECT結果を移行前記録と比較し、召喚・朗読・辞書・SEを再確認します。不要なvolumeや検証ファイルは一覧を確認してから明示的に削除し、`down -v`で本番データを消さないでください。

## 7. Discord機能の受入チェック

表の各行について、Python/Rustそれぞれの実施日・実際の結果・ログのjob/guild・問題番号を記録します。既定値と、実データの複製の両方で実施してください。

| 項目 | 具体的な操作・入力 | 期待結果 |
|---|---|---|
| コマンド登録 | グローバルとCOMMAND_GUILD_ID指定で各起動 | READMEと同じ8名称・引数。召喚のvc_idが任意の文字列引数、読み上げチャンネル設定が引数なし。古い検証登録との二重表示に注意 |
| DM | DMからコマンド／投稿 | サーバー専用。VC処理・読上げなし |
| VC未参加・ID省略 | VCに入らず、vc_idを省略して召喚 | ID指定またはVC参加を案内。DBの接続先を不正更新しない |
| ID指定で召喚 | VCに入らず、読み上げたいテキストAで `/botをボイスチャンネルに召喚 vc_id:対象VCのID` | 指定VCへ接続し、Aと接続先VCを保存。自動読み上げオン |
| IDの桁数・入力 | 18〜20桁のID、0、負数、文字列、桁あふれを指定 | IDは文字列で受け取り桁落ちしない。不正値は接続前に拒否し、既存設定を維持 |
| IDの対象検査 | 別サーバーのVC、テキストチャンネル、Stage、存在しないID、閲覧不可のIDを指定 | 同一サーバーの通常VCだけを許可し、問題を案内。既存接続先・読み上げ先を維持 |
| 通常召喚 | VCへ入室しテキストAで召喚 | 接続・Aを対象・enabled=1を保存 |
| 同じVCで再召喚 | 再生中に同じVCから召喚 | 現在と待機を停止し、指定テキストチャンネルを更新 |
| VC移動 | 別VCへ移って召喚 | VCを移動。以前のキューが新VCで再開しない |
| Stage | Stageから召喚 | 通常VC限定として拒否（現行Pythonと同じ） |
| 通常投稿 | 対象で「こんにちは」 | 日本語通常速度、音量0.5相当。自分以外のBot投稿・DM・対象外チャンネルは無視 |
| チャンネル切替 | 別テキストで召喚／オン | 新チャンネルのみ読上げ |
| 読み上げ先のみ設定 | 接続中にテキストBで `/読み上げチャンネル設定` | VCを移動せずBへ変更し、自動読み上げオン。古い対象の再生・待機を停止し、新規対象だけを受け付ける |
| 同じ対象へ再設定 | 再生中に現在の対象で `/読み上げチャンネル設定` | 再生・待機を消さず、同じ対象を保存してオンにする |
| 接続前の読み上げ先設定 | VC未接続で `/読み上げチャンネル設定`、次に再起動 | 対象とオン状態は保存。VC接続先はNULLのままなので自動参加なし |
| オンオフ | オフ中に通常投稿、次に`/朗読 text:確認` | 自動投稿は読まないが朗読は読む。再オンはその実行チャンネルを対象 |
| 文字数 | 100文字、101文字、絵文字を混ぜた100文字 | 通常投稿は100まで本文、101は「文字数が多いため省略します」。バイト数で判定しない |
| 朗読 | 空白のみ／100文字／101文字／URL／`!`開始 | 空白と101は拒否。100は受理。URLや`!`は朗読では通常投稿用の省略をしない |
| URL | `https://example.test/a?x=1`、文中URL | URL部分が「URL省略」 |
| 先頭フィルター | `!hello`、`<hello`、` !hello` | 前二者は無視。後者は先頭空白判定後にtrimされ読まれる |
| 改行 | 改行4個、5個 | 5個以上のみ「改行が多数検出されたため、省略します」 |
| 添付のみ | 画像のみ、音声のみ、空白と添付 | 「画像が添付されました」。本文があれば本文優先 |
| メンション | user/nick/global名、ロール、チャンネル、everyone/here、偽の`<@0>` | 名前置換、通知抑制、パニックなし。未キャッシュnick差異はNOTESに照らして記録 |
| CSV | UTF-8/BOM、引用符・カンマ入り読み、可変列、ヘッダー別名 | 正しくロード。ヘッダー／空単語／不正priorityはスキップ |
| 優先度 | abcd→y(2)、abc→x(10)、同順位の複数行 | 数値2が10より先。同順位は行順。連鎖置換はPythonと同じ |
| 辞書移行 | 旧CSVと既存DBの複製を配置して初回起動、再起動、辞書の全削除後に再起動 | CSVを初回のみ取り込み、元CSVと既存設定を保持。削除後にCSVが再取込されない |
| 辞書更新 | SQLiteの `tts_dictionary` を変更して辞書更新コマンドを実行 | 優先度・id順に反映。空単語や容量上限超過の場合は更新失敗し、直前の辞書を保持 |
| CSV取込 | シートから書き出したCSVを停止中に `import-dictionary --file` で取込。既存辞書ありの場合と `--replace`、不正CSVも試す | 無指定では既存辞書を保持、明示的置換時のみ置換。エラー時はDBを変更しない |
| 旧Google設定 | GOOGLE_SHEET_IDを残した環境で起動 | Sheets通信は行わず、移行が必要な旨を警告 |
| 文中SE | `前SE後SE`、同位置で重複するトリガー、short=0 | 本文→SE→本文→SEの順。短縮有効だけが再生、優先度・rowid順 |
| SEと辞書順 | 辞書でSE文字を生成／既存SE文字を別読みに置換 | SE分離が辞書より先。辞書から生成されたSE文字は新たなSEとして分離されない |
| SE登録 | 各拡張子、音量未指定/0/1、short=0/1、priority0/負数 | DB値・初期値・音量0を保持。大文字拡張子も受理 |
| SE入力異常 | 空トリガー、20MiB超、音量-1/2、short=2、禁止拡張子 | 拒否。失敗時に中途半端なDB行・新規ファイルが残らない |
| 添付異常 | ダウンロード途中切断、期限切れURL | 失敗応答。以前の同トリガーを維持。部分ファイル削除 |
| SE形式 | MP3、PCM WAV、FLAC、Vorbis OGG、Opus OGG、AAC-LC、M4A ALAC、HE-AAC等 | 対応形式は音量付きで再生。非対応SEは初期化時だけ互換変換し、`ffmpeg_fallback`ログ |
| 不正SE | 壊れたヘッダー／途中破損、音声以外を偽拡張子で登録 | ワーカーが死なず、失敗ログ後に次のジョブ。途中破損で音声を自動再実行しない |
| SE参照 | DBを`../secret.mp3`やaudio外symlinkへ変更 | 読み込まず不足SEとして記録 |
| 入室SE | 複製DBのenter_seへ実ユーザーIDとvolumeを設定し、BotのVCへ参加／別VCから移動 | 1回だけ同じキューに入る。Bot入室・ミュート切替・別VCへの入室はSEなし |
| ユーザー共有 | 同じユーザーが別サーバーで入室 | 共通のenter_se設定を使用 |
| 入室SE不備 | 不足音声、音量0、invalid volume | 不足はログ、0は無音、不正値は安全に失敗して次へ |
| FIFO | 専用サーバーで01〜20を連続投稿し、SEを混ぜる | 受付順に再生し、同一サーバーで重ならない。投稿順と受付順も比較記録 |
| キュー満杯 | QUEUE_LIMIT=2、長いSE再生中に朗読を3件以上投入 | 待機2件まで受付、残り拒否。受付済み項目の順番は保つ。通常投稿拒否はqueue_fullログ |
| 停止 | 再生中、TTS要求中、生成枠待ち、FFmpeg変換中に停止 | そのサーバーの音声と待機を止め、古い世代は後から鳴らない |
| 停止後 | 停止直後に新規朗読 | 新しい朗読は再生される。前世代の停止が新音声を消さない |
| 複数サーバー | A/Bで同時投稿しAのみ停止／退出／辞書更新 | キュー・停止・VCは独立。辞書とSEは共有。合成枠待ちで順序を入れ替えない |
| 明示的退出 | 待機中に退出、続いて他ユーザー入室 | VC接続先NULL、キュー破棄、自動再接続なし |
| 管理者VC移動 | 管理者がBotを別VCへ移動 | 新接続先を保存し、再起動で新VCへ復元 |
| VC強制切断 | 管理者がBotを切断 | 意図的退出と区別して復旧試行、繰り返し失敗は抑制 |
| 再起動 | 両サーバーの接続先と設定を保存して再起動 | VC・対象・オンオフ・ユーザーSE・辞書を復元。旧キューや途中音声は復元しない |
| 権限・削除 | 接続先VCを削除／接続権限拒否 | 起動を継続、復旧失敗を記録。panic・無制限再試行なし |
| 同時VC上限 | MAX_VOICE_SESSIONS=1で2サーバーから召喚、1つを退出後に再試行 | 超過時は明示拒否、退出後は別サーバーが接続可能 |
| 終了 | 再生中・生成中に`docker compose stop` | SIGTERMで退出、heartbeat削除、一時生成を片付ける。次起動用VC先は保持 |
| 強制停止 | 検証コンテナをkill後に再作成 | 専用一時ファイルを次回起動で清掃、保存済みSE・辞書・DBは保持 |
| 二重起動 | 同じDATA_DIRでRustを2つ起動 | 2つ目はlockで終了。Pythonとの同時起動は運用で禁止 |
| DBロック／容量 | 検証DBでロック保持、保存先を容量不足・書込不可にする | タイムアウトしてログ／操作失敗。既存設定を壊さずプロセスが無制限に増えない |
| Health | 未起動／Gateway接続中／60秒超の切断／停止後 | それぞれ不健康／健康／不健康／不健康。unhealthyだけでは自動再起動しない |
| ログ | 通常動作・合成失敗・旧Google設定の警告を確認 | guild/job/eventが追跡でき、本文・添付URL・トークン・秘密鍵を含めない |

Google TTS比較は、同一地域・同じ文・同じ時刻帯でPythonの`gTTS(lang='ja', timeout=(3,15))`とRustの音声を聞き比べます。日本語、疑問符、全角句読点、`Dr.`/`Esq.`、時刻`10:01`、小数、連続空白、改行、絵文字、辞書で250文字へ展開した文章を含めます。MP3バイト列の完全一致だけを合否基準にせず、読み・区切り・欠落・順序を評価してください。

## 8. 通信障害・容量・長時間負荷

ネットワーク断は検証コンテナだけで実施します。ネットワーク名は接続先が1つであることを確認してから指定してください。

```bash
CID=$(docker compose ps -q tts-bot)
docker inspect --format '{{json .NetworkSettings.Networks}}' "$CID" | jq
# 上の出力で確認したネットワーク名に変更
NETWORK=gekiatsu-tts_default
docker network disconnect "$NETWORK" "$CID"
sleep 25
docker network connect "$NETWORK" "$CID"
docker compose logs --since=2m
```

期待結果：Gateway／音声断を検出し、復旧後は保存先へ再接続。待機は保持、途中音声は重複再生しません。切断中の新規朗読は拒否します。3回以上失敗させ、60秒の抑制とその後の再試行も観察します。

TTSだけのタイムアウトは、専用の検証用ファイアウォール／プロキシで`translate.google.com:443`の応答を破棄し、DiscordのTCP/UDPは通した状態で試します。RSTによる即時失敗とDROPによる待ち時間は別々に記録します。DNSの複数IP／IPv6も考慮し、1IPだけ遮断して成功してしまっていないことを確認してください。

期待結果は接続3秒・読み取り15秒・要求全体20秒の範囲でエラーとなり、1つのジョブの失敗後も次のキュー処理が進むことです。403/429/500、200だが音声フィールドなし、不正base64、上限超過応答は、別環境のHTTP fixtureまたは検証用エンドポイント差替えで確認します。現コードには任意の本番TTS URLへ切り替える環境変数はありません。fixture差替えは検証用差分として残し、本番へ混ぜません。

キャッシュは検証専用DATA_DIRで`CACHE_MAX_BYTES=16384`等の小さい値を設定し、異なる短文を順次合成します。使用中以外が古い順に消え、期限切れは次のアクセスで消えること、使用中pinだけで容量が埋まった場合は失敗し再生中のファイルは残ることを確認します。停止・kill後の残留一時ファイル、2サーバーで同じ文を同時生成する競合、キャッシュhitとmissを確認してください。

長時間負荷は30分・2時間・24時間の順で実施し、1/2/4/8VC、通常MP3と互換変換SE、同じ文と毎回異なる文を分けます。8VCは既定上限の試験点であり1GBでの対応保証ではありません。大量投稿は人間用Discordクライアントから規約に沿って行います。Bot／Webhookの投稿は仕様上無視されるため負荷入力として使えません。ユーザートークンの自動操作は使用しません。自動的な大量投入が必要なら別環境のテストコードから`App::enqueue`へ投入するハーネスを作成し、Gateway入力試験と区別してください。

## 9. 性能計測：同じ条件を揃える

Python版とRust版を同一ホスト・同一Bot・同じDB複製・同じ辞書/SE・同一チャンネルで順番に計測します。各条件で最低3回、起動直後とウォームアップ後を分けます。他のコンテナ、バックアップ、OS更新等の負荷を止め、CPU数・周波数・仮想CPUのsteal time・ネットワーク条件・swap・メモリ上限を記録します。

| シナリオ | 操作 | 計測期間・記録 |
|---|---|---|
| 待機 | どのVCにも接続しない | 起動後60秒待って5分 |
| VC接続中 | 1VC接続、再生なし | 接続後60秒待って5分 |
| 読上げ中 | 同じ長さの日本語短文を一定間隔で投稿 | 5分。TTS cache miss/hitを別系列 |
| ピーク | 連続投稿、長いSE、複数VC、停止、再接続 | シナリオ開始前から終了後60秒まで |
| 同時再生 | 1/2/4/8サーバーで同じ入力間隔 | サーバー別遅延と全体CPU/メモリ |
| 長時間 | 実運用相当の頻度で24時間 | メモリ・FD・スレッド数の増加傾向、OOM、queue_full件数 |

Rustの生成MP3キャッシュはPython版にないため、比較は「両版とも新しい文章でcache miss」と「同じ文章の繰り返しでRustの再利用あり」を分けます。Python側のウォーム状態やGoogle側の応答変動も記録してください。

### Docker統計とログ

シナリオごとにLABELを変え、別ターミナルで起動し、計測終了後Ctrl+Cで停止します。JSONLはトークンや本文を含まないことを確認して保管します。

```bash
LABEL=rust-vc1-cold
CID=$(docker compose ps -q tts-bot)
docker inspect --format '{{.Image}} {{.HostConfig.Memory}} {{.HostConfig.MemorySwap}} {{.HostConfig.NanoCpus}}' "$CID" \
  > "measurements/$LABEL-container.txt"
docker stats --format '{{json .}}' "$CID" > "measurements/$LABEL-stats.jsonl"
# 別ターミナル
docker compose logs --no-color --no-log-prefix --since=10m tts-bot > measurements/rust-events.jsonl
vmstat 1 > measurements/host-vmstat.txt
```

Docker CLIのMEM USAGEはLinuxで一部のfile cacheを差し引く表示です。cgroup `memory.current`と同じものではありません。数値を混ぜず、次の生メトリクスも記録します。[Docker公式stats説明](https://docs.docker.com/reference/cli/docker/container/stats/)

### cgroup v2の総メモリ・ピーク・CPU

rootful Dockerのcgroup v2を想定します。rootless、cgroup v1、Docker Desktopではパス・可視性が異なるため、ホスト側で対応するカウンターへ読み替えます。

```bash
CID=$(docker compose ps -q tts-bot)
INIT_PID=$(docker inspect --format '{{.State.Pid}}' "$CID")
CGROUP_REL=$(awk -F: '$1=="0" {print $3}' "/proc/$INIT_PID/cgroup")
CGROUP_DIR="/sys/fs/cgroup$CGROUP_REL"
printf '%s\n' "$CGROUP_DIR"
sudo cat "$CGROUP_DIR/memory.current"
sudo cat "$CGROUP_DIR/memory.peak"
sudo cat "$CGROUP_DIR/memory.stat"
sudo cat "$CGROUP_DIR/memory.events"
sudo cat "$CGROUP_DIR/cpu.stat"
```

5分の時系列取得例です。file/anon/CPU累積値を同時に残し、CPUは1秒あたりのusage_usec差分から「1コア=100%」で計算します。

```bash
sudo bash -s -- "$CGROUP_DIR" > measurements/cgroup.csv <<'SH'
set -eu
group=$1
echo 'epoch,memory_current,memory_peak,anon,file,inactive_file,cpu_usage_usec,oom_kill'
for sample in $(seq 1 300); do
  now=$(date +%s.%N)
  current=$(cat "$group/memory.current")
  peak=$(cat "$group/memory.peak" 2>/dev/null || printf '0')
  anon=$(awk '$1=="anon" {print $2}' "$group/memory.stat")
  file=$(awk '$1=="file" {print $2}' "$group/memory.stat")
  inactive=$(awk '$1=="inactive_file" {print $2}' "$group/memory.stat")
  cpu=$(awk '$1=="usage_usec" {print $2}' "$group/cpu.stat")
  oom=$(awk '$1=="oom_kill" {print $2}' "$group/memory.events")
  printf '%s,%s,%s,%s,%s,%s,%s,%s\n' "$now" "$current" "$peak" "$anon" "$file" "$inactive" "$cpu" "$oom"
  sleep 1
done
SH
```

`memory.peak`の利用可否・リセット方法はカーネルに依存します。シナリオごとにコンテナを再作成して新しいcgroupのピークを取るのが簡単です。全期間のpeakと1秒サンプリングの最大を区別してください。OOM後は新しいコンテナのカウンターだけを見ず、Dockerの状態と再起動回数も保存します。[Linux cgroup v2仕様](https://www.kernel.org/doc/html/latest/admin-guide/cgroup-v2.html)

```bash
docker inspect --format '{{.State.OOMKilled}} {{.RestartCount}} {{.State.ExitCode}}' "$CID"
```

### プロセスRSS・PSS・CPU

PythonではFFmpegやuv、コンテナinitも含め、Rustでも互換変換中のFFmpegを含めます。RSSの単純合計は共有ページを重複加算するのでPSSとcgroup総量も併記します。`VmHWM`はプロセスのピークであり、プロセス群の同時ピークではありません。

```bash
docker top "$CID" -eo pid,ppid,rss,vsz,pcpu,comm
PIDS=$(docker top "$CID" -eo pid | tail -n +2 | tr '\n' ',' | sed 's/,$//')
pidstat -r -u -p "$PIDS" 1 300 > measurements/pidstat.txt
for proc_id in $(docker top "$CID" -eo pid | tail -n +2); do
  printf 'PID %s\n' "$proc_id"
  sudo awk '/^(VmRSS|VmHWM|Threads):/' "/proc/$proc_id/status"
  sudo awk '/^(Rss|Pss|Private_Clean|Private_Dirty):/' "/proc/$proc_id/smaps_rollup"
done
```

pidstatのPID一覧は開始時点のものです。短時間のFFmpegを漏らさないため、全体負荷はcgroup CPU/memoryを主指標にします。`docker top`に渡す列は環境のps実装に合わせてください。

### 投稿から読上げ開始までの遅延

Rustは`enqueued`と`play_started`に同じ内部job IDを記録し、`latency_ms`は**Botの受付から再生開始命令まで**です。Discord投稿時刻から耳に聞こえるまでの遅延にはGateway配送、音声packet送信、ネットワーク、クライアントバッファも加わるため、この値と混同しません。

```bash
jq -r 'select(.fields.event=="play_started") | [.timestamp,.fields.guild,.fields.job,.fields.latency_ms] | @csv' \
  measurements/rust-events.jsonl > measurements/rust-latency.csv
```

Python版の比較用コピーにも受付時刻と`voice.play`直前の経過時間だけを追加し、本文や認証情報を出さず同じ内部指標を測定します。変更差分を保存し、性能用計測を本番ソースと区別してください。

実際の投稿→聴取開始は、同一の検証クライアントでDiscord画面とVC出力を同時録画し、送信確定フレームと最初の音声波形との差を測ります。各条件で少なくとも30件、中央値・p95・最大・欠落件数を報告します。投稿テキストに連番を付け、FIFOも同時に照合します。時計を跨ぐ場合は時刻同期し、送信者・受信者・Botのクロック差を記録します。

### ページキャッシュ・swapを揃える

コンテナ再起動だけではホストのページキャッシュは消えません。TTSキャッシュ削除だけでもOSのfile cache条件は揃いません。通常は両版とも同じウォームアップを行い、anon/file/inactive_file・swap・ネットワーク応答時間を併記して比較します。

コールド比較が必要なら、他用途と分離した検証VMを再起動して順番に実施します。ホスト全体のdrop_cachesは共有環境や本番では実行しません。専用VMで実施する場合だけ、影響を理解して`sync`と`drop_caches`を同じ手順で使い、片方だけキャッシュを消す比較を避けてください。

```bash
free -h
swapon --show
cat /proc/pressure/memory
cat /proc/pressure/cpu
```

計測結果は、各シナリオのidle/VC/play平均・p95/peak、anon/file、プロセスPSS、1コア換算CPU、音声遅延、OOM・切断・拒否件数を表にまとめます。測定に使ったCPUアーキテクチャ・同時VC数・投稿間隔・cache hit/miss・memory/swap制約も添えます。[Dockerメモリ制約](https://docs.docker.com/engine/containers/resource_constraints/)を確認し、1GBホストのOSとDocker用の余裕も評価してください。

## 10. 導入判定と後片付け

### Linux配布用バッチの確認（別環境）

#### Debian 10互換のWSLビルド環境

Debian 10 arm64のglibc 2.28に合わせ、x86_64版Debian 10 WSLからARM64へクロスビルドします。既存Ubuntu WSLと分離します。以下はこの作業環境では未実行で、Debian 10のアーカイブ・新しいRustツールチェーン・ネイティブ依存の組み合わせの成立も未確認です。Debian 10は通常のセキュリティサポートが終了しているため、この環境はビルドに限定し、重要な秘密情報を置かないでください。

既存Ubuntu WSLで、事前に `sudo apt-get install debootstrap debian-archive-keyring` を行い、プロジェクトのフォルダから次を実行します。署名検証を維持したまま、Debian公式アーカイブからrootfsを作成します。アーカイブの署名鍵の期限等で失敗した場合は、検証を無効化せずエラーを確認してください。

```sh
sh ./tools/wsl/create-debian10-rootfs.sh
```

表示されたWindows形式のtarのパスを使い、PowerShellで新しいWSLとしてインポートします。インポート先は未使用の新しいフォルダを指定し、既存のWSLを上書きしません。

```powershell
New-Item -ItemType Directory -Path "$env:USERPROFILE\WSL\Debian10-TTS"
wsl.exe --import Debian10-TTS "$env:USERPROFILE\WSL\Debian10-TTS" "上記で表示されたtarのパス" --version 2
wsl.exe -d Debian10-TTS -u root
```

新しいDebian10-TTSのrootシェル内で、アーカイブ用APTソースを設定して依存を導入します。以下は**新しく作成したビルド専用WSL内のみ**で実行します。期限切れのリポジトリメタデータだけの期限確認を無効にし、署名検証は無効にしません。

```sh
cat > /etc/apt/sources.list <<'EOF'
deb http://archive.debian.org/debian buster main contrib non-free
EOF
dpkg --add-architecture arm64
apt-get -o Acquire::Check-Valid-Until=false update
apt-get install -y ca-certificates curl sudo build-essential pkg-config cmake binutils gcc-aarch64-linux-gnu g++-aarch64-linux-gnu libopus-dev:arm64
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain none
exit
```

Windows側でBotを停止し、`.\build-and-package-arm64.bat -Distribution Debian10-TTS` を実行します。Debian10-TTSが既定でrootとして起動すること、Windowsドライブの自動マウント、`wslpath` が利用可能なことを確認してください。出力ELFの最大GLIBC要求が2.28以下であることをバッチが確認します。別環境で `readelf --version-info --wide` も確認し、実機では `ldd ./tts-bot` と音声送信を検証します。libopus等の実行時共有ライブラリやLinuxカーネルの互換性は別途必要です。

Windowsの `build-and-package-arm64.bat` について、既定WSLと `-Distribution` 指定、`-Jobs`、`-FastBuild`、`-UpdateOnly` を確認します。WSLのLinux側キャッシュを使った2回目のビルド、ソース変更後、失敗時の途中停止、Windowsドライブがマウントされていない場合、生成ELFのCPU形式、DBスナップショット、元DBと秘密情報の保持を確認します。この一連の操作はこの作業環境では実行していません。

並列数の自動決定がWSLのCPU数・利用可能メモリ・最大16を反映し、`-Jobs` が優先されることを確認します。同一ソースの再ビルドはWSL側の同じスナップショットを再利用し、ソース・Cargo設定や起動スクリプトを変更した場合は別のスナップショットが使われること、同時起動でも不完全なスナップショットを使用しないことを確認します。実行時間とピークメモリは使用中のWSL制限と併せて計測します。

Linux版をビルドした後、Windows PowerShellで `./package-linux.bat` を実行します。通常パッケージの作成前はBotを停止します。既存DBがある場合、Windows標準の `winsqlite3.dll` と `tools/SqliteBackup.cs` を使用します。PowerShellの `Add-Type` でバックアップ用の小さなAPIバインディングを読み込むため、WSLの`sqlite3`は不要です。この変更後のバッチの実行は、この作業環境では行っていません。

次を確認してください。

- `dist/`へ毎回新しいフォルダを作り、元ファイルと過去の出力を上書き・削除しない。
- 指定targetのELF実行ファイルを同梱する。ファイル不足・Windows EXE・CPUの不一致は失敗する。
- `.env`、既存DBのスナップショット、旧CSV、SEを引き継ぐ。認証値をログへ出さない。
- `DATA_DIR`・Google認証パス・FFmpegコマンドをLinux用へ揃える。他の`.env`値は保持する。スペースや日本語を含む保存先でも実施する。
- DBの確定済みWAL内容をスナップショットへ含め、DB本体だけの単純コピーにしない。元DBを書き換えない。
- `deps`・ビルドキャッシュ・生成音声・heartbeat・lock・WAL/SHMを含めない。
- `-UpdateOnly`では設定・データ・秘密鍵をコピーせず、SQLiteも不要である。
- Bot稼働中と思われる場合は通常パッケージを拒否する。既存DBがある場合にWindowsのSQLiteライブラリやヘルパーがなければ出力作成前に失敗する。コピー開始後の失敗では`INCOMPLETE`を残して誤配置を防ぐ。対話的なウィンドウでは失敗後にエラーを確認できる。
- プロジェクト直下の`start.sh`がパッケージへコピーされる。LF・BOMなしで、`tts-bot`に実行権限を付けて `sh ./start.sh` で任意の場所から起動できる。`INCOMPLETE`があれば起動しない。共有ライブラリの互換性は別途確認する。
- 稼働先への更新で既存の`.env`・`data/`・`secrets/`が残る。`full`を既存運用先へ丸ごと上書きしない。

### 導入判定

- 別環境のビルド・回帰・DAVE実接続・9コマンド・辞書・SE・DB保持が合格している。
- Pythonと同条件の測定値が揃い、対象1GBインスタンスでOOMや継続的な音途切れがなく、必要な同時VC数で運用可能と判断できる。
- SIGTERM・通信障害・キュー満杯・停止と再接続の競合・長時間試験で、受付済みジョブの順序と状態復元を確認した。
- Pythonイメージ・DB/音声/辞書のバックアップと秘密情報を保管し、ロールバックを実際に試した。
- 検証用のネットワーク遮断・fixture差分・追加テストBot・volume・一時ファイルを一覧で確認し、必要な記録を保存した後に片付けた。

不合格や未実施項目があれば、その範囲を記録してPython運用を継続します。この文書のチェックリスト自体を、検証済みの証拠として扱わないでください。
