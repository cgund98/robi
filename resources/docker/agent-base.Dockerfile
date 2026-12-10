# syntax=docker/dockerfile:1
#
# robi/agent-base: the default image for container-sandbox agent executions.
#
# Build from the repository root. The context is the Dockerfile's directory
# because the image copies nothing in, and a repo-root context would send
# `target/` and `node_modules/` to the daemon:
#
#   docker build -t cgundlach13/robi-agent:0.1.0 \
#     -f resources/docker/agent-base.Dockerfile resources/docker
#
# The image is the PATH contract from docs/src/design/tools/container-sandbox.md.
# A tool the agent needs belongs here, not in the sandbox profile. The harness
# runs the container as the invoking host UID, mounts the workspace at
# /workspace, and keeps /home/agent plus the package caches on named volumes, so
# nothing here may assume a fixed UID or pre-populate those paths.
#
# The root filesystem is writable at runtime. A command may `apt-get install` or
# `pip install`; the write lands in the container's overlay layer, not in this
# image, and is discarded when the container is recreated.

FROM ubuntu:24.04

SHELL ["/bin/bash", "-o", "pipefail", "-c"]

ENV DEBIAN_FRONTEND=noninteractive \
    LANG=C.UTF-8 \
    LC_ALL=C.UTF-8

# System packages are the floor: a shell, a way to fetch things, version
# control, search, archive and diff tools, a C toolchain for native builds, and
# Python. Node and Rust are installed below, from nvm and rustup, because the
# archive versions lag what the repository builds against.
# `passwd` is here for groupadd and useradd, which create the agent account
# below; the ubuntu base image does not include them.
RUN apt-get update \
    && apt-get install -y --no-install-recommends \
        bash \
        ca-certificates \
        curl \
        wget \
        gnupg \
        git \
        openssh-client \
        ripgrep \
        fd-find \
        bat \
        grep \
        sed \
        gawk \
        findutils \
        tree \
        file \
        less \
        nano \
        coreutils \
        tar \
        gzip \
        bzip2 \
        xz-utils \
        zstd \
        unzip \
        zip \
        jq \
        patch \
        diffutils \
        build-essential \
        pkg-config \
        libssl-dev \
        python3 \
        python3-pip \
        python3-venv \
        pipx \
        iproute2 \
        iputils-ping \
        dnsutils \
        netcat-openbsd \
        socat \
        procps \
        psmisc \
        htop \
        passwd \
        libgtk-3-dev \
        libwebkit2gtk-4.1-dev \
        libayatana-appindicator3-dev \
        librsvg2-dev \
    && ln -sf /usr/bin/fdfind /usr/local/bin/fd \
    && ln -sf /usr/bin/batcat /usr/local/bin/bat \
    && rm -rf /var/lib/apt/lists/*

# Rust lives at fixed system paths, matching RUSTUP_HOME and the
# /usr/local/cargo/bin entry in the runtime PATH. CARGO_HOME is /usr/local/cargo
# only while building; at runtime the harness points it at the cache volume.
ENV RUSTUP_HOME=/usr/local/rustup \
    CARGO_HOME=/usr/local/cargo \
    RUST_VERSION=stable

# `--profile minimal` ships rustc, cargo and rust-std and nothing else, which
# leaves `cargo fmt` and `cargo clippy` — the two halves of `make lint` — missing,
# and `make fix` needs them just as much. They are rustup components rather than
# separate installs, so asking for them here is what lets this image run the
# repository's own gate.
#
# `--profile default` would also bring both, but it adds rust-docs too, and the
# docs are tens of megabytes this image has no use for: a sandboxed command reads
# the toolchain it is given, not the standard library's prose.
#
# The container runs as an arbitrary host UID, so rustup cannot assume it owns
# RUSTUP_HOME. Keep the shims readable and let the invoking user add components
# or toolchains; the sandbox still drops every capability.
RUN curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs \
        | sh -s -- -y --no-modify-path --profile minimal \
            --default-toolchain "${RUST_VERSION}" \
            --component clippy \
            --component rustfmt \
    && chmod -R a+rwX /usr/local/rustup \
    && chmod -R a+rX /usr/local/cargo \
    && /usr/local/cargo/bin/rustc --version \
    && /usr/local/cargo/bin/cargo --version \
    && /usr/local/cargo/bin/cargo-clippy --version \
    && /usr/local/cargo/bin/rustfmt --version

# Node comes from nvm, not Ubuntu's archive, which carries a version older than
# the one the repository builds against. NVM_DIR is a system path rather than
# ~/.nvm because the harness mounts the home volume over /home/agent, so a copy
# installed under it at build time would vanish on the first container.
#
# NVM_SYMLINK_CURRENT keeps $NVM_DIR/current pointing at whichever version
# `nvm use` last selected. One PATH entry then stays right across `nvm install`
# and `nvm use 20`, which a hard-coded versions/node/v24.x/bin path would not.
# The symlink exists from this layer on, because `nvm install` runs `nvm use`.
#
# PROFILE=/dev/null stops the installer editing root's shell profile: the
# container runs commands as an arbitrary UID with no profile of its own, and
# `node` on PATH is what has to work, not a sourced nvm.sh.
#
# The install tree is made writable so the invoking user can `nvm install`
# another version at runtime; the sandbox still drops every capability.
# PATH is extended here for the layers below, which run npm and pnpm before the
# runtime ENV near the end of the file replaces it with its own list.
ENV NVM_DIR=/usr/local/nvm \
    NODE_VERSION=24 \
    NVM_SYMLINK_CURRENT=true \
    PATH=/usr/local/nvm/current/bin:${PATH}

RUN mkdir -p "${NVM_DIR}" \
    && curl -fsSL https://raw.githubusercontent.com/nvm-sh/nvm/v0.41.0/install.sh \
        | PROFILE=/dev/null bash \
    && . "${NVM_DIR}/nvm.sh" \
    && nvm install "${NODE_VERSION}" \
    && nvm alias default "${NODE_VERSION}" \
    && chmod -R a+rwX "${NVM_DIR}" \
    && "${NVM_DIR}/current/bin/node" --version \
    && "${NVM_DIR}/current/bin/npm" --version

# pnpm is not in Ubuntu's archive, so it installs from the npm that ships with
# the node above, into that node version's bin directory on PATH.
#
# PNPM_HOME is /home/agent/.local/bin, which the harness already puts first on
# PATH, so `pnpm add -g` needs no shell setup. The store stays under
# /home/agent — the home volume — so installs survive a container recreation.
ENV PNPM_VERSION=10 \
    PNPM_HOME=/home/agent/.local/bin

RUN npm install -g "pnpm@${PNPM_VERSION}" \
    && mkdir -p "${PNPM_HOME}" \
    && pnpm --version \
    && node --version

# mdbook builds `docs/` for `make docs`, which is the check for the repository's
# rule that a behaviour change updates its page. It is a Rust binary, not a
# toolchain component, so it installs through cargo rather than rustup.
#
# No version pin: `.github/workflows/ci.yml` asks `peaceiris/actions-mdbook` for
# `latest`, and an image that pinned a different one would disagree with CI about
# whether a page builds. Drop this block if a sandboxed command should never build
# the book — it is a documentation tool, not part of compiling the project.
#
# The crate cache is removed afterwards: it is build scratch, not image content,
# and an agent that installs another binary re-fetches what it needs. Nothing
# between the `&&`s may be a comment — a `#` there would end the whole shell line.
RUN /usr/local/cargo/bin/cargo install mdbook --locked \
    && /usr/local/cargo/bin/mdbook --version \
    && rm -rf /usr/local/cargo/registry /usr/local/cargo/git

# Poetry installs through pipx, which is why the apt list above has it.
#
# PIPX_HOME and PIPX_BIN_DIR are set for this layer only, not as image ENV. The
# defaults are under /home/agent, and the harness mounts the home volume over
# that path, so an app installed there at build time would vanish on the first
# container. Installing into /opt keeps the venv in the image layer, where the
# runtime PATH already finds /usr/local/bin/poetry. Leaving the variables unset
# at runtime also means `pipx install <tool>` inside a command uses the defaults
# again and lands in the writable home volume.
#
# The container runs as an arbitrary host UID, so the venv is made readable and
# its executables runnable for every user; nothing in it is writable.
#
# Poetry's own state stays at ~/.cache/pypoetry, inside the home volume, so a
# project virtualenv it creates survives a container recreation.
ENV POETRY_VERSION=2.5.1

RUN PIPX_HOME=/opt/pipx PIPX_BIN_DIR=/usr/local/bin \
        pipx install "poetry==${POETRY_VERSION}" \
    && test -x /usr/local/bin/poetry \
    && chmod -R a+rX /opt/pipx \
    && poetry --version \
    && rm -rf /root/.cache/pip

# A named account, not a fixed identity: the container is created with the
# host's UID:GID, and a preparation exec chowns /home/agent to that owner. The
# account exists so HOME resolves and `whoami` is not root when the image is
# inspected or run by hand.
#
# This runs before the runtime ENV below on purpose, and calls the tools by
# absolute path. groupadd and useradd live in /usr/sbin, which the runtime PATH
# intentionally leaves out, so a bare `groupadd` fails with exit 127 here.
RUN test -x /usr/sbin/groupadd \
    && test -x /usr/sbin/useradd \
    && /usr/sbin/groupadd --gid 10001 agent \
    && /usr/sbin/useradd --uid 10001 --gid agent --create-home \
        --home-dir /home/agent --shell /bin/bash agent \
    && mkdir -p /workspace /home/agent/.cargo /home/agent/.cache \
    && chown -R agent:agent /home/agent

# The runtime environment. The harness replaces HOME, CARGO_HOME, and the cache
# variables with mounted volumes; these values keep an interactive `docker run`
# usable without one. /usr/sbin is left out on purpose: a sandboxed command has
# no use for the account-management tools.
ENV HOME=/home/agent \
    USER=agent \
    LOGNAME=agent \
    PATH=/home/agent/.local/bin:/usr/local/nvm/current/bin:/usr/local/cargo/bin:/usr/local/bin:/usr/bin:/bin \
    TMPDIR=/tmp \
    XDG_CACHE_HOME=/home/agent/.cache \
    CARGO_HOME=/home/agent/.cargo

WORKDIR /workspace

USER agent

# The harness sets its own command; this only makes a bare `docker run` stay up
# long enough to exec into.
CMD ["sleep", "infinity"]
