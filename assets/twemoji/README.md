# Twemoji page icons

The [community Twemoji 17.0.3 release](https://github.com/jdecked/twemoji/releases/tag/v17.0.3)
supplies 4,009 original SVGs, including Emoji 17.0 artwork. See
[icon credits](../icon-catalog/NOTICE.txt) and [graphics license](../icon-catalog/LICENSE-Twemoji.txt).

Normal builds use the checked-in catalog. Parchment looks up the original
Unicode sequence from the page or database. The 3,953 entries in the
[picker index](../icon-catalog/emoji.tsv) retain their names, search terms
and display order independently of the artwork. Only U+FE0F is stripped
during artwork lookup, preserving joiners, modifiers and flag tags.

Parchment decompresses the requested page on demand and renders the
matching SVG at the current display scale. No emoji font or network
connection is needed for page icons.

## Reproduce the catalog

Run the following from the project root with Python 3 and the Brotli 1.2.0
command-line tool. The script verifies the source archive's SHA-256 before
reading any artwork. Omit `--check` to regenerate the files.

```sh
curl -fL https://codeload.github.com/jdecked/twemoji/tar.gz/refs/tags/v17.0.3 -o twemoji.tar.gz
python3 tools/pack-twemoji.py --check twemoji.tar.gz
```

Each line of `pages.tsv` gives the last sequence of a sorted page, the
part number (0 for `a.bin`, 1 for `b.bin`), the byte offset and the
compressed length. Each Brotli page expands to at most 128 KiB of alternating
UTF-8 keys and unmodified SVG files, each terminated by a zero byte.
