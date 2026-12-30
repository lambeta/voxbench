#!/usr/bin/env bash
# Generate smoke-test WAVs with macOS `say` + `afconvert` (16 kHz mono PCM).
# Creates examples/smoke/audio/*.wav (gitignored) to match the checked-in
# manifests examples/smoke/manifest-zh.jsonl and manifest-en.jsonl.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
OUT="$ROOT/examples/smoke/audio"
mkdir -p "$OUT"

say_wav() { # voice output text
    local voice="$1" out="$2" text="$3"
    local aiff
    aiff="$(mktemp -t voxbench).aiff"
    say -v "$voice" -o "$aiff" "$text"
    afconvert -f WAVE -d LEI16@16000 -c 1 "$aiff" "$OUT/$out"
    rm -f "$aiff"
    echo "made $OUT/$out"
}

# --- Chinese (voice Tingting) ---
say_wav "Tingting" "zh_01.wav" "你好，欢迎使用语音识别测试。"
say_wav "Tingting" "zh_02.wav" "二零二六年，语音技术会更加普及。"
say_wav "Tingting" "zh_03.wav" "Telegram 的语音识别功能可以把语音消息转换成文字。"
say_wav "Tingting" "zh_04.wav" "今天的天气非常好，我们一起去公园散步吧。"

# --- English (voice Samantha) ---
say_wav "Samantha" "en_01.wav" "Hello, welcome to the speech recognition benchmark."
say_wav "Samantha" "en_02.wav" "In twenty twenty six, thirty five percent of homes will use voice assistants."
say_wav "Samantha" "en_03.wav" "The tiny model runs entirely on device with only a few megabytes of memory."
say_wav "Samantha" "en_04.wav" "Streaming recognition commits words as they are spoken, which makes interactive voice interfaces feel responsive."

echo "done -> $OUT"
