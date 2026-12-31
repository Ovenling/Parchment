# Parchment release packages

Download the package for your device from [GitHub Releases](https://github.com/Ovenling/Parchment/releases).
While the repository is private, sign in with an account that has access.
Each version has one immutable release with two DEBs, two RPMs,
a Windows installer and a signed Android APK. The four other assets are
the source archive, `source.spdx.json`, `release-manifest.json` and `SHA256SUMS`.

## Verify a download

With [GitHub CLI](https://cli.github.com/manual/gh_release_verify-asset)
signed in, check the release attestation and the downloaded file. Replace the
example tag and filename with the version and package you selected.

```sh
gh release verify v0.1.0 --repo Ovenling/Parchment
gh release verify-asset v0.1.0 ./Parchment-0.1.0-x64-setup.exe --repo Ovenling/Parchment
```

You can also compare the SHA-256 of one file with its entry in `SHA256SUMS`
from the same release. If you downloaded all 11 assets, run
`sha256sum --check --strict SHA256SUMS` in their directory to check all ten entries.

## Android release signing

The Android artifact is one `parchment-VERSION.apk` for ARM64 phones and
x86-64 emulators. It contains `ing.ovenl.parchment`, requires Android 9 or
later and supports 16 KiB pages. Version 0.1.0 uses Android version code 1.
[Android blocks downgrades](https://developer.android.com/studio/publish/versioning)
from builds with a higher code. An in-place update also requires a compatible
signing identity. **Back up each workspace** before removing an existing
installation. Removing the old app erases its private data and device credentials.

### Create the signing key once

Use a dedicated Parchment key for the APKs distributed through GitHub.
Keep an encrypted backup of the keystore and retain its password in a
password manager. Losing the key can prevent future updates. See
[Android app signing](https://developer.android.com/studio/publish/app-signing).

Use Bash with JDK 17. From a development checkout,
`devenv --profile android shell` supplies `keytool`. The following example
keeps the private file outside the repository. Choose a strong, unique
password at the prompt. Use the same password for the key and the PKCS#12
store. The signing script expects the alias `parchment`.

```bash
umask 077
ks="$HOME/.local/share/ovenling/signing/parchment/release.p12"
mkdir -p "$(dirname "$ks")"
if [[ -e "$ks" ]]; then
    echo "A keystore already exists at $ks. Check it before proceeding." >&2
else
    keytool -genkeypair -storetype PKCS12 -keystore "$ks" -alias parchment \
        -keyalg RSA -keysize 4096 -validity 12000 -dname "CN=Parchment, O=Ovenling"
fi
```

### Configure the public certificate fingerprint

In the same shell, print the SHA-256 of the public certificate in DER form.

```bash
set -o pipefail
if digest=$(keytool -exportcert -storetype PKCS12 -keystore "$ks" -alias parchment | sha256sum); then
    printf '%s\n' "${digest%% *}"
fi
```

Compare the 64 lowercase hex digits with `android.signerSha256` in
[`.github/release.json`](../.github/release.json). If they differ, stop and
check that you selected the original signing key. Keep the keystore, its
Base64 representation and the password out of Git.

### Set the two repository secrets

With GitHub CLI signed in to an account that manages the private repository,
run these commands in the same shell. Enter the keystore password at the
second prompt. Base64 is a transport encoding and must stay secret.

```bash
base64 -w 0 "$ks" | gh secret set PARCHMENT_KEYSTORE_BASE64 --repo Ovenling/Parchment
gh secret set PARCHMENT_KEYSTORE_PASSWORD --repo Ovenling/Parchment
```

The release job reads these two [repository secrets](https://docs.github.com/en/actions/how-tos/write-workflows/choose-what-workflows-do/use-secrets)
only in the signing step. Before each update, increase `android.versionCode`
in the release configuration and set the Cargo workspace version to match
the new tag without its leading `v`. Both architectures use the same code.

### Verify a build

The build job stages an `android-unsigned` artifact and passes its SHA-256
to a separate signing job. An unset fingerprint stops signing before the
secret-bearing step. No debug key is used on this path. The signing job checks
the candidate digest, application ID, version, SDK levels, launcher,
debuggable flag, native libraries and alignment. It checks the selected
certificate before signing, then verifies the APK's v3 signature, signer
count, fingerprint and final contents. Release assembly requires the
verified APK and records its digest and certificate fingerprint in the
manifest. Individual build artifacts remain available if signing fails.

To verify a downloaded release with Android Build Tools 36.1.0, run
`apksigner verify --verbose --print-certs parchment-VERSION.apk`. Compare
the certificate SHA-256 with the pinned fingerprint and the APK SHA-256
with the corresponding entry in `SHA256SUMS`.

## Windows 11 x64

Download the unsigned per-user installer `Parchment-VERSION-x64-setup.exe`
and `SHA256SUMS` from the same release. For example, verify the 0.1.0
installer in PowerShell before running it.

```powershell
$file = 'Parchment-0.1.0-x64-setup.exe'
$sha = (Get-FileHash -Algorithm SHA256 -LiteralPath $file).Hash.ToLowerInvariant()
if ((Get-Content -LiteralPath SHA256SUMS) -notcontains "$sha  $file") {
    throw 'Installer checksum mismatch'
}
```

Windows may warn about the unsigned installer.
See [Windows installation and background sync](../README.md#windows) for
shortcuts, automatic startup, removal and local builds.

## Choose a Linux package

Choose the x86-64 package for your distribution and version. The filenames
below use Parchment 0.1.0 as an example.

| Distribution | File | Install or upgrade |
| --- | --- | --- |
| Debian 13 | `parchment_0.1.0-1-debian13_amd64.deb` | `sudo apt install ./parchment_0.1.0-1-debian13_amd64.deb` |
| Ubuntu 26.04 | `parchment_0.1.0-1-ubuntu2604_amd64.deb` | `sudo apt install ./parchment_0.1.0-1-ubuntu2604_amd64.deb` |
| Fedora 44 | `parchment-0.1.0-1.fc44.x86_64.rpm` | `sudo dnf install ./parchment-0.1.0-1.fc44.x86_64.rpm` |
| Fedora 45 | `parchment-0.1.0-1.fc45.x86_64.rpm` | `sudo dnf install ./parchment-0.1.0-1.fc45.x86_64.rpm` |

[Verify the package](#verify-a-download) before installation. The manifest records
the source revision, target container digests and package hashes. The RPM is unsigned.

Nix users
can install the flake directly or use the [NixOS and Home Manager
modules](../README.md#background-lan-sync-on-linux).

## Use and remove on Linux

Open **Parchment** from the desktop menu or run `parchment`. Right-click
the launcher for **Quick capture**, or run `parchment --capture`. Each user
keeps their own workspaces, preferences and keys. Keyring features require
a running Secret Service.

The [global Quick capture shortcut](../README.md#global-quick-capture-shortcut)
starts unbound. Setting it or opening Parchment with a binding starts the
shortcut listener. You can also run `parchmentd --shortcuts` on Linux
without enabling LAN sync.

The package installs `parchmentd.service` as a user unit and leaves it
disabled. For background LAN synchronization, enable **Settings → LAN sync
→ Sync in background** in each desired workspace and run the following
from the signed-in account.

```sh
systemctl --user daemon-reload
systemctl --user enable --now parchmentd.service
systemctl --user status parchmentd.service
```

The daemon waits for registered workspaces. The package does not configure
the firewall. After upgrading, reopen Parchment and restart an active
daemon with `systemctl --user try-restart parchmentd.service`.

Before removal, close Parchment. Each user who enabled synchronization
should run `systemctl --user disable --now parchmentd.service`. Then run
`sudo apt remove parchment` on Debian or Ubuntu, or `sudo dnf remove parchment`
on Fedora. The package manager leaves user data in place.

## Build and verify

Keep [immutable releases](https://docs.github.com/en/code-security/supply-chain-security/understanding-your-software-supply-chain/immutable-releases)
enabled in the repository settings and restrict version tag creation to trusted
maintainers. Before tagging, check the [Android signing configuration](#android-release-signing)
and increase the Android version code for each update. Push a tag such as
`v0.1.0` to start [the release workflow](../.github/workflows/release.yml).
The tag must match `v` followed by the exact three-part Cargo workspace version.

Cachix is optional. Set the Actions variable `CACHIX_CACHE` to the cache
name to use it before the Nix flake check and build. For a private cache,
set the Actions secret `CACHIX_READ_TOKEN` to a read-only token. Set
`CACHIX_AUTH_TOKEN` to a write token to upload and pin the Nix
outputs after the tag build. Cache failures do not block the release.

All jobs use the same commit. Assembly waits for the Nix build, all four Linux
packages, the tested Windows installer and the verified signed APK. The
Windows and Android jobs pass their SHA-256 digests separately from
the tested files. Assembly verifies each digest and produces one
`release-assets` artifact and passes the SHA-256 of its checksum list
separately to the publisher. Public repositories also generate build provenance
attestations during assembly.

The publish job uses the built-in `GITHUB_TOKEN` with `contents: write` for
the release and `attestations: read` for verification. It checks the files,
manifest, run ID and tag before creating or resuming a draft. It verifies the complete
set of uploaded files and their digests before publishing. After publication it
checks GitHub's immutable flag, the tag, the assets and the release attestation.
The repository setting enforces immutability at publication.

If an upload stops, rerun only the failed publish job from the same run to reuse
the original files. The publisher uploads missing files and refuses conflicting,
incomplete or unexpected uploads. Inspect a conflicting draft before retrying.
If publication succeeded but a later check failed, [verify the published release](#verify-a-download).
The workflow refuses to replace a published release. Corrections require a new version.

### Windows checks

The Ubuntu build cross-compiles both executables for x86-64 with the
Windows GNU toolchain and packages them with NSIS. Cargo supplies the
version for the binaries, installer, uninstall entry and filename. The
build checks the Windows license inventory and records the imported DLLs
and the installer SHA-256.

The Windows runner verifies system libraries and the transferred checksum.
It installs silently, checks both executable versions, desktop and Start menu
shortcuts, starts both commands, checks single-instance sync in the user
session and verifies that reinstallation restores missing login sync. It removes
the application and verifies that user data survives. Only the tested
installer is passed on for assembly. The manifest records its version,
architecture, commit and SHA-256. The candidate artifact is temporary.

For interactive testing, use a **fresh, disposable Windows account** with
64-bit PowerShell, a signed-in graphical desktop and the installer. Run this command
from the repository root.

```powershell
.\packaging\windows\check-installer.ps1 -Installer .\Parchment-0.1.0-x64-setup.exe -Version 0.1.0 -CheckGui
```

`-CheckGui` opens Quick capture and the full editor on the same workspace,
checks that setup refuses to replace a running editor and verifies that
silent uninstallation preserves the workspace. The hosted test omits this switch.
The script refuses an existing installation or profile. It leaves the test
profile in place to verify preservation. Use a fresh account for another run.
These checks exercise the sync process lifecycle without pairing devices.

### Linux checks

Each native job builds in a disposable image, vendors the locked crates and
uses Cargo's frozen mode for compilation and tests. The packages use the
SQLCipher source from the locked `libsqlite3-sys` crate for a consistent
SQLite API and FTS5 support, linking the distribution's OpenSSL. The native
build checks the embedded license inventory, desktop entry, workspace
storage, encryption and sync. A second clean container installs the package,
checks dependencies, exercises the daemon's lock and opens a workspace under
Xvfb as an unprivileged user. It then removes the package and verifies that
the workspace and sync state remain intact.

To reproduce one job locally, run the following from a committed checkout
with Docker and an empty, absolute directory in `work`. Set `target`,
`format` and `image` from the table below. Each run needs its own directory.

| target | format | image |
| --- | --- | --- |
| debian13 | deb | debian:13 |
| ubuntu2604 | deb | ubuntu:26.04 |
| fedora44 | rpm | fedora:44 |
| fedora45 | rpm | fedora:45 |

```sh
target=debian13
format=deb
image=debian:13
version=$(python3 -c 'import tomllib; print(tomllib.load(open("Cargo.toml","rb"))["workspace"]["package"]["version"])')
mkdir "${work:?}/build" "$work/check" "$work/out"
git archive HEAD | tar -x -C "$work/build"
git archive HEAD | tar -x -C "$work/check"
docker pull --platform linux/amd64 "$image"
id=$(docker image inspect --format '{{.Id}}' "$image")
docker run --rm --platform linux/amd64 -w /job/source \
  -v "$work/build:/job/source" -v "$work/out:/job/out" \
  -e SOURCE_DATE_EPOCH="$(git show -s --format=%ct HEAD)" "$id" \
  bash packaging/build-native.sh "$format" "$version" "$target" /job/out
docker run --rm --platform linux/amd64 -w /job/source \
  -v "$work/check:/job/source:ro" -v "$work/out:/job/out:ro" "$id" \
  bash packaging/check-native.sh "$format" "$version" "$target" /job/out
```

Local DEB filenames use `+` before the distribution name. Assembly changes
that character to `-` for GitHub asset names. The internal package version
is unchanged. Assembly requires the four verified native packages, the
tested Windows installer, signed Android APK, Nix build
metadata and an SPDX source inventory. It adds the source archive, `release-manifest.json` and
`SHA256SUMS`.
