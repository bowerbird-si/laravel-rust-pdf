#!/usr/bin/env sh
# Container entry point for scripts/kit parity regenerate.
set -eu
export LC_ALL=C TZ=UTC
cd "$(dirname "$0")/php"
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
cp composer.json composer.lock "$scratch/"
composer install --working-dir="$scratch" --prefer-dist --no-interaction --no-progress --quiet
php generate.php "$scratch"
