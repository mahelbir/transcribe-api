FROM rust:1.99.1-alpine3.24 AS toolchain
WORKDIR /build
RUN apk add --no-cache build-base cmake perl

FROM toolchain AS audio
RUN apk add --no-cache pkgconf
ADD --checksum=sha256:6ffcb593207be92584df15b32466ed64bbec99109f007c82205f0194572411a1 https://ftp.osuosl.org/pub/xiph/releases/opus/opus-1.6.1.tar.gz opus.tar.gz
RUN tar -xzf opus.tar.gz && cd opus-1.6.1 && \
    ./configure --disable-shared --disable-doc --disable-extra-programs && \
    make -j"$(nproc)" && make install
ADD --checksum=sha256:1a4d394ae63d190a526cd052eb4415c156b5c5e2df37efab41a7de0b8fde2433 https://ffmpeg.org/releases/ffmpeg-9.1.tar.xz ffmpeg.tar.xz
ARG FFMPEG_TEST_FIXTURES=false
RUN if [ "$FFMPEG_TEST_FIXTURES" = true ]; then \
        set -- --enable-indev=lavfi --enable-filter=anullsrc,sine,asetpts \
            --enable-encoder=flac --enable-muxer=flac; \
    fi && \
    tar -xJf ffmpeg.tar.xz && cd ffmpeg-9.1 && \
    ./configure --disable-everything --disable-autodetect --disable-network \
    --disable-doc --disable-debug --disable-x86asm --disable-ffplay --disable-ffprobe \
    --enable-small --enable-libopus --pkg-config-flags=--static --extra-ldflags=-static \
    --enable-protocol=fd,pipe --enable-muxer=webm,pcm_s16le \
    --enable-demuxer=mov,mp3,wav,flac,ogg,matroska,aac,pcm_s16le \
    --enable-parser=aac,aac_latm,flac,mpegaudio,opus,vorbis \
    --enable-decoder=aac,aac_latm,alac,mp3,mp3float,flac,opus,vorbis,pcm_s16le,pcm_s24le,pcm_s32le,pcm_f32le,pcm_u8 \
    --enable-encoder=pcm_s16le,libopus --enable-filter=aresample,aformat,anull "$@" && \
    make -j"$(nproc)" ffmpeg && install -m 0555 ffmpeg /usr/local/bin/ffmpeg

FROM scratch AS ffmpeg-binary
COPY --from=audio /usr/local/bin/ffmpeg /ffmpeg

FROM toolchain AS builder
COPY Cargo.toml Cargo.lock ./
COPY crates/ crates/
COPY src/ src/
RUN --mount=type=cache,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,target=/build/target,sharing=locked \
    cargo clean --locked --release --workspace && \
    cargo build --locked --release --bin transcribe-api && \
    install -d -m 1777 /runtime/tmp && \
    install -D -m 0555 target/release/transcribe-api /runtime/usr/local/bin/transcribe-api && \
    strip /runtime/usr/local/bin/transcribe-api

FROM scratch AS runtime-base
WORKDIR /app
ENV PATH=/usr/local/bin
COPY --from=builder /runtime/ /
COPY --from=builder /etc/ssl/certs/ca-certificates.crt /etc/ssl/certs/ca-certificates.crt
USER 65532:65532
STOPSIGNAL SIGINT
HEALTHCHECK --interval=30s --timeout=5s --start-period=10s --retries=3 \
    CMD ["/usr/local/bin/transcribe-api", "--health-check"]
ENTRYPOINT ["/usr/local/bin/transcribe-api", "--bind-address", "0.0.0.0"]

FROM runtime-base AS runtime
COPY --from=audio /usr/local/bin/ffmpeg /usr/local/bin/ffmpeg
