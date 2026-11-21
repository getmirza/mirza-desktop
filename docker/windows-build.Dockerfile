# The Windows build environment on Linux: Rust for the MSVC target, linked with
# cargo-xwin (the Microsoft SDK and CRT are downloaded at first use, after
# accepting their licence via XWIN_ACCEPT_LICENSE), NSIS for the installer and
# Wine to run the tests as Windows programs. The Tauri CLI looks for the Linux tray library even
# when it builds for Windows, so that is installed too. Used by scripts/windows-build.sh.
# Trixie: its Wine (10) has bcryptprimitives.dll, which Rust programs need; bookworm's (8) does not.
FROM rust:1-trixie

RUN dpkg --add-architecture i386 \
    && apt-get update \
    && apt-get install -y --no-install-recommends \
        clang lld llvm nsis libayatana-appindicator3-dev pkg-config wine wine64 wine32:i386 unzip \
    && rm -rf /var/lib/apt/lists/*

RUN rustup target add x86_64-pc-windows-msvc \
    && rustup component add clippy rustfmt \
    && cargo install --locked cargo-xwin@0.23.1 \
    && rm -rf /usr/local/cargo/registry

RUN curl -fsSL https://bun.sh/install | BUN_INSTALL=/usr/local bash

WORKDIR /work
