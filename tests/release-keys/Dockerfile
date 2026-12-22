FROM debian:12-slim@sha256:8fc23199a66929a35c183c2592c022cd5a99f07fd512fc0e1b9cee4b7329fe2c
RUN apt-get update -qq \
  && apt-get install -y -qq --no-install-recommends ca-certificates curl minisign openssl python3 \
  && rm -rf /var/lib/apt/lists/*
COPY fake-github.py /opt/fake-github.py
COPY stubs/ /opt/stubs/
RUN chmod 0755 /opt/stubs/*
