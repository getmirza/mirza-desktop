# The Linux build environment: the system libraries Tauri needs, Rust and Bun.
# Used by scripts/linux-build.sh on machines that do not have these libraries.
FROM rust:1-bookworm

RUN apt-get update \
    && apt-get install -y --no-install-recommends \
        libwebkit2gtk-4.1-dev \
        libayatana-appindicator3-dev \
        librsvg2-dev \
        libasound2-dev \
        libdbus-1-dev \
        libssl-dev \
        patchelf \
        file \
        xdg-utils \
        unzip \
        rpm \
    && rm -rf /var/lib/apt/lists/*

RUN rustup component add clippy rustfmt

RUN curl -fsSL https://bun.sh/install | BUN_INSTALL=/usr/local bash

WORKDIR /work
