#!/bin/sh
# 构建 Cpui Music.app 与 DMG 安装包（ad-hoc 签名，适合本机或可信分发）。
# 依赖：cargo、sips、iconutil、hdiutil、codesign（macOS 自带）。
set -eu

ROOT=$(cd "$(dirname "$0")/.." && pwd)
APP_NAME="Cpui Music"
BUNDLE_ID="com.cpui.music"
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/Cargo.toml" | head -1)
DIST="$ROOT/dist"
APP="$DIST/$APP_NAME.app"

export PATH="$HOME/.cargo/bin:$PATH"
cd "$ROOT"

echo "==> cargo build --release"
cargo build --release

if [ ! -f assets/AppIcon.icns ] || [ assets/AppIcon.png -nt assets/AppIcon.icns ]; then
  echo "==> build AppIcon.icns"
  ICONSET=$(mktemp -d)/AppIcon.iconset
  mkdir -p "$ICONSET"
  for spec in "16 icon_16x16" "32 icon_16x16@2x" "32 icon_32x32" "64 icon_32x32@2x" "128 icon_128x128" "256 icon_128x128@2x" "256 icon_256x256" "512 icon_256x256@2x" "512 icon_512x512" "1024 icon_512x512@2x"; do
    px=${spec%% *}; name=${spec#* }
    sips -z "$px" "$px" assets/AppIcon.png --out "$ICONSET/$name.png" >/dev/null
  done
  iconutil -c icns "$ICONSET" -o assets/AppIcon.icns
  rm -rf "$(dirname "$ICONSET")"
fi

echo "==> assemble $APP"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp target/release/cpui_music "$APP/Contents/MacOS/Cpui Music"
cp packaging/Info.plist "$APP/Contents/Info.plist"
cp assets/AppIcon.icns "$APP/Contents/Resources/AppIcon.icns"
printf 'APPL????' > "$APP/Contents/PkgInfo"
# 更新版本号
/usr/libexec/PlistBuddy -c "Set :CFBundleShortVersionString $VERSION" "$APP/Contents/Info.plist" >/dev/null

echo "==> ad-hoc sign"
codesign --force --deep --sign - "$APP" >/dev/null
codesign --verify --deep --strict "$APP"

echo "==> build DMG"
rm -f "$DIST/Cpui Music-$VERSION.dmg"
STAGE=$(mktemp -d)
cp -R "$APP" "$STAGE/"
ln -s /Applications "$STAGE/Applications"
hdiutil create -volname "$APP_NAME" -srcfolder "$STAGE" -ov -format UDZO "$DIST/Cpui Music-$VERSION.dmg" >/dev/null
rm -rf "$STAGE"

echo "==> done"
ls -lh "$APP" "$DIST/Cpui Music-$VERSION.dmg"
