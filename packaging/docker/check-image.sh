#!/usr/bin/env bash
set -euo pipefail

library="$(mktemp -d)"
base64 -d >"$library/photo.png" <<<"iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg=="
chmod -R a+rX "$library"

container="$(docker run --detach --publish 127.0.0.1::8090 --volume "$library:/photos:ro,z" "$1")"
trap 'docker rm --force "$container" >/dev/null; rm -rf "$library"' EXIT
url="http://$(docker port "$container" 8090/tcp)"

fail() {
    echo "failed: $1" >&2
    docker logs "$container" >&2
    exit 1
}

for _ in $(seq 60); do
    media="$(curl --silent --fail "$url/api/media" || true)"
    case "$media" in *photo.png*) break ;; esac
    sleep 0.5
done
id="$(sed -n 's/.*"id":"\([0-9a-f]*\)".*/\1/p' <<<"$media")"
[ -n "$id" ] || fail "the photo is not listed: $media"
kind="$(curl --silent --fail --output /dev/null --write-out '%{content_type}' "$url/api/thumb/$id")"
[ "$kind" = image/jpeg ] || fail "the thumbnail is $kind"

SECONDS=0
docker stop --time 30 "$container" >/dev/null
[ "$SECONDS" -lt 10 ] || fail "stopping took $SECONDS s"
echo "the image serves the library and stops cleanly"
