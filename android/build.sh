#!/usr/bin/env bash
# Build O-link Pad (android/) into a signed APK, without Gradle:
# cargo-ndk for the Rust core, then aapt2, javac, d8, zipalign, apksigner.
#
#   android/build.sh            → android/build/olink-pad.apk
#   android/build.sh install    → also install it on the device adb sees
#
# Needs: ANDROID_HOME (SDK with build-tools and a platform), an NDK under
# $ANDROID_HOME/ndk, rustup target aarch64-linux-android, cargo-ndk, a JDK.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
sdk="${ANDROID_HOME:-$HOME/Android/Sdk}"
bt="$(ls -d "$sdk"/build-tools/* | sort -V | tail -1)"
platform="$(ls -d "$sdk"/platforms/android-* | sort -V | tail -1)"
jar="$platform/android.jar"
export ANDROID_NDK_HOME="${ANDROID_NDK_HOME:-$(ls -d "$sdk"/ndk/* | sort -V | tail -1)}"

out="$here/build"
rm -rf "$out/gen" "$out/classes" "$out/dex" "$out/apk"
mkdir -p "$out/gen" "$out/classes" "$out/dex" "$out/apk/lib/arm64-v8a"

echo "== Rust core"
(cd "$here/core" && cargo ndk -t arm64-v8a -P 29 build --release)
cp "$here/core/target/aarch64-linux-android/release/libolinkpad.so" "$out/apk/lib/arm64-v8a/"

echo "== resources"
"$bt/aapt2" compile --dir "$here/app/res" -o "$out/res.zip"
"$bt/aapt2" link -I "$jar" --manifest "$here/app/AndroidManifest.xml" \
    --java "$out/gen" -o "$out/base.apk" "$out/res.zip"

echo "== java"
find "$here/app/src" "$out/gen" -name '*.java' > "$out/sources.txt"
javac -source 11 -target 11 -Xlint:-options -encoding UTF-8 \
    -classpath "$jar" -d "$out/classes" @"$out/sources.txt"
"$bt/d8" --release --min-api 29 --lib "$jar" --output "$out/dex" \
    $(find "$out/classes" -name '*.class')

echo "== package"
cp "$out/base.apk" "$out/unsigned.apk"
(cd "$out/dex" && zip -q "$out/unsigned.apk" classes.dex)
(cd "$out/apk" && zip -q -r "$out/unsigned.apk" lib)
"$bt/zipalign" -f -p 4 "$out/unsigned.apk" "$out/aligned.apk"

# The same key every build, or Android refuses the update.
ks="${OLINK_KEYSTORE:-$HOME/.android/olink-pad.keystore}"
if [ ! -f "$ks" ]; then
    mkdir -p "$(dirname "$ks")"
    keytool -genkeypair -keystore "$ks" -storepass olinkpad -keypass olinkpad \
        -alias olinkpad -keyalg RSA -keysize 3072 -validity 10000 \
        -dname "CN=O-link Pad" >/dev/null
fi
"$bt/apksigner" sign --ks "$ks" --ks-pass pass:olinkpad --key-pass pass:olinkpad \
    --out "$out/olink-pad.apk" "$out/aligned.apk"
rm -f "$out/olink-pad.apk.idsig"
echo "→ $out/olink-pad.apk ($(du -h "$out/olink-pad.apk" | cut -f1))"

if [ "${1:-}" = install ]; then
    adb install -r "$out/olink-pad.apk"
fi
