#!/usr/bin/env bash
#
# Render the book's Graphviz diagrams to SVG, with every glyph drawn as an outline.
#
# The book used to render these at build time through Quarto's `{dot}` cells. In CI that step hung
# outright on two consecutive runs, so the diagrams are now rendered here, once, and the SVGs are
# committed beside their sources. Run this after editing a `.dot` file, and commit both.
#
# The cairo backend (`-Tsvg:cairo`) draws text as paths rather than referring to a font by name. An
# SVG included as an image cannot use the page's web fonts, so outlines are the only way the figures
# keep the book's typeface in the HTML; the PDF build converts the same SVGs with rsvg-convert.
# Fontconfig is pointed at the Latin Modern fonts vendored in `../fonts`, so the result does not
# depend on what is installed on the machine. The diagrams ask for `serif`, which the configuration
# maps to Latin Modern Roman: Pango reads "Roman" in the family's own name as a style keyword.
#
# Usage: docs/paxos/diagrams/render.sh

set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
fonts="$(cd "$here/../fonts" && pwd)"
conf="$(mktemp -d)"
trap 'rm -rf "$conf"' EXIT

cat > "$conf/fonts.conf" <<EOF
<?xml version="1.0"?>
<!DOCTYPE fontconfig SYSTEM "fonts.dtd">
<fontconfig>
  <dir>$fonts</dir>
  <cachedir>$conf/cache</cachedir>
  <alias><family>serif</family><prefer><family>Latin Modern Roman</family></prefer></alias>
</fontconfig>
EOF
export FONTCONFIG_FILE="$conf/fonts.conf"
# Pango uses CoreText on macOS unless told otherwise, and CoreText ignores fontconfig.
export PANGOCAIRO_BACKEND=fc

for src in "$here"/*.dot; do
    out="${src%.dot}.svg"
    dot -Tsvg:cairo "$src" -o "$out"
    echo "rendered $(basename "$out")"
done
