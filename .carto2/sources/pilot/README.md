# pilot/

Generated artifacts for the pilot repo (CTRAN-Sutinen/wasm-transit), committed for
convenience so they can be fetched from GitHub (e.g. on a phone).

- `wasm-transit.html` — self-contained cartograph bundle (graph + sources inlined,
  gzip+base64). Regenerate with:

  ```
  carto index --root <wasm-transit checkout> --out .carto
  carto html --graph .carto/graph.json --out pilot/wasm-transit.html --sources .carto/sources
  ```

  GitHub serves `.html` as raw text, so on a phone: open the file → Raw/download →
  open the downloaded file in a browser (it renders; the bundle has no external
  requests). If the repo is ever made public, GitHub Pages would render it directly.
