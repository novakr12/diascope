#!/usr/bin/env bash
set -euo pipefail

library="$(mktemp -d)"
base64 -d >"$library/photo.png" <<<"iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg=="
cp "$(dirname "$0")/../../tests/photos/tiled.heic" "$library/"
chmod -R a+rX "$library"

container="$(docker run --detach --publish 127.0.0.1::8420 --volume "$library:/photos:ro,z" "$1")"
trap 'docker rm --force "$container" >/dev/null; rm -rf "$library"' EXIT
url="http://$(docker port "$container" 8420/tcp)"

fail() {
    echo "failed: $1" >&2
    docker logs "$container" >&2
    exit 1
}

for _ in $(seq 60); do
    media="$(curl --silent --fail "$url/api/media" || true)"
    case "$media" in *photo.png*tiled.heic* | *tiled.heic*photo.png*) break ;; esac
    sleep 0.5
done
ids="$(grep -o '"id":"[0-9a-f]*"' <<<"$media" | cut -d '"' -f 4 || true)"
[ "$(wc -w <<<"$ids")" = 2 ] || fail "the photos are not listed: $media"
for id in $ids; do
    kind="$(curl --silent --fail --output /dev/null --write-out '%{content_type}' "$url/api/thumb/$id" || true)"
    [ "$kind" = image/jpeg ] || fail "the thumbnail of $id is '$kind'"
done

SECONDS=0
docker stop --time 30 "$container" >/dev/null
[ "$SECONDS" -lt 10 ] || fail "stopping took $SECONDS s"
echo "the image serves the library and stops cleanly"
