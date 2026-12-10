# syntax=docker/dockerfile:1
#
# robi/agent-docker: the image the microvm sandbox boots.
#
# The agent base plus Docker Engine, the compose plugin, and an entrypoint that
# starts `dockerd`. Unlike agent-base this image runs as root: the guest is a
# virtual machine, Docker needs root, and the host draws every boundary (see
# docs/src/design/tools/microvm-sandbox.md). microsandbox cannot build images, so
# this one is published for both architectures.
#
#   docker buildx build --platform linux/arm64,linux/amd64 \
#     -t cgundlach13/robi-agent-docker:0.1.0 \
#     -f resources/docker/agent-docker.Dockerfile resources/docker
#
# `BASE` is the agent image the container sandbox uses, so a tool added there
# reaches both mechanisms.

ARG BASE=cgundlach13/robi-agent:0.1.0
FROM ${BASE}

USER root

SHELL ["/bin/bash", "-o", "pipefail", "-c"]

ENV DEBIAN_FRONTEND=noninteractive

# Docker's own apt repository: Ubuntu's `docker.io` lags, and the compose plugin
# is only packaged here. `iptables` and `kmod` are what `dockerd` shells out to;
# `e2fsprogs` is for `fsck` and `resize2fs` on the disk.
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl gnupg iptables kmod e2fsprogs \
    && install -m 0755 -d /etc/apt/keyrings \
    && curl -fsSL https://download.docker.com/linux/ubuntu/gpg -o /etc/apt/keyrings/docker.asc \
    && chmod a+r /etc/apt/keyrings/docker.asc \
    && echo "deb [arch=$(dpkg --print-architecture) signed-by=/etc/apt/keyrings/docker.asc] https://download.docker.com/linux/ubuntu $(. /etc/os-release && echo "$VERSION_CODENAME") stable" \
        > /etc/apt/sources.list.d/docker.list \
    && apt-get update \
    && apt-get install -y --no-install-recommends \
        docker-ce docker-ce-cli containerd.io docker-compose-plugin \
    && rm -rf /var/lib/apt/lists/* \
    && docker --version \
    && docker compose version

COPY dockerd-entrypoint.sh /usr/local/bin/dockerd-entrypoint.sh

# The agent is root here. `/usr/sbin` is on the path again: `iptables` and
# `dockerd` live there, and the account tools the container image hides are not a
# boundary in a guest where the agent can already do anything root can.
#
# PATH extends the base's rather than replacing it: the guest uses this image's
# PATH as is, so a directory the base put a tool in (nvm's node, cargo, an /opt
# prefix) must stay on it whatever base `BASE` names. /root is the VM's own home
# disk, mounted over the image's /root, so install nothing under it here.
ENV HOME=/root \
    USER=root \
    LOGNAME=root \
    PATH=/root/.local/bin:${PATH}:/usr/local/sbin:/usr/sbin:/sbin \
    CARGO_HOME=/root/.cargo \
    XDG_CACHE_HOME=/root/.cache \
    PNPM_HOME=/root/.local/bin

# Node, npm, and pnpm are reached through nvm's `current` symlink, which only
# works while the PATH above survives into the exec. `/usr/local/bin` is on every
# PATH a caller can have, and it is also where a probe looks first, so link the
# tools there too. A `pnpm` that resolves only through a PATH entry reads as
# absent to anyone who lists the usual directories, and the guest is the caller
# here: an agent that cannot find pnpm there will try to install it.
#
# Only node and pnpm are run as a check: `pnpx --version` is `pnpm dlx
# --version`, which fails on an unknown option, so that one is linked and left
# unrun. The guard keeps a base without nvm buildable: the tool contract in
# docs/src/design/tools/microvm-sandbox.md does not include Node.
RUN set -eu; \
    for tool in node npm npx pnpm pnpx corepack; do \
        if [ -x "/usr/local/nvm/current/bin/$tool" ]; then \
            ln -sf "/usr/local/nvm/current/bin/$tool" "/usr/local/bin/$tool"; \
            test -x "/usr/local/bin/$tool"; \
        fi; \
    done; \
    /usr/local/bin/node --version; \
    /usr/local/bin/pnpm --version

WORKDIR /workspace

CMD ["sleep", "infinity"]
