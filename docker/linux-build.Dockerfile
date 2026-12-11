# Build environment for the Linux side (continuityd, continuity-cli, continuity-viewer).
# Usage (from the repo root):
#   docker build -f docker/linux-build.Dockerfile -t continuity-linux-build .
#   docker run --rm -v "$PWD":/src -v continuity-cargo:/usr/local/cargo/registry \
#     -w /src/linux continuity-linux-build cargo build --release
FROM rust:1.91-bookworm

RUN apt-get update && apt-get install -y --no-install-recommends \
        protobuf-compiler pkg-config clang \
        libfuse3-dev fuse3 \
        libavcodec-dev libavutil-dev libswscale-dev libva-dev \
        libvulkan-dev glslc libwayland-dev libxkbcommon-dev \
        libopus-dev libpulse-dev \
    && rm -rf /var/lib/apt/lists/*

RUN rustup component add clippy rustfmt
