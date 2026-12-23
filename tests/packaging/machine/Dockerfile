FROM debian:12-slim@sha256:8fc23199a66929a35c183c2592c022cd5a99f07fd512fc0e1b9cee4b7329fe2c
RUN apt-get update -qq \
  && apt-get install -y -qq --no-install-recommends avahi-daemon ca-certificates curl iproute2 \
    minisign openssl passwd python3 systemd systemd-sysv udev \
  && rm -rf /var/lib/apt/lists/*
CMD ["/sbin/init"]
