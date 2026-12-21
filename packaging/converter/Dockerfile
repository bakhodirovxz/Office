# The converter image (PLAN phase 10, WP2): convert-api, the `convert` CLI, the four Linux domain CLIs, the fallback fonts.
# Built like the document server image: nothing is fetched here, build.sh compiles on the host in an offline rust container.
# Run it with a read-only root: only /tmp (work and store dirs, set them there in convert.toml) is written; the document CLIs
# run in a private job directory under it. Server mode needs a config file (docs/phase3/api.md); an example is in the README.
FROM debian:bookworm-slim@sha256:7ff6ba31527b9e336162fa061746c366c4b2032f4d2cff2078bea43f78efe3f8
ARG VERSION=unknown
ARG REVISION=unknown
LABEL org.opencontainers.image.title="hoshiya-converter" \
      org.opencontainers.image.description="Document converter HTTP API (docx, xlsx, pptx, pdf, txt, csv)" \
      org.opencontainers.image.version="$VERSION" \
      org.opencontainers.image.revision="$REVISION" \
      org.opencontainers.image.licenses="MIT OR Apache-2.0" \
      org.opencontainers.image.source="https://github.com/bakhodirovxz/Office"
RUN useradd --system --uid 10003 --no-create-home --shell /usr/sbin/nologin hoshiya-convert \
 && mkdir /app /app/tools
COPY --chmod=0755 convert-api convert /app/
COPY --chmod=0755 tools /app/tools
# the metric-compatible fallback faces (Noto Sans, Noto Sans Mono, Tinos; OFL, licences beside them); the engines scan this directory
COPY fonts /usr/share/fonts/truetype/hoshiya
COPY licenses /app/licenses
USER 10003
WORKDIR /tmp
ENV CONVERT_TOOLS_DIR=/app/tools TMPDIR=/tmp
EXPOSE 8787
# bash is in the base image, curl is not (as in the document server image). GET /healthz over the container's own loopback is answered
# without a token when the server runs plain http or behind a proxy (tls = "none" or "upstream"); with the built-in TLS
# (CONVERT_HEALTH_TLS=1) an accepted connection on the port is the probe.
HEALTHCHECK --interval=10s --timeout=3s --start-period=10s --retries=3 \
  CMD ["bash", "-c", "exec 3<>/dev/tcp/127.0.0.1/${CONVERT_HEALTH_PORT:-8787} && { [ -n \"$CONVERT_HEALTH_TLS\" ] || { printf 'GET /healthz HTTP/1.0\r\nHost: localhost\r\n\r\n' >&3 && head -n1 <&3 | grep -q ' 200 '; }; }"]
ENTRYPOINT ["/app/convert-api"]
CMD ["--config", "/etc/hoshiya/convert.toml"]
