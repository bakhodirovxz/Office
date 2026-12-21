# Sourced by the image build scripts: what every image carries in /app/licenses (the MSI's licenses\ layout, scripts/build-msi.ps1),
# and the version (brand.toml is the one source).
brand_version() { awk -F'"' '/^\[product\]/{f=1;next} /^\[/{f=0} f && $1 ~ /^version/ {print $2; exit}' "$1/brand/brand.toml"; }
stage_legal() { # <repo> <dir>
  local r=$1 d=$2 u f
  rm -rf "$d"; mkdir -p "$d/upstream"
  cp "$r/NOTICE" "$r/LICENSE-MIT" "$r/LICENSE-APACHE" "$d/"
  cp "$r/packaging/windows/THIRD-PARTY-NOTICES.txt" "$d/"   # output of scripts/gen-notices.sh, which CI checks is current
  cp "$r/brand/logo/LICENSE.txt" "$d/logo-LICENSE.txt"
  for u in wordcraft gridcraft deckcraft pdfcraft craft-libs craft-fonts; do
    for f in "$r/upstream/$u"/LICENSE* "$r/upstream/$u"/NOTICE* "$r/upstream/$u"/ATTRIBUTION*; do
      [ -f "$f" ] && { mkdir -p "$d/upstream/$u"; cp "$f" "$d/upstream/$u/"; }
    done
  done
  return 0
}
