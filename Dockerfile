# syntax=docker/dockerfile:1

# The builder must not be newer than the runtime image, or the binary asks for
# a C library the runtime does not have.
FROM rust:1-slim-trixie AS builder

WORKDIR /build

# Dependencies get their own layer, so source edits stay cheap.
COPY Cargo.toml Cargo.lock ./
COPY vendor ./vendor
RUN mkdir src \
 && echo 'fn main() {}' > src/main.rs \
 && : > src/lib.rs \
 && cargo build --release --locked --no-default-features

COPY src ./src
COPY web ./web
RUN find src web -type f -exec touch {} + \
 && cargo build --release --locked --no-default-features

FROM debian:trixie-slim

# ffmpeg makes the video thumbnails, libheif-examples reads HEIC and AVIF photos,
# the two plugins teach libheif the HEVC (HEIC) and AV1 (AVIF) codecs.
RUN apt-get update \
 && apt-get install --yes --no-install-recommends ffmpeg libheif-examples \
      libheif-plugin-libde265 libheif-plugin-dav1d \
 && rm -rf /var/lib/apt/lists/*

RUN useradd --system --create-home --uid 10001 --shell /usr/sbin/nologin diascope \
 && mkdir -p /photos /cache \
 && chown diascope:diascope /cache

COPY --from=builder /build/target/release/diascope /usr/local/bin/diascope

USER diascope

ENV DIASCOPE_HOST=0.0.0.0 \
    DIASCOPE_PORT=8420 \
    DIASCOPE_DIR=/photos \
    DIASCOPE_CACHE_DIR=/cache

EXPOSE 8420

VOLUME ["/photos", "/cache"]

ENTRYPOINT ["diascope"]
