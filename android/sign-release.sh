#!/usr/bin/env bash
# Called by the isolated Android signing job. Never fall back to a debug key.
set +x
set -euo pipefail
if (( $# != 4 )); then
    echo "Usage: $0 UNSIGNED_APK SIGNED_APK VERSION VERSION_CODE" >&2
    exit 2
fi
unsigned=$1 output=$2 version=$3 code=$4
if [[ ! ${PARCHMENT_SIGNER_SHA256:-} =~ ^[0-9a-f]{64}$ ]]; then
    echo 'Set android.signerSha256 in .github/release.json before signing' >&2
    exit 1
fi
: "${PARCHMENT_KEYSTORE_BASE64:?Missing PARCHMENT_KEYSTORE_BASE64}"
: "${PARCHMENT_KEYSTORE_PASSWORD:?Missing PARCHMENT_KEYSTORE_PASSWORD}"
export -n PARCHMENT_KEYSTORE_BASE64 PARCHMENT_KEYSTORE_PASSWORD
tools="${ANDROID_HOME:?Set ANDROID_HOME}/build-tools/36.1.0"
check="$(dirname -- "$0")/check-release.sh"
export LC_ALL=C
test ! -e "$output" && test ! -L "$output" || { echo 'Refusing to overwrite an APK' >&2; exit 1; }
bash "$check" "$unsigned" "$version" "$code"
if bash "$tools/apksigner" verify "$unsigned" >/dev/null 2>&1; then
    echo 'Expected an unsigned release candidate' >&2
    exit 1
fi

umask 077
stage=$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/parchment-sign.XXXXXXXX")
trap 'rm -rf -- "$stage"' EXIT
printf '%s' "$PARCHMENT_KEYSTORE_BASE64" | base64 --decode > "$stage/release.p12"
unset PARCHMENT_KEYSTORE_BASE64
# Check the selected certificate before using its private key.
export PARCHMENT_KEYSTORE_PASSWORD
keytool -exportcert -keystore "$stage/release.p12" -storetype PKCS12 -alias parchment \
    -storepass:env PARCHMENT_KEYSTORE_PASSWORD -file "$stage/cert.der"
expected=$(sha256sum "$stage/cert.der")
if [[ ${expected%% *} != "$PARCHMENT_SIGNER_SHA256" ]]; then
    echo 'Keystore certificate differs from the pinned Parchment release signer' >&2
    exit 1
fi
bash "$tools/apksigner" sign --ks "$stage/release.p12" --ks-type PKCS12 --ks-key-alias parchment \
    --ks-pass env:PARCHMENT_KEYSTORE_PASSWORD --key-pass env:PARCHMENT_KEYSTORE_PASSWORD \
    --v1-signing-enabled false --v2-signing-enabled false --v3-signing-enabled true \
    --v4-signing-enabled false --out "$stage/signed.apk" "$unsigned"
unset PARCHMENT_KEYSTORE_PASSWORD
rm -f -- "$stage/release.p12"

verification=$(bash "$tools/apksigner" verify --verbose --print-certs -Werr "$stage/signed.apk")
grep -Fx 'Verified using v3 scheme (APK Signature Scheme v3): true' <<< "$verification"
grep -Fx 'Number of signers: 1' <<< "$verification"
actual=$(sed -n 's/^Signer #1 certificate SHA-256 digest: //p' <<< "$verification")
if [[ $actual != "$PARCHMENT_SIGNER_SHA256" ]]; then
    echo 'Signed APK certificate differs from the pinned Parchment release signer' >&2
    exit 1
fi
bash "$check" "$stage/signed.apk" "$version" "$code"
install -m644 "$stage/signed.apk" "$output"
