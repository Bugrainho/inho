#!/bin/sh
# Derlenmiş programdan INHO.app klasörü hazırlar: ./bundle.sh <program> <hedef klasör> <iPhoneOS|iPhoneSimulator>
set -eu
rm -rf "$2/INHO.app"; mkdir -p "$2/INHO.app"
cp "$1" "$2/INHO.app/inho"; chmod +x "$2/INHO.app/inho"
cp ios/Info.plist assets/AppIcon60x60@2x.png assets/AppIcon60x60@3x.png "$2/INHO.app/"
printf 'APPL????' > "$2/INHO.app/PkgInfo"
/usr/libexec/PlistBuddy -c "Add :CFBundleSupportedPlatforms array" -c "Add :CFBundleSupportedPlatforms:0 string $3" "$2/INHO.app/Info.plist"
if [ "$3" = iPhoneOS ]; then plutil -convert binary1 "$2/INHO.app/Info.plist"; fi
