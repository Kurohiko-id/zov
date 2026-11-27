#!/usr/bin/env bash
# Render banner README dan social preview dari banner.html (Git Bash, butuh Chrome). Hasilnya di-commit.
set -e
cd "$(dirname "$0")"
D=$(cygpath -m "$PWD")
CHROME="/c/Program Files/Google/Chrome/Application/chrome.exe"
shot() { # hash w h skala keluaran
  "$CHROME" --headless=new --disable-gpu --hide-scrollbars --force-device-scale-factor="$4" \
    --window-size="$2,$3" --screenshot="$D/$5" "file:///$D/banner.html#$1" >/dev/null 2>&1
}
shot en 1600 640 2 banner.png
shot id 1600 640 2 banner-id.png
shot social-en 1280 640 1 social-preview.png
shot social-id 1280 640 1 social-preview-id.png
