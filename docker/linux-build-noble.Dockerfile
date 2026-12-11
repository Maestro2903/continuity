# x86_64 build of the Linux side that matches Ubuntu 24.04 / Linux Mint 22.x libraries
# (glibc 2.39, FFmpeg 6 / libavcodec60), so the binaries run on the target as-is.
# Usage (from the repo root):
#   docker build --platform linux/amd64 -f docker/linux-build-noble.Dockerfile -t continuity-linux-noble .
#   docker run --rm --platform linux/amd64 -v "$PWD":/src -v continuity-cargo-noble:/root/.cargo/registry \
#     -v continuity-target-noble:/target -e CARGO_TARGET_DIR=/target -w /src/linux \
#     continuity-linux-noble cargo build --release --locked -p continuityd -p continuity-cli -p continuity-viewer
FROM --platform=linux/amd64 ubuntu:24.04

ENV DEBIAN_FRONTEND=noninteractive PATH=/root/.cargo/bin:$PATH

RUN apt-get update && apt-get install -y --no-install-recommends \
        ca-certificates curl build-essential pkg-config protobuf-compiler clang \
        libfuse3-dev libavcodec-dev libavutil-dev libswscale-dev libva-dev \
        libvulkan-dev glslc libwayland-dev libxkbcommon-dev libx11-dev libx11-xcb-dev \
        libxcursor-dev libxrandr-dev libxi-dev libopus-dev libpulse-dev \
    && rm -rf /var/lib/apt/lists/*

RUN curl -fsSL https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain 1.91.0
