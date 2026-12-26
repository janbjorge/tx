# The Linux host of the end to end tests of `tx run`.
FROM ubuntu:26.04
RUN apt-get update -qq \
    && DEBIAN_FRONTEND=noninteractive apt-get install -y -qq \
        bubblewrap ca-certificates cargo gcc git procps python3 rustc \
    && rm -rf /var/lib/apt/lists/*
COPY --from=ghcr.io/astral-sh/uv:0.13.14 /uv /usr/local/bin/uv
# A new volume at /cache takes its owner from this directory.
RUN mkdir -p /cache/home /cache/cargo && chown -R 1000 /cache
USER 1000
ENV HOME=/cache/home CARGO_HOME=/cache/cargo CARGO_TERM_COLOR=never
# A container cannot mount a fresh /proc for bubblewrap.
ENV TX_RUN_NO_PROC=1
WORKDIR /repo
