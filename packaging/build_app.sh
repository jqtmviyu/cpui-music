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

# 优先用环境变量指定的签名身份；未指定时本机若有「Cpui Music Local Codesign」自签名证书则用它签名。
# 该证书固定在钥匙串中，指定要求（DR）只绑定证书公钥而非二进制哈希，更新版本后 macOS 权限授权依然有效；
# GitHub Actions 等没有该证书的环境自动回退 ad-hoc 签名。
SIGN_IDENTITY="${CPUI_SIGN_IDENTITY:-}"
if [ -z "$SIGN_IDENTITY" ] && security find-identity -v -p codesigning | grep -q '"Cpui Music Local Codesign"'; then
  SIGN_IDENTITY="Cpui Music Local Codesign"
fi

if [ -n "$SIGN_IDENTITY" ]; then
  echo "==> sign with identity: $SIGN_IDENTITY"
  codesign --force --sign "$SIGN_IDENTITY" --timestamp=none "$APP" >/dev/null
else
  echo "==> ad-hoc sign"
  codesign --force --sign - "$APP" >/dev/null
fi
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
