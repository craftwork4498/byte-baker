#!/usr/bin/env bash
# Set the address a built site says it lives at: SITE_URL=... scripts/site-url.sh _site
# For forks and mirrors. Changes the copy in SITE_DIR, not the sources, and does
# nothing without SITE_URL. Links within the site are relative, so only the
# landing page's canonical and Open Graph tags and mdbook's 404 page need it.
set -euo pipefail

site=${1:?usage: SITE_URL=https://example.com/byte-baker/ site-url.sh SITE_DIR}
new=${SITE_URL:-}
[[ -n $new ]] || exit 0
new=${new%/}/
# Also keeps the address safe to use in the sed commands below.
if [[ ! $new =~ ^https?://[][A-Za-z0-9.:-]+/([A-Za-z0-9._~%-]+/)*$ ]]; then
  echo "SITE_URL: expected an address such as https://example.com/byte-baker/, got '$SITE_URL'" >&2
  exit 1
fi

old=$(sed -n 's/.*rel="canonical" href="\([^"]*\)".*/\1/p' "$site/index.html")
[[ -n $old ]] || { echo "SITE_URL: no canonical URL in $site/index.html" >&2; exit 1; }
path=/${new#*://*/}

edit() { # edit SED_SCRIPT FILE (sed -i differs between GNU and macOS)
  sed "$1" "$2" >"$2.tmp" && mv "$2.tmp" "$2"
}
for tag in 'rel="canonical"' 'property="og:'; do
  edit "/$tag/s|\"${old//./\\.}|\"$new|" "$site/index.html"
done
edit "s|<base href=\"[^\"]*\">|<base href=\"${path}book/\">|" "$site/book/404.html"
echo "site address: $new"
