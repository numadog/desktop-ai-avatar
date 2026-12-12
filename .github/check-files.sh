#!/usr/bin/env bash
# git に入れてはいけないものが混じっていないかを調べる（CI から。手元では Git Bash で実行できる）。
# 素材（立ち絵・声）は再配布が禁止されている。見つけた鍵の中身は表示せず、ファイル名だけを出す。
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
bad=0

report() { # 見出し、見つかったもの
  if [ -n "$2" ]; then
    printf '%s:\n%s\n' "$1" "$2"
    bad=1
  fi
}

report '素材・実行ファイル（入れない）' "$(git -c core.quotepath=off ls-files |
  grep -iE '\.(psd|psb|clip|png|jpe?g|gif|webp|bmp|wav|mp3|ogg|flac|m4a|zip|7z|rar|exe|dll|msi|bin|gguf|onnx|pfx|p12|pem|key)$' || true)"

report '設定・鍵のファイル（入れない）' "$(git -c core.quotepath=off ls-files |
  grep -E '(^|/)(config\.toml|state\.json|\.env|[^/]*_api_key\.txt)$|^my/' | grep -vx '\.cargo/config\.toml' || true)"

# OpenAI・Anthropic、Google、GitHub、Slack の鍵、Discord のトークン、秘密鍵
report '鍵らしき文字（中身は表示しない）' "$(git -c core.quotepath=off grep -lIE \
  -e 'sk-[A-Za-z0-9_-]{20,}' \
  -e 'AIza[0-9A-Za-z_-]{35}' \
  -e '(ghp|gho|ghs|ghr)_[A-Za-z0-9]{36}|github_pat_[A-Za-z0-9_]{50,}' \
  -e 'xox[abprs]-[A-Za-z0-9-]{20,}' \
  -e '[MNO][A-Za-z0-9_-]{23,27}\.[A-Za-z0-9_-]{6}\.[A-Za-z0-9_-]{27,}' \
  -e '-----BEGIN [A-Z ]*PRIVATE KEY-----' || true)"

if [ "$bad" -eq 0 ]; then echo '混じっていません'; fi
exit "$bad"
