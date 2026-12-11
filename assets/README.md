# Artwork

| File | Size | Use |
|---|---|---|
| `runi-logo.png` | 1024×1024, transparent | the mark — the Runi mascot, an Australian Shepherd puppy digging in the soil and turning up glowing blue and orange data cubes; README header at 220px, favicon source, avatars |
| `runi-logo-128.png` | 128×128, transparent | a circular crop of the mascot's head from `runi-logo.png` for small sizes: the docs navbar; the docs favicons are cut the same way |
| `runi-wallpaper.jpg` | 1376×768 | Arlo at work in the rain; landscape banner, wallpaper, slide and social backgrounds |
| `runi-logo.jpg` | 1024×1024, flattened onto white | the same mark as a JPEG, for anything that cannot take alpha. Kept because tagged READMEs still point at this filename — see below |

**Arlo** is Runink's Australian Shepherd. **Runi** is the rig he wears in the
wallpaper — the AR goggles and the powered harness, labelled RUNI on the harness
strap. The gear is the project's namesake: it does not do the herding, it makes
the herder better at it, which is what these packages are for. The mascot is
the project's face: digging through data is what the libraries are for.

All rights reserved — see [TRADEMARKS.md](../TRADEMARKS.md). The code is
Apache-2.0; this artwork is not.

## If these are re-rendered

- The logo must stay legible at **64px** and as a **circular crop** (avatars,
  favicons). The current badge survives both because the puppy's head fills the
  circle; the digging scene and the cubes are dropped from the small crop.
- The logo is a **transparent** PNG on a cream sticker outline, so it reads on
  light and dark README themes. A flat JPEG would show a square.
- Source files (SVG or layered) are worth keeping alongside the exports so the
  mark can be re-rendered at other sizes without tracing it again.

## Why `runi-logo.jpg` exists

An earlier README referenced `assets/runi-logo.jpg`; the file was later renamed
to `.png`. Because those references are absolute URLs against **main**, renaming
it broke the header image on every published version page — including
pkg.go.dev, which serves the newest tag and still asks for the `.jpg`.

So the JPEG stays. Deleting or renaming art that a published page points at
breaks that page retroactively, and the page is not ours to re-publish.
