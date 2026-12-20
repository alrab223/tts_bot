# Linux実行用パッケージ

このフォルダはビルド済みのLinux用Botを実行するためのものです。Rust、Cargo、ソースコード、`target/deps`などのビルド生成物は含めていません。パッケージ作成時に再ビルド・Bot起動は行いません。

`INCOMPLETE`があるフォルダは作成途中のため使用しないでください。

## 初回配置

`full`パッケージをLinuxの新しい専用ディレクトリへ転送します。`.env`を含む隠しファイルも転送してください。既存の運用先へフォルダ全体を上書きすると設定やDBも置き換わるため、新しい保存先で使います。

Ubuntu／Debianでの実行用依存の導入例です。実行先にCargoは不要です。

```bash
sudo apt-get update
sudo apt-get install -y libopus0 ffmpeg ca-certificates
```

ビルドしたLinux環境と実行先では、CPUアーキテクチャとglibcなどの共有ライブラリに互換性が必要です。Ubuntu 24.04でビルドした実行ファイルが、古いLinuxでも動くとは限りません。読み込むライブラリは`ldd ./tts-bot`で確認できます。

パッケージのディレクトリ内で設定を確認してから起動します。

```bash
sha256sum -c SHA256SUMS
chmod +x tts-bot
chmod 600 .env
if [ -f secrets/service_account.json ]; then chmod 600 secrets/service_account.json; fi
sh ./start.sh
```

`start.sh`はプロジェクト直下にも存在する起動スクリプトで、バッチがこの配布フォルダへコピーします。自分のあるディレクトリへ移動してBotを起動し、`INCOMPLETE`が残るフォルダでは起動を拒否します。`.env`・`data/`・`secrets/`はそこを基準に使います。`DATA_DIR`、`GOOGLE_SERVICE_ACCOUNT_FILE`、`FFMPEG_EXECUTABLE`はパッケージ作成時にLinux用の相対パス／コマンドへ統一しています。その他の環境変数は元の`.env`を引き継ぎます。

`start.sh`がない場合は、パッケージ作成時のエラーと、実行結果の `Output:` に表示されたフォルダを確認してください。Windowsで `package-linux.bat` を実行し直し、新しく正常に作られた出力を使用します。DB等が欠けた古い`INCOMPLETE`フォルダを、そのまま運用先へコピーしないでください。DBのコピーにWSLの`sqlite3`のインストールは不要です。

初回は`.env`の`BOT_TOKEN`を確認してください。辞書はSQLiteに保存し、Google Sheetsからは読み込みません。

このフォルダの`.env`とGoogle認証JSONには秘密情報を含む場合があります。Gitや公開配布先へ置かず、転送・保管先を限定してください。

## 更新

運用開始後は`-UpdateOnly`で作成した`update`パッケージを使います。更新パッケージには`.env`・DB・辞書・SE・Google認証JSONを含めません。

LinuxでBotを停止した後、運用ディレクトリの`tts-bot`を新しいものへ交換し、必要なら`start.sh`と`SHA256SUMS`も更新して再起動します。運用中の実行ファイルへ直接上書きせず、停止を確認してください。既存の`data/`・`.env`・`secrets/`を保持します。

```bash
chmod +x tts-bot
sh ./start.sh
```

## 同梱データ

通常パッケージでは、存在する設定・データを次の配置へまとめます。

```text
tts-bot
start.sh
.env
data/
  speech.sqlite3       # 既存DBがある場合。SQLite backupで作成
  dictionary.csv
  audio/
secrets/
  service_account.json # 明示的に指定した場合のみ。現在の辞書には不要
SHA256SUMS
README_LINUX.md
THIRD_PARTY_NOTICES.md
```

DBのWALにある確定済みトランザクションはスナップショットへ含めます。元の`-wal`・`-shm`、heartbeat、lockファイル、生成音声キャッシュは同梱しません。設定と音声全体を同じ時点でまとめるため、通常パッケージ作成前には元のBotを停止します。

Rust版のビルド・実接続・パッケージでの実行は別環境で検証してください。この手順自体は動作確認済みという意味ではありません。
