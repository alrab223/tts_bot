#!/bin/sh
set -eu
cd -- "$(dirname -- "$0")"

if [ -f ./INCOMPLETE ]; then
    printf '%s\n' 'パッケージ作成が完了していません。package-linux.batを実行し直し、新しい出力フォルダを使用してください。' >&2
    exit 1
fi

binary=./tts-bot
if [ ! -f "$binary" ]; then
    case "$(uname -m)" in
        x86_64|amd64) target=x86_64-unknown-linux-gnu ;;
        aarch64|arm64) target=aarch64-unknown-linux-gnu ;;
        *) target=unsupported ;;
    esac
    if [ -f "./target/$target/release/tts-bot" ]; then
        binary="./target/$target/release/tts-bot"
    elif [ -f ./target/release/tts-bot ]; then
        binary=./target/release/tts-bot
    else
        printf '%s\n' 'Linux用のtts-botが見つかりません。配布フォルダか、Linux版をビルドしたプロジェクト直下で実行してください。' >&2
        exit 1
    fi
fi

if [ ! -x "$binary" ]; then
    printf '実行権限を付けてください: chmod +x "%s"\n' "$binary" >&2
    exit 1
fi

exec "$binary" "$@"
