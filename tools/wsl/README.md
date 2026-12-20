# WSLでのARM64ビルド

このフォルダはビルド時点のソースのコピーです。元のプロジェクトを編集した後は、Windowsの `prepare-wsl-arm64.bat` で新しいフォルダを作り直してください。`.env`、DB、音声、認証情報は含みません。

## ビルド

Ubuntu/DebianのWSLでこのフォルダへ移動し、次を実行します。

```sh
sh ./build-arm64.sh
```

初回に依存パッケージをインストールする場合は、APTの設定が完了していることを確認したうえで以下を使用できます。sudoパスワードの入力が必要です。

```sh
sh ./build-arm64.sh --install-deps
```

Rustupは事前にインストールしてPATHに通してください。スクリプトは `rust-toolchain.toml` のツールチェーン、ARM64ターゲットを使用し、Cargoでreleaseビルドします。並列数はWSLのCPU数と使用可能メモリから最大16まで自動で決めます。変更する場合は `BUILD_JOBS=8 sh ./build-arm64.sh` とします。Botの起動やテストは行いません。

成果物は `target/aarch64-unknown-linux-gnu/release/tts-bot` です。ビルド環境のglibcが実行先より新しいと動かない場合があります。実行先と同じか古い互換環境でビルドし、実行先で確認してください。

## Ubuntu 24.04 x86_64の初回APT設定

前回の `archive.ubuntu.com` のARM64 404は、ARM64用パッケージの配布先が異なるために発生します。次の設定はシステム全体に影響するので、内容を確認してから実施します。Ubuntu標準以外のAPT配布先を使っている場合は、その設定も確認してください。

```sh
sudo dpkg --add-architecture arm64
sudo cp -n /etc/apt/sources.list.d/ubuntu.sources /etc/apt/sources.list.d/ubuntu.sources.backup
sudo nano /etc/apt/sources.list.d/ubuntu.sources
```

通常のUbuntu配布先の各ブロックに `Architectures: amd64` を追加します。既存のURI、Suite、署名鍵は変更しません。保存後、ARM64用の配布先を設定します。すでに同名ファイルがある場合は、先に内容を確認し、既存の設定を不用意に上書きしないでください。

```sh
sudo nano /etc/apt/sources.list.d/ubuntu-arm64.sources
```

次の内容を記入して保存します。

```text
Types: deb
URIs: http://ports.ubuntu.com/ubuntu-ports/
Suites: noble noble-updates noble-backports noble-security
Components: main restricted universe multiverse
Architectures: arm64
Signed-By: /usr/share/keyrings/ubuntu-archive-keyring.gpg
```

`sh ./build-arm64.sh --install-deps` を実行してください。APT更新やインストールに失敗した場合はビルドに進みません。追加の配布先から404が出る場合は、その配布先のアーキテクチャ設定も確認します。

## Windowsで配布フォルダを作成

ビルド後、元プロジェクトのPowerShellで、作成されたフォルダ名を指定します。

```powershell
.\package-linux.bat -Target aarch64-unknown-linux-gnu -BinaryPath ".\wsl-arm64-builds\作成されたフォルダ名\target\aarch64-unknown-linux-gnu\release\tts-bot"
```

通常パッケージを作成する前にBotを停止してください。`-UpdateOnly` は実行ファイル等のみで、設定やDBを含めません。実行先のCPU、共有ライブラリ、実行権限と動作は別途確認が必要です。
