#!/usr/bin/env bash
# Validate the universal APK both before and after release signing.
set -euo pipefail
if (( $# != 3 )); then
    echo "Usage: $0 APK VERSION VERSION_CODE" >&2
    exit 2
fi
apk=$1 version=$2 code=$3
tools="${ANDROID_HOME:?Set ANDROID_HOME}/build-tools/36.1.0"
test -s "$apk"
badging=$("$tools/aapt2" dump badging "$apk")
if [[ $badging != "package: name='ing.ovenl.parchment' versionCode='$code' versionName='$version'"* ]]; then
    echo "Unexpected Parchment application ID, version name or version code" >&2
    exit 1
fi
if grep -q '^application-debuggable' <<< "$badging"; then
    echo 'Refusing a debuggable release APK' >&2
    exit 1
fi
grep -Fxq "minSdkVersion:'28'" <<< "$badging"
grep -Fxq "targetSdkVersion:'36'" <<< "$badging"
grep -Fq "launchable-activity: name='ing.ovenl.parchment.ParchmentActivity'" <<< "$badging"

python3 - "$apk" <<'PY'
from pathlib import Path
import sys
from zipfile import ZIP_STORED, ZipFile

# Check actual ELF machine IDs in addition to the ABI directory names.
machines = {"arm64-v8a": 183, "x86_64": 62}
with ZipFile(Path(sys.argv[1])) as apk:
    names = apk.namelist()
    if len(set(names)) != len(names) or "classes.dex" not in names or apk.testzip():
        raise SystemExit("Duplicate, missing or corrupt APK entries")
    if {n for n in names if n.startswith("lib/")} != {f"lib/{abi}/libparchment.so" for abi in machines}:
        raise SystemExit("Expected exactly the ARM64 and x86-64 Parchment libraries")
    for abi, machine in machines.items():
        info = apk.getinfo(f"lib/{abi}/libparchment.so")
        with apk.open(info) as f:
            header = f.read(20)
        if (info.compress_type != ZIP_STORED or header[:6] != b"\x7fELF\x02\x01"
                or int.from_bytes(header[18:20], "little") != machine):
            raise SystemExit(f"Invalid or compressed library for {abi}")
PY
"$tools/zipalign" -c -P 16 4 "$apk"
printf 'Verified Parchment %s (%s), ARM64 and x86-64, 16 KiB APK alignment\n' "$version" "$code"
