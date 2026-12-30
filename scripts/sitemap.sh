#!/usr/bin/env bash
# Write sitemap.xml for the built site: scripts/sitemap.sh _site
# Lists every HTML page found, at the address the landing page calls canonical.
set -euo pipefail

site=${1:?usage: sitemap.sh SITE_DIR}
base=$(sed -n 's/.*rel="canonical" href="\([^"]*\)".*/\1/p' "$site/index.html")
[[ $base =~ ^https?://.*/$ ]] || { echo "sitemap: no canonical URL in $site/index.html" >&2; exit 1; }

{
  echo '<?xml version="1.0" encoding="UTF-8"?>'
  echo '<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">'
  # Left out: mdbook's print, contents and error pages, and introduction.html,
  # which is the same page as the book's index.
  # Also the third-party licence page: boilerplate, not worth indexing.
  (cd "$site" && find . -name '*.html' \
    ! -path './book/404.html' ! -path './book/print.html' \
    ! -path './book/toc.html' ! -path './book/introduction.html' \
    ! -path './app/licenses.html') |
    sed -e 's|^\./||' -e 's|index\.html$||' | LC_ALL=C sort |
    while IFS= read -r page; do
      echo "  <url><loc>$base$page</loc></url>"
    done
  echo '</urlset>'
} >"$site/sitemap.xml"

echo "sitemap: $(grep -c '<loc>' "$site/sitemap.xml") pages"
