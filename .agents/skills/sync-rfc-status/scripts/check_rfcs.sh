#!/usr/bin/env bash
set -euo pipefail

ROOT="$(git rev-parse --show-toplevel 2>/dev/null || pwd)"
RFC_DIR="$ROOT/docs/rfcs"
README="$ROOT/README.md"

if [[ ! -d "$RFC_DIR" ]]; then
  echo "No docs/rfcs directory found at $RFC_DIR" >&2
  exit 1
fi

mismatches=0

echo "=== RFC Status Audit ==="
for file in "$RFC_DIR"/rfc-*.md; do
  [[ -e "$file" ]] || continue
  base="$(basename "$file")"
  status="$(sed -n 's/^- \*\*Status:\*\* //p' "$file" | head -n 1)"
  status="${status:-<missing>}"

  readme_status="<not listed>"
  if [[ -f "$README" ]]; then
    line="$(grep -F "docs/rfcs/$base" "$README" | head -n 1 || true)"
    if [[ -n "$line" ]]; then
      if [[ "$line" == *"Implemented"* ]]; then
        readme_status="Implemented"
      elif [[ "$line" == *"Draft"* ]]; then
        readme_status="Draft"
      elif [[ "$line" == *"Superseded"* ]]; then
        readme_status="Superseded"
      else
        readme_status="<unspecified>"
      fi
    fi
  fi

  printf "  %-12s  RFC=%-12s  README=%s\n" "$base" "$status" "$readme_status"
  if [[ "$status" != "$readme_status" ]]; then
    mismatches=$((mismatches + 1))
  fi
done

if [[ "$mismatches" -gt 0 ]]; then
  echo "Found $mismatches RFC/README status mismatch(es)."
  exit 1
fi

echo "All RFC statuses are in sync with README.md."
