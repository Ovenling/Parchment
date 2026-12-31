#!/usr/bin/env bash
# Stage only package-owned files. Background sync is opt-in for each user.
set -euo pipefail
root=${1:?missing staging root}
app=ing.ovenl.parchment
doc="$root/usr/share/doc/parchment"
install -Dm755 -t "$root/usr/bin" target/release/{parchment,parchmentd}
install -Dm644 packaging/systemd/parchmentd.service "$root/usr/lib/systemd/user/parchmentd.service"
install -Dm644 packaging/desktop/"$app.desktop" "$root/usr/share/applications/$app.desktop"
install -Dm644 assets/parchment.svg "$root/usr/share/icons/hicolor/scalable/apps/$app.svg"
for icon in assets/icons/*x*/"$app.png"; do
    size=$(basename "$(dirname "$icon")")
    install -Dm644 "$icon" "$root/usr/share/icons/hicolor/$size/apps/$app.png"
done

install -Dm644 LICENSE "$doc/copyright"
install -Dm644 README.md "$doc/README.md"
notices="$doc/licenses"
install -Dm644 -t "$notices" assets/fonts/*.txt assets/licenses/libfido2.txt
install -Dm644 -t "$notices" assets/licenses/linux/*.txt
install -Dm644 -t "$notices/icon-catalog" assets/icon-catalog/*.txt
install -Dm644 assets/licenses/rust/notices.json.gz "$notices/rust-notices.json.gz"
install -Dm644 assets/lucide/LICENSE "$notices/Lucide.txt"
install -Dm644 vendor/smithay-clipboard/LICENSE "$notices/smithay-clipboard.txt"
install -Dm644 assets/syntax/ACKNOWLEDGEMENTS.txt "$notices/Syntax.txt"
python3 -c 'import json, sys; print(json.load(sys.stdin)["text"])' \
    < assets/licenses/rust/sqlcipher.json > "$notices/SQLCipher.txt"
