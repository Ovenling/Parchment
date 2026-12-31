#!/usr/bin/env bash
# Build a single-ABI local APK or an unsigned two-ABI APK for release signing.
set -euo pipefail
shopt -s globstar nullglob

usage() {
    echo "Usage: $0 [arm64-v8a|x86_64|--unsigned]" >&2
    exit 2
}
(( $# <= 1 )) || usage
mode=${1-arm64-v8a}
case "$mode" in
    --unsigned) abis=(arm64-v8a x86_64) ;;
    arm64-v8a|x86_64) abis=("$mode") ;;
    *) usage ;;
esac

root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
CARGO_TARGET_DIR=$(realpath -m -- "${CARGO_TARGET_DIR:-$root/target}")
export CARGO_TARGET_DIR
export CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-6}
cd "$root"

versions=$(python3 - <<'PY'
import json
import os
from pathlib import Path
import re
import tomllib

version = tomllib.loads(Path("Cargo.toml").read_text())["workspace"]["package"]["version"]
code = json.loads(Path(".github/release.json").read_text())["android"]["versionCode"]
if not re.fullmatch(r"(?:0|[1-9][0-9]*)(?:\.(?:0|[1-9][0-9]*)){2}", version):
    raise SystemExit("Expected a numeric Cargo workspace version X.Y.Z")
if type(code) is not int or not 1 <= code <= 2_100_000_000:
    raise SystemExit("Expected a positive integer android.versionCode up to 2100000000")
for key, expected in (("VERSION", version), ("VERSION_CODE", str(code))):
    if os.environ.get(key, expected) != expected:
        raise SystemExit(f"{key} must match the checked-in value {expected}")
print(version, code)
PY
)
read -r version code <<< "$versions"

: "${ANDROID_HOME:?Set ANDROID_HOME to the Android SDK}"
: "${JAVA_HOME:?Set JAVA_HOME to JDK 17}"
if [[ $mode == --unsigned ]]; then
    ndk=30.0.14904198
    ANDROID_NDK_ROOT=${ANDROID_NDK_ROOT:-"$ANDROID_HOME/ndk/$ndk"}
    # The SDK manager identifies preview NDKs by their base revision.
    if ! grep -Fxq -e "Pkg.BaseRevision = $ndk" -e "Pkg.Revision = $ndk" "$ANDROID_NDK_ROOT/source.properties"; then
        echo "Unsigned builds require Android NDK $ndk" >&2
        exit 1
    fi
elif [[ -z ${ANDROID_NDK_ROOT:-} ]]; then
    ANDROID_NDK_ROOT=$(printf '%s\n' "$ANDROID_HOME"/ndk/[0-9]* | sort -V | tail -n 1)
fi
export ANDROID_NDK_ROOT
tools="$ANDROID_HOME/build-tools/36.1.0"
jar="$ANDROID_HOME/platforms/android-36/android.jar"
llvm="$ANDROID_NDK_ROOT/toolchains/llvm/prebuilt/linux-x86_64/bin"
declare -A targets=([arm64-v8a]=aarch64-linux-android [x86_64]=x86_64-linux-android)
inputs=("$tools"/{aapt2,d8,zipalign,core-lambda-stubs.jar} "$jar"
    "$JAVA_HOME/bin/javac" "$llvm"/{llvm-ar,llvm-strip,llvm-readelf})
d8_flags=()
if [[ $mode == --unsigned ]]; then
    d8_flags+=(--release)
else
    inputs+=("$tools/apksigner" "$JAVA_HOME/bin/keytool")
fi
for abi in "${abis[@]}"; do
    inputs+=("$llvm/${targets[$abi]}28-clang" "$llvm/${targets[$abi]}28-clang++")
done
for file in "${inputs[@]}"; do
    if [[ ! -f "$file" ]]; then
        echo "Missing Android build input: $file" >&2
        exit 1
    fi
done
export ANDROID_NDK_HOME="$ANDROID_NDK_ROOT"
export PATH="$JAVA_HOME/bin:$llvm:$PATH"

out="$CARGO_TARGET_DIR/android"
mkdir -p "$out"
stage=$(mktemp -d "$out/.build-${mode#--}.XXXXXXXX")
trap 'rm -rf -- "$stage"' EXIT
for abi in "${abis[@]}"; do
    target=${targets[$abi]}
    clang="$llvm/${target}28-clang"
    prefix=${target//-/_}
    export "CC_$prefix=$clang" "CXX_$prefix=$clang++" "AR_$prefix=$llvm/llvm-ar"
    export "CARGO_TARGET_${prefix^^}_LINKER=$clang"
    cargo rustc --locked --profile android -p parchment --lib --crate-type cdylib --target "$target" -- \
        -C link-arg=-Wl,-z,max-page-size=16384
    mkdir -p "$stage/lib/$abi"
    "$llvm/llvm-strip" --strip-unneeded -o "$stage/lib/$abi/libparchment.so" \
        "$CARGO_TARGET_DIR/$target/android/libparchment.so"
done

mkdir -p "$stage"/{classes,dex,generated,res/drawable}
cp assets/icons/256x256/ing.ovenl.parchment.png "$stage/res/drawable/ic_launcher.png"
"$tools/aapt2" compile --dir "$stage/res" -o "$stage/resources.zip"
"$tools/aapt2" link -o "$stage/base.apk" -I "$jar" --manifest android/AndroidManifest.xml \
    --min-sdk-version 28 --target-sdk-version 36 --version-code "$code" --version-name "$version" \
    --java "$stage/generated" "$stage/resources.zip"

# The SDK provides Java 8 lambda stubs separately from android.jar.
"$JAVA_HOME/bin/javac" -encoding UTF-8 -source 8 -target 8 \
    -bootclasspath "$jar:$tools/core-lambda-stubs.jar" -d "$stage/classes" \
    android/src/**/*.java "$stage"/generated/**/*.java
bash "$tools/d8" "${d8_flags[@]}" --min-api 28 --lib "$jar" --output "$stage/dex" "$stage"/classes/**/*.class

# Android maps uncompressed libraries directly from the APK. Both the ELF
# load segments and the archive entries must support 16 KiB pages.
python3 - "$stage" "${abis[@]}" <<'PY'
from pathlib import Path
import subprocess
import sys
from zipfile import ZIP_STORED, ZipFile

stage = Path(sys.argv[1])
with ZipFile(stage / "base.apk", "a", compression=ZIP_STORED) as apk:
    apk.write(stage / "dex/classes.dex", "classes.dex")
    for abi in sys.argv[2:]:
        path = stage / "lib" / abi / "libparchment.so"
        headers = subprocess.check_output(["llvm-readelf", "-lW", path], text=True)
        alignments = [int(row.split()[-1], 0) for row in headers.splitlines()
                      if row.lstrip().startswith("LOAD ")]
        if not alignments or any(n < 16384 or n % 16384 for n in alignments):
            raise SystemExit(f"Invalid 16 KiB ELF alignment for {abi}: {alignments}")
        apk.write(path, path.relative_to(stage))
PY
"$tools/zipalign" -P 16 -f 4 "$stage/base.apk" "$stage/aligned.apk"

apk="$out/parchment-${mode#--}.apk"
if [[ $mode == --unsigned ]]; then
    "$tools/zipalign" -c -P 16 4 "$stage/aligned.apk"
    mv -f -- "$stage/aligned.apk" "$apk"
    printf '%s\n' "$apk"
    exit 0
fi

# Both ABIs use the same local debug identity. Publish a new key atomically
# so simultaneous first builds never overwrite each other's keystore.
key=${PARCHMENT_ANDROID_KEYSTORE:-"$out/debug.keystore"}
if [[ -n ${PARCHMENT_ANDROID_KEYSTORE:-} && ! -f "$key" ]]; then
    echo "Missing signing key: $key" >&2
    exit 1
fi
if [[ ! -f "$key" ]]; then
    (umask 077
     "$JAVA_HOME/bin/keytool" -genkeypair -keystore "$stage/debug.keystore" \
         -alias androiddebugkey -storepass android -keypass android -keyalg RSA \
         -keysize 2048 -validity 10000 -dname "CN=Android Debug,O=Android,C=US")
    ln "$stage/debug.keystore" "$key" || [[ -f "$key" ]]
fi
bash "$tools/apksigner" sign --ks "$key" --ks-key-alias androiddebugkey \
    --ks-pass pass:android --key-pass pass:android --v4-signing-enabled false \
    --out "$stage/signed.apk" "$stage/aligned.apk"
bash "$tools/apksigner" verify --verbose "$stage/signed.apk"
"$tools/zipalign" -c -P 16 4 "$stage/signed.apk"
mv -f -- "$stage/signed.apk" "$apk"
printf '%s\n' "$apk"
