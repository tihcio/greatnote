#!/usr/bin/env bash
# Note di una versione prese da CHANGELOG.md: il contenuto della sezione
# `## X.Y.Z — data`, fino alla sezione successiva. Usate per la bozza della
# release su GitHub e per latest.json (aggiornamenti dentro l'app).
#
#   scripts/release-notes.sh v0.2.23 > release-notes.md
#
# Fallisce se la sezione manca o è vuota: niente release senza changelog.
set -euo pipefail

tag="${1:?uso: release-notes.sh vX.Y.Z}"
version="${tag#v}"
changelog="$(dirname "$0")/../CHANGELOG.md"

notes="$(awk -v version="$version" '
  /^## / {
    if (inside) exit
    split($0, words, " ")
    if (words[2] == version) { inside = 1; next }
  }
  inside { print }
' "$changelog" | sed -e '/./,$!d' | sed -e ':a' -e '/^\n*$/{$d;N;ba' -e '}')"

if [ -z "${notes//[[:space:]]/}" ]; then
  echo "CHANGELOG.md non ha note per la versione $version" >&2
  exit 1
fi
printf '%s\n' "$notes"
