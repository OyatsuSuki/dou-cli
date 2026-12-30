#!/bin/sh
# 用 Chromium 把这里的网页画成 README 里的图片，需要 Noto CJK 字体。
# 用法：CHROME=浏览器程序 ./render.sh
set -e
cd "$(dirname "$0")"
shot() {
    "${CHROME:-chromium}" --headless --disable-gpu --hide-scrollbars --force-device-scale-factor=2 \
        --default-background-color=00000000 --window-size="$3" --screenshot="$PWD/../$2" "file://$PWD/$1" 2>/dev/null
}
shot banner.html banner-light.png 1200,340
shot banner.html#dark banner-dark.png 1200,340
shot plan.html plan.png 1200,502
shot publish.html publish.png 1200,610
shot preview.html preview.png 1000,560
