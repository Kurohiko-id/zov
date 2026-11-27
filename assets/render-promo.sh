#!/usr/bin/env bash
# Render gambar promo 1600x900 dari promo.html (Git Bash, butuh Chrome). Hasilnya di assets/promo/.
set -e
cd "$(dirname "$0")"
mkdir -p promo
D=$(cygpath -m "$PWD")
CHROME="/c/Program Files/Google/Chrome/Application/chrome.exe"
for scene in hotkeys devices audio; do
  for lang in en id; do
    "$CHROME" --headless=new --disable-gpu --hide-scrollbars --force-device-scale-factor=1 \
      --window-size=1600,900 --screenshot="$D/promo/zov-$scene-$lang.png" "file:///$D/promo.html#$scene-$lang" >/dev/null 2>&1
  done
done
