# Bundled typefaces

The three families the RAGBAZ design system specifies, bundled as Latin-subset
variable WOFF2 so the desktop app renders identically offline. The app's
content-security policy forbids external requests, so a font CDN is not an
option even if it were desirable.

| File | Family | Role | Axes | Size |
|---|---|---|---|---|
| `intel-one-mono-latin-var.woff2` | Intel One Mono | labels, data, controls | `wght` 300-700 | 17 KB |
| `noto-sans-latin-var.woff2` | Noto Sans | structure | `wght` 100-900 | 37 KB |
| `noto-serif-latin-var.woff2` | Noto Serif | prose | `wght` 100-900 | 37 KB |

Noto Sans and Noto Serif carry a `wdth` axis upstream; it is pinned to the
default here, which is most of what takes each file from ~2 MB to ~37 KB.

## Licence

All three are SIL Open Font License 1.1, reproduced in [OFL.txt](OFL.txt). The
OFL permits bundling and redistribution alongside software under any licence, so
it does not affect `barq`'s own GPL terms.

- Intel One Mono — Copyright 2023 Intel Corporation
  (https://github.com/intel/intel-one-mono)
- Noto Sans, Noto Serif — Copyright The Noto Project Authors
  (https://github.com/notofonts)

## Regenerating

```sh
# Sources are the variable TTFs from google/fonts.
pyftsubset "NotoSans[wdth,wght].ttf" \
  --unicodes="U+0000-00FF,U+2000-206F,U+2580-259F" \
  --layout-features=kern,liga,tnum,onum,calt \
  --flavor=woff2 --with-zopfli --no-hinting \
  --output-file=noto-sans-latin-var.woff2
```

`wdth` is pinned with `fontTools.varLib.instancer` before subsetting.
