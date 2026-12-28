#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
version=${1:?Pass the Cargo package version}
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+-beta\.[0-9]+$ ]]
grep -Fxq "version = \"$version\"" Cargo.toml
mkdir -p target/dist
stage=$(mktemp -d target/package.XXXXXXXX)
out="$(pwd)/target/dist/SecureVault-$version"
notices=(../../LICENSE THIRD_PARTY_NOTICES*.txt)
[[ ${#notices[@]} == 6 ]]
# SQL パーサーに同梱されたヘッダーの元の MIT 表記を保持する。
# Giữ thông báo MIT gốc cho các header đi kèm parser SQL.
cat > "$stage/LICENSE.Tree-sitter-0.24.7" <<'LICENSE'
The MIT License (MIT)

Copyright (c) 2018-2024 Max Brunsfeld

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
LICENSE
notices+=("$stage/LICENSE.Tree-sitter-0.24.7")
check_notices() {
  for src in "${notices[@]}"; do cmp "$src" "$1/${src##*/}"; done
}

case $(uname -s) in
  Darwin)
    [[ $(uname -m) == arm64 ]]
    dmg=$out-macos-arm64.dmg
    app="$stage/image/SecureVault.app"
    res="$app/Contents/Resources"
    icons="$stage/SecureVault.iconset"
    mkdir -p "$res" "$app/Contents/MacOS" "$icons"
    cp "${notices[@]}" "$res/"
    cp target/release/securevault "$app/Contents/MacOS/SecureVault"
    lipo "$app/Contents/MacOS/SecureVault" -verify_arch arm64
    for size in 16 32 128 256 512; do
      sips -Z "$size" packaging/securevault.png --out "$icons/icon_${size}x${size}.png" >/dev/null
      sips -Z "$((size*2))" packaging/securevault.png --out "$icons/icon_${size}x${size}@2x.png" >/dev/null
    done
    iconutil -c icns "$icons" -o "$res/SecureVault.icns"
    cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>com.vocweb.securevault</string>
<key>CFBundleName</key><string>SecureVault</string>
<key>CFBundleExecutable</key><string>SecureVault</string>
<key>CFBundleIconFile</key><string>SecureVault.icns</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>${version%%-*}</string>
<key>CFBundleVersion</key><string>${version##*.}</string>
<key>NSHighResolutionCapable</key><true/>
</dict></plist>
PLIST
    plutil -lint "$app/Contents/Info.plist"
    codesign --force --sign - "$app"
    ln -s /Applications "$stage/image/Applications"
    hdiutil create -volname SecureVault -srcfolder "$stage/image" -format UDZO "$dmg"
    hdiutil verify "$dmg"
    mount="$(pwd)/$stage/mount"
    hdiutil attach -readonly -nobrowse -mountpoint "$mount" "$dmg"
    trap 'hdiutil detach "$mount"' EXIT
    codesign --verify --strict "$mount/SecureVault.app"
    check_notices "$mount/SecureVault.app/Contents/Resources"
    ;;
  MINGW*|MSYS*)
    mkdir "$stage/SecureVault"
    cp target/release/securevault.exe "$stage/SecureVault/SecureVault.exe"
    cp "${notices[@]}" packaging/securevault.png "$stage/SecureVault/"
    (cd "$stage" && powershell.exe -NoProfile -Command '$ErrorActionPreference = "Stop"; Compress-Archive -LiteralPath SecureVault -DestinationPath package.zip; Expand-Archive -LiteralPath package.zip -DestinationPath check')
    check_notices "$stage/check/SecureVault"
    cmp target/release/securevault.exe "$stage/check/SecureVault/SecureVault.exe"
    mv "$stage/package.zip" "$out-windows-x64.zip"
    ;;
  Linux)
    [[ $(uname -m) == x86_64 ]]
    image=$out-linux-x64.AppImage
    app="$stage/SecureVault.AppDir"
    mkdir "$app"
    cp "${notices[@]}" packaging/securevault.png "$app/"
    cp target/release/securevault "$app/AppRun"
    cat > "$app/securevault.desktop" <<DESKTOP
[Desktop Entry]
Type=Application
Name=SecureVault
Exec=AppRun
Icon=securevault
Categories=Utility;TextEditor;
Terminal=false
DESKTOP
    fetch() {
      curl -fsSL "$1" -o "$2"
      echo "$3  $2" | sha256sum -c -
    }
    fetch https://github.com/AppImage/appimagetool/releases/download/1.9.1/appimagetool-x86_64.AppImage "$stage/tool" ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0
    fetch https://github.com/AppImage/type2-runtime/releases/download/20251108/runtime-x86_64 "$stage/runtime" 2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d
    fetch https://raw.githubusercontent.com/AppImage/type2-runtime/dd6cebedcbddde9c82f89b011e8e1d40b6e43868/LICENSE "$app/LICENSE.AppImage" aa154fc9070614bbe7921f89db11efd1dba7a1f3a41685958110e2230f9c0ca1
    fetch https://raw.githubusercontent.com/libfuse/libfuse/fuse-3.15.0/LGPL2.txt "$app/LICENSE.libfuse" dc626520dcd53a22f727af3ee42c770e56c97a64fe3adb063799d8ab032fe551
    chmod +x "$stage/tool"
    ARCH=x86_64 "$stage/tool" --appimage-extract-and-run --runtime-file "$stage/runtime" "$app" "$image"
    chmod +x "$image"
    (cd "$stage" && "$image" --appimage-extract >/dev/null)
    check_notices "$stage/squashfs-root"
    cmp target/release/securevault "$stage/squashfs-root/AppRun"
    cmp "$app/LICENSE.AppImage" "$stage/squashfs-root/LICENSE.AppImage"
    cmp "$app/LICENSE.libfuse" "$stage/squashfs-root/LICENSE.libfuse"
    ;;
  *) exit 1 ;;
esac
