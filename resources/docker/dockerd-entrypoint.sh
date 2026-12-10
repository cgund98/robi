#!/bin/sh
# Starts the guest's Docker daemon. Robi runs this once per VM boot and waits for
# `docker info`; the image CMD does not run under microsandbox's `create`.
#
# The data root is /var/lib/docker, which the host attaches as an ext4 disk owned
# by this VM alone. It is never a virtio-fs share: overlayfs cannot use virtio-fs
# as its upper directory.
set -eu

# cgroup v2 needs its filesystem mounted before dockerd looks for it.
if ! grep -q cgroup2 /proc/mounts; then
  mkdir -p /sys/fs/cgroup
  mount -t cgroup2 none /sys/fs/cgroup 2>/dev/null || true
fi

exec "$@" --host=unix:///var/run/docker.sock --storage-driver=overlay2
