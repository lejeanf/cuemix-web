FROM gcr.io/distroless/static-debian12:nonroot@sha256:afa5c872c891853ca7fcf1f12c3edb23f7eeef36189728842dd51042ff57f7ab

ARG TARGETARCH
COPY --chmod=0755 dist/${TARGETARCH}/cuemix-web /usr/local/bin/cuemix-web

COPY --chown=65532:65532 deploy/docker-state/ /var/lib/cuemix-web/

VOLUME ["/etc/cuemix-web", "/var/lib/cuemix-web"]
EXPOSE 8080/tcp 8000/udp

USER nonroot:nonroot
ENTRYPOINT ["/usr/local/bin/cuemix-web", "--config", "/etc/cuemix-web/config.toml"]
