#!/usr/bin/env python3
"""Collect Parchment's Cargo notices from the local, locked sources.

Run with Python 3 and Cargo after fetching dependencies. Include build scripts
and proc macros because some generate code that is compiled into Parchment.
The license field records the terms selected for this distribution.
Defaults to the Linux workspace. Use --android for the ARM64 and x86_64 app or --windows for x64.
Use --check to compare the embedded notices with the current dependency tree.
"""

import argparse
import gzip
import io
import json
from pathlib import Path
import re
import subprocess
import textwrap
import xml.etree.ElementTree as ET

ROOT = Path(__file__).resolve().parents[1]
DIRECTORY = ROOT / "assets/licenses/rust"
NOTICE = re.compile(
    r"^(?:licen[cs]e|notice|authors|credits|copyright|copying|unlicense|attribution|acknowledg)",
    re.IGNORECASE,
)
ALTERNATIVE = re.compile(
    r"LICENSE-(?:APACHE2?|APACHE-2\.0_WITH_LLVM-exception|ZLIB|ISC|BSD|0BSD)(?:\.txt|\.md)?",
    re.IGNORECASE,
)


# Keep these decisions specific to the reviewed packages. An unfamiliar
# alternative should remain visible until a distribution choice is made.
APACHE_CHOICES = {
    "moxcms": ("BSD-3-Clause", "LICENSE.md"),
    "pxfm": ("BSD-3-Clause", "LICENSE.md"),
    "ryu": ("BSL-1.0", "LICENSE-BOOST"),
    "self_cell": ("GPL-2.0-only", "LICENSE-GPLv2"),
}


def selected_license(declaration, name):
    """Apply distribution choices to alternatives in the same OR group."""
    # Cargo's legacy slash syntax also means OR. Limit replacement to the
    # expression shapes in Cargo.lock, leaving AND and WITH terms intact.
    if not declaration:
        return "See license file"
    # brotli-decompressor ships the BSD-3-Clause notice in LICENSE.
    if name == "brotli-decompressor" and declaration == "BSD-3-Clause/MIT":
        return "BSD-3-Clause"
    if not any(token in declaration for token in ("(", ")", " AND ")):
        choices = set(re.split(r" OR |\s*/\s*", declaration))
        if "MIT" in choices and choices.intersection({"Apache-2.0", "Unlicense", "BSD-3-Clause"}):
            return "MIT"
        if name in APACHE_CHOICES and choices == {"Apache-2.0", APACHE_CHOICES[name][0]}:
            return "Apache-2.0"
    # unicode-ident, unicode-properties and encoding_rs also ship data under
    # mandatory separate terms. An AND never becomes a choice of licenses.
    return re.sub(
        r"^\((?:MIT OR Apache-2\.0|Apache-2\.0 OR MIT)\) AND ", "MIT AND ", declaration
    )


def cargo(*args):
    return subprocess.check_output(
        ["cargo", *args, "--offline", "--locked"], cwd=ROOT, encoding="utf-8"
    )


def dependencies(target):
    # Metadata includes optional crates that Cargo never builds. Use the actual
    # target feature graph. The Android app does not include parchmentd.
    scope = ["-p", "parchment"] if target.endswith("-android") else ["--workspace"]
    rows = cargo(
        "tree", *scope, "--target", target, "--edges", "normal,build",
        "--prefix", "none", "--format", "{p}",
    )
    included = set()
    for row in rows.splitlines():
        if not row.strip():  # Cargo separates workspace members with blank lines.
            continue
        name, version, *_ = row.split()
        included.add((name, version.removeprefix("v")))
    metadata = json.loads(
        cargo("metadata", "--filter-platform", target, "--format-version", "1")
    )
    packages = {}
    for package in metadata["packages"]:
        key = (package["name"], package["version"])
        if key not in included:
            continue
        if key in packages:
            raise ValueError(f"Multiple Cargo sources for {key}")
        packages[key] = package
    if included != packages.keys():
        raise ValueError(f"Missing packages in Cargo metadata: {included - packages.keys()}")
    workspace = set(metadata["workspace_members"])
    return [p for _, p in sorted(packages.items()) if p["id"] not in workspace]


def supplement(package, root, roots):
    """Some published crates omit license files kept at the workspace root."""
    name = package["name"]
    license_id = package["license"]
    if name in {"ovenling-shortcut-editor", "ovenling-tray"}:
        # Cargo vendor flattens the Git workspaces into sibling directories.
        owner = "ovenling-ui" if name == "ovenling-tray" else "ovenling-hotkeys"
        return "", [roots[owner] / "LICENSE"]
    repository = package["repository"] or ""
    upstream = DIRECTORY / "upstream"
    # These files are cached verbatim from the following upstream revisions.
    # dropbox/rust-alloc-no-stdlib@ae42d22078b98549e987d2f03d12df7b984fde47
    if name == "alloc-stdlib" and package["version"] == "0.2.4" and license_id == "BSD-3-Clause":
        return "", [upstream / "rust-alloc-no-stdlib/LICENSE"]
    # jni-rs/jni-rs@5ae9458a4ec44c5318f37ddc7569c1d4ae8a69e7 (jni)
    # jni-rs/jni-rs@33045a124105c939d1e2cbdcb5a39e5d868ffa03 (jni-macros)
    # jni-rs/jni-sys@64d77b7a5f119d7b55b4e2c169a4668067ff59e6 (jni-sys-macros)
    # rust-mobile/ndk@49bbbba16c58ff63cb8a0ad0eca5a9fb7ecaec25 (ndk, ndk-sys)
    # rust-mobile/ndk@10f2ba388fca20f7349996ebae26ccda7a6fda5c (ndk-context)
    android = {
        ("jni", "0.22.4"): "jni-rs",
        ("jni-macros", "0.22.4"): "jni-rs",
        ("jni-sys-macros", "0.4.1"): "jni-sys",
        ("ndk", "0.9.0"): "ndk",
        ("ndk-sys", "0.6.0+11769913"): "ndk",
        ("ndk-context", "0.1.1"): "ndk",
    }.get((name, package["version"]))
    if android and selected_license(license_id, name) == "MIT":
        return "", [upstream / android / "LICENSE-MIT"]
    # clipboard-win@ed27008ae5d1f10cfbb266de039f0fb35fd05a56 declares
    # BSL-1.0 but omits the standard text included in e.g. ryu/LICENSE-BOOST.
    if name == "clipboard-win" and license_id == "BSL-1.0":
        return "Authors: " + ", ".join(package["authors"]), [upstream / "BSL-1.0.txt"]
    # AccessKit/accesskit@f3026222559c7f5f46d8f25cb7404de68eb149f0
    # yasna 0.5.2 refers to the same standard MIT grant in source headers
    # but omits the license file from the published crate.
    if (repository == "https://github.com/AccessKit/accesskit"
            or (name == "yasna" and package["version"] == "0.5.2")):
        copyrights = sorted({
            line.removeprefix("// ")
            for source in (root / "src").rglob("*.rs")
            for line in source.read_text(encoding="utf-8").splitlines()
            if line.startswith("// Copyright")
        })
        choice = selected_license(license_id, name)
        if choice not in {"MIT", "Apache-2.0"}:
            raise ValueError(f"Check the current license for {name}")
        files = [upstream / "accesskit" / ("LICENSE-MIT" if choice == "MIT" else "LICENSE-APACHE")]
        if any("Chromium" in line for line in copyrights):
            files.append(upstream / "accesskit/LICENSE.chromium")
        return "\n".join(copyrights), files
    # emilk/egui@3c6eb8261c3293ad9c7ea1ed58487e038860ebef (eframe 0.37.0)
    if repository.startswith("https://github.com/emilk/egui") and package["version"] == "0.37.0":
        return "", [upstream / "eframe/LICENSE-MIT"]
    # aclysma/profiling@8271551172eb6fa4cba47369aedd93790c623df9
    if name == "profiling" and package["version"] == "1.0.18":
        return "", [upstream / "profiling/LICENSE-MIT"]
    # brendanzab/gl-rs@ea503e8d5fb6d73c6030e6191ce738cd3bf3433e and
    # brendanzab/gl-rs@f150967b1c44ae888e6676f93f639ebc82771bdc (identical license)
    if name in {"gl_generator", "khronos_api"} and license_id == "Apache-2.0":
        source = next(f for f in (root / "lib.rs", root / "src/lib.rs") if f.exists())
        return source.read_text(encoding="utf-8").splitlines()[0].removeprefix("// "), [
            upstream / "gl-rs/LICENSE"
        ]
    # mac 0.1.1 declares MIT/Apache-2.0 in Cargo.toml and README.md but
    # supplies neither file. Use the same standard MIT grant, without a
    # separate copyright line, and credit the author exactly as published.
    if name == "mac" and license_id == "MIT/Apache-2.0":
        return "", [upstream / "accesskit/LICENSE-MIT"]
    # selectors includes an MPL header with a link to the standard text.
    if name == "selectors" and license_id == "MPL-2.0":
        header = (root / "lib.rs").read_text(encoding="utf-8").split("\n\n", 1)[0]
        return header, [upstream / "MPL-2.0.txt"]
    raise ValueError(f"Inspect {name} {package['version']} for missing license files")


def notice(package, roots):
    root = Path(package["manifest_path"]).parent
    # two-face's binary grammar acknowledgements are shipped separately in
    # assets/syntax/ACKNOWLEDGEMENTS.txt as plain text.
    files = sorted(
        f for f in root.rglob("*")
        if NOTICE.match(f.name) and f.suffix != ".bin" and f.is_file()
        # The standalone gallery is a separate package, never part of the application.
        and not (package["name"] == "ovenling-ui" and f.is_relative_to(root / "gallery"))
    )
    if package["license_file"]:
        path = root / package["license_file"]
        if path not in files:
            files.append(path)
    header = ""
    if not any(f.parent == root for f in files):
        header, extra = supplement(package, root, roots)
        files.extend(extra)
    declaration = package["license"]
    selected = selected_license(declaration, package["name"])
    chose_mit = selected != declaration and selected.startswith("MIT")
    chose_apache = selected != declaration and selected == "Apache-2.0"
    parts = [header] if header else []
    credits = set()
    for f in files:
        title = f.relative_to(root).as_posix() if f.is_relative_to(root) else f.name
        text = f.read_text(encoding="utf-8").strip()
        if chose_apache and title == APACHE_CHOICES[package["name"]][1]:
            if title == "LICENSE.md":
                credits.update(line for line in text.splitlines() if line.startswith("Copyright"))
            continue
        if chose_mit:
            # Match the package's alternative licenses only. Nested third-party
            # licenses, notices and copyright files must still be included.
            if ALTERNATIVE.fullmatch(title) or (
                "Unlicense" in declaration and (
                    title == "UNLICENSE" or (
                        title == "COPYING" and text.startswith("This project is dual-licensed under the Unlicense and MIT")
                    )
                )
            ):
                credits.update(re.findall(r"^[ \t]*(Copyright (?:\(c\)|\d|©).*)", text, re.I | re.M))
                continue
            if package["name"] == "chrono" and title == "LICENSE.txt":
                # chrono publishes both texts in one file, with a shared header.
                text, marker, _ = text.partition("\n[2]: <http://www.apache.org/licenses/LICENSE-2.0>")
                if not marker:
                    raise ValueError("Review chrono's combined license file")
            if text == declaration:  # typenum's one-line license selector
                continue
        parts.append(title + "\n\n" + text.strip())
    text = "\n\n".join(parts)
    if chose_mit or chose_apache:
        if chose_mit and "permission is hereby granted" not in text.lower():
            raise ValueError(f"Missing MIT text for {package['name']}")
        if chose_apache and ("Apache License" not in text or "Version 2.0" not in text):
            raise ValueError(f"Missing Apache-2.0 text for {package['name']}")
        # Some notices, e.g. adler2, credit contributors only in a companion file.
        # Account for punctuation and optional (c) signs in parallel notices.
        def normalized(line):
            return re.sub(r"\(c\)|[^\w]+", "", line.lower())

        included = {normalized(line) for line in text.splitlines()}
        extra = sorted(credit for credit in credits if normalized(credit) not in included)
        if extra:
            text = "\n".join(extra) + "\n\n" + text
        preamble = text.lower().partition("permission is hereby granted")[0]
        if (chose_apache and not credits or "copyright" not in preamble) and package["authors"]:
            text = "Authors: " + ", ".join(package["authors"]) + "\n\n" + text
    if selected == "MPL-2.0":
        name, version = package["name"], package["version"]
        text = f"Source: https://static.crates.io/crates/{name}/{name}-{version}.crate\n\n{text}"
    return {
        "name": package["name"],
        "version": package["version"],
        "license": selected,
        "repository": package["repository"] or package["homepage"] or "",
        "text": text,
    }


def package_roots(packages):
    return {p["name"]: Path(p["manifest_path"]).parent for p in packages}


def notices(packages, *, exclude_ids=()):
    roots = package_roots(packages)
    for package in packages:
        if package["id"] not in exclude_ids:
            yield package, notice(package, roots)


def bundled_sqlcipher(packages):
    """Read the version and grant from the locked SQLCipher amalgamation."""
    roots = package_roots(packages)
    sqlcipher = roots["libsqlite3-sys"] / "sqlcipher"
    source = (sqlcipher / "sqlite3.c").read_text(encoding="utf-8")
    cipher = re.search(r"^#define CIPHER_VERSION_NUMBER ([\d.]+)$", source, re.M)[1]
    credits = sorted(set(re.findall(r"^\*\* (Copyright .*ZETETIC LLC)$", source, re.M)))
    return dict(group="Native integration", name="SQLCipher", version=cipher,
                license="BSD-3-Clause", repository=f"https://github.com/sqlcipher/sqlcipher/tree/v{cipher}",
                text="\n".join(credits + [(sqlcipher / "LICENSE").read_text(encoding="utf-8").strip()]))


def bundled_native(packages):
    """Android and Windows bundle OpenSSL in addition to SQLCipher."""
    roots = package_roots(packages)
    openssl = roots["openssl-src"] / "openssl"
    version = dict(re.findall(
        r"^(MAJOR|MINOR|PATCH)=(\d+)$",
        (openssl / "VERSION.dat").read_text(encoding="utf-8"), re.M,
    ))
    ssl = ".".join(version[key] for key in ("MAJOR", "MINOR", "PATCH"))
    return [
        bundled_sqlcipher(packages),
        dict(group="Native integration", name="OpenSSL", version=ssl,
             license="Apache-2.0", repository=f"https://github.com/openssl/openssl/tree/openssl-{ssl}",
             text=(openssl / "LICENSE.txt").read_text(encoding="utf-8").strip()),
    ]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true")
    target = parser.add_mutually_exclusive_group()
    target.add_argument("--android", action="store_true")
    target.add_argument("--windows", action="store_true")
    args = parser.parse_args()
    suffix = "-android" if args.android else "-windows" if args.windows else ""
    output = DIRECTORY / f"notices{suffix}.json.gz"
    if args.android:
        # Share identical notices between ABIs while keeping CPU-specific
        # packages out of the other ABI's license browser.
        arm = dependencies("aarch64-linux-android")
        x86 = dependencies("x86_64-linux-android")
        records = bundled_native(arm)
        arm_ids = {p["id"] for p in arm}
        x86_ids = {p["id"] for p in x86}
        for package, entry in notices(arm):
            if package["id"] not in x86_ids:
                entry["arch"] = "aarch64"
            records.append(entry)
        records.extend(dict(entry, arch="x86_64") for _, entry in notices(x86, exclude_ids=arm_ids))
        count = f"{len(arm)} ARM64 and {len(x86)} x86_64"
    elif args.windows:
        packages = dependencies("x86_64-pc-windows-gnu")
        records = bundled_native(packages) + [entry for _, entry in notices(packages)]
        count = len(packages)
    else:
        packages = dependencies("x86_64-unknown-linux-gnu")
        # DEB/RPM link system OpenSSL and use the SQLCipher in libsqlite3-sys.
        cipher_path = DIRECTORY / "sqlcipher.json"
        cipher = json.dumps(bundled_sqlcipher(packages), ensure_ascii=False, indent=2) + "\n"
        if args.check:
            if not cipher_path.exists() or cipher_path.read_text(encoding="utf-8") != cipher:
                raise SystemExit("Outdated SQLCipher notice. Run tools/collect-rust-licenses.py.")
        else:
            cipher_path.write_text(cipher, encoding="utf-8")
        records = [entry for _, entry in notices(packages)]
        count = len(records)
        hotkeys = next(p for p in packages if p["name"] == "ovenling-hotkeys")
        protocol = Path(hotkeys["manifest_path"]).parent / "protocols/xx-hotkey-v1.xml"
        grant = ET.parse(protocol).findtext("copyright")
        records.append(dict(name="xx-hotkey-v1", version="1", license="MIT",
                            repository="https://wayland.app/protocols/xx-hotkey-v1",
                            text=textwrap.dedent(grant).strip()))
    for entry in records:
        if " OR " in entry["license"] or "/" in entry["license"]:
            print(f"License choice available for {entry['name']}: {entry['license']}")
    content = json.dumps(records, ensure_ascii=False, separators=(",", ":")).encode()
    if args.check:
        if gzip.decompress(output.read_bytes()) != content:
            flag = " --android" if args.android else " --windows" if args.windows else ""
            raise SystemExit(f"Outdated Rust notices. Run tools/collect-rust-licenses.py{flag}.")
    else:
        data = io.BytesIO()
        with gzip.GzipFile(fileobj=data, mode="wb", mtime=0) as archive:
            archive.write(content)
        output.write_bytes(data.getvalue())
    print(f"{count} Cargo packages in {output.relative_to(ROOT)}")


if __name__ == "__main__":
    main()
