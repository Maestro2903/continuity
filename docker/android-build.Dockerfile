# Build environment for the Android app and its Rust QUIC library (libcontinuity_quic.so).
# The Android SDK, NDK and aapt2 ship only x86_64 Linux binaries, so this image is amd64
# (runs under emulation on Apple Silicon).
# Usage (from the repo root):
#   docker build --platform linux/amd64 -f docker/android-build.Dockerfile -t continuity-android-build .
#   docker run --rm --platform linux/amd64 -v "$PWD":/src -v continuity-gradle:/root/.gradle \
#     -v continuity-cargo-android:/usr/local/cargo/registry -w /src/android \
#     continuity-android-build ./gradlew assembleDebug
FROM --platform=linux/amd64 eclipse-temurin:17-jdk-jammy

ENV ANDROID_HOME=/opt/android-sdk \
    ANDROID_SDK_ROOT=/opt/android-sdk \
    RUSTUP_HOME=/usr/local/rustup \
    CARGO_HOME=/usr/local/cargo \
    PATH=/usr/local/cargo/bin:/opt/android-sdk/cmdline-tools/latest/bin:/opt/gradle/bin:$PATH

ARG CMDLINE_TOOLS=11076708
ARG NDK_VERSION=27.2.12479018
ARG GRADLE_VERSION=8.11.1

RUN apt-get update && apt-get install -y --no-install-recommends \
        curl unzip git protobuf-compiler build-essential pkg-config \
    && rm -rf /var/lib/apt/lists/*

RUN mkdir -p $ANDROID_HOME/cmdline-tools \
    && curl -fsSL -o /tmp/tools.zip https://dl.google.com/android/repository/commandlinetools-linux-${CMDLINE_TOOLS}_latest.zip \
    && unzip -q /tmp/tools.zip -d $ANDROID_HOME/cmdline-tools \
    && mv $ANDROID_HOME/cmdline-tools/cmdline-tools $ANDROID_HOME/cmdline-tools/latest \
    && rm /tmp/tools.zip \
    && yes | sdkmanager --licenses >/dev/null \
    && sdkmanager "platform-tools" "platforms;android-35" "build-tools;35.0.0" "ndk;${NDK_VERSION}"

ENV ANDROID_NDK_HOME=/opt/android-sdk/ndk/${NDK_VERSION}

RUN curl -fsSL -o /tmp/gradle.zip https://services.gradle.org/distributions/gradle-${GRADLE_VERSION}-bin.zip \
    && unzip -q /tmp/gradle.zip -d /opt && mv /opt/gradle-${GRADLE_VERSION} /opt/gradle && rm /tmp/gradle.zip

RUN curl -fsSL https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain 1.91.0 \
    && rustup target add aarch64-linux-android x86_64-linux-android \
    && cargo install cargo-ndk --version 3.5.4 --locked
