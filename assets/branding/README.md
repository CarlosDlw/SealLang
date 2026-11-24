# Seal brand marks

Flat marks for the Seal language, `.sl` source files, and the compiler. The
wax-seal silhouette is the common form: a seal is a checked guarantee, which is
the language's central promise.

## Marks

| File | Use |
|------|-----|
| `svg/seal-language.svg` | Language mark, favicon, documentation, app surfaces |
| `svg/seal-file.svg` | Source-file icon for `.sl` |
| `svg/seal-compiler.svg` | Compiler and CLI mark |

The language mark is a red seal with a cream `S`. The file mark is a cream page
with a folded corner and the seal stamped over its lower-right edge. The
compiler mark keeps the seal shape but replaces the monogram with a terminal
prompt on a dark plate.

Palette:

| Role | Hex |
|------|-----|
| Wax red | `#B3262F` |
| Cream | `#F7E9D3` |
| Ink | `#241A1A` |
| Fold shadow | `#E6D0B2` |

There are no gradients, external fonts, shadows, or effects. Everything is
drawn with filled shapes and round strokes so the marks survive downscaling.

## Geometry and padding

The master canvas is `512 x 512`. The marks use a safe area instead of filling
the canvas edge to edge, so platform masks and dark/light surfaces do not clip
the silhouette.

| Mark | Content bounds at 512 | Share of canvas | Margins |
|------|-----------------------|-----------------|---------|
| Language | `430 x 430` | 84.0% | 41 px (8.0%) |
| Source file | `354 x 437` | 69.1% x 85.4% | 79 px horizontal, 38 px vertical |
| Compiler | `448 x 448` | 87.5% | 32 px (6.25%) |

The file mark is portrait: its horizontal margin is larger by geometry. It is
scaled and centered so its height matches the visual weight of the square marks,
not its width. At `16 px`, the visible content is still about `13.4-14 px` high
for every mark, so the safe area does not make one icon read smaller than the
others.

`preview/overview.png` shows the three marks at 512, and
`preview/sixteen-pixels.png` shows the actual 16 px PNGs enlarged with
nearest-neighbor sampling for inspection.

## PNG sizes

Each mark is exported at:

`16, 24, 32, 48, 64, 128, 180, 192, 256, 512, 1024` px.

The smaller sizes cover browser tabs, menu bars, desktop launchers, and
Windows/Linux icon slots. `180` is the Apple touch size, `192` the Android/PWA
size, `256` the Windows large-icon size, and `512`/`1024` are for storefronts,
documentation, and other large surfaces.

`favicon.ico` contains the language mark at `16`, `32`, `48`, and `256` px as
PNG-compressed entries.

## Rebuild

```sh
./build.sh
```

The script renders every PNG from the SVG with `rsvg-convert`, rebuilds
`favicon.ico`, writes `SHA256SUMS`, and verifies every PNG and ICO entry. It
requires `rsvg-convert`, `python3`, and `sha256sum`.

The previews are presentation artifacts and are not part of the reproducible
build. Regenerate them from the 512 and 16 px PNGs with any compositor, keeping
the cream preview background `#F3E7D4`.

## Verify

```sh
cd assets/branding
xmllint --noout svg/*.svg
./build.sh
sha256sum --check SHA256SUMS
```

Then inspect `preview/sixteen-pixels.png` and `preview/overview.png`. The 16 px
language mark must retain a readable `S`; the file mark must retain the page
silhouette and the red stamp; the compiler mark must retain the prompt.
