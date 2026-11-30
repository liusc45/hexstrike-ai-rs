FROM rust:1-alpine AS build
WORKDIR /app
COPY . .
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/app/target,sharing=locked \
    cargo build --release --locked && cp target/release/hexstrike /usr/local/bin/hexstrike

FROM alpine:3.21
ARG VERSION=6.1.0
LABEL org.opencontainers.image.version="${VERSION}" \
      org.opencontainers.image.source="https://github.com/liusc45/hexstrike-ai-rs"
RUN apk add --no-cache ca-certificates && \
    addgroup -S -g 10001 hexstrike && adduser -S -u 10001 -G hexstrike hexstrike
COPY --from=build /usr/local/bin/hexstrike /usr/local/bin/hexstrike
USER 10001
EXPOSE 8888
HEALTHCHECK --interval=30s --timeout=3s --start-period=5s --retries=3 \
    CMD ["wget", "-q", "-O", "/dev/null", "http://127.0.0.1:8888/health"]
ENTRYPOINT ["hexstrike"]
CMD ["serve", "--host", "0.0.0.0"]
