# Your own microVM image

Under `sandbox_mechanism = "microvm"`, each session runs in a virtual machine that
boots `cgundlach13/robi-agent-docker:0.1.0`. A workspace can boot its own image instead: one
pushed to a registry, or one built on your machine and never pushed.

The image has to run Docker, because the VM starts `dockerd` after every boot.
The easiest way to get there is to start from the default:

```dockerfile
FROM cgundlach13/robi-agent-docker:0.1.0
RUN apt-get update && apt-get install -y --no-install-recommends postgresql-client \
    && rm -rf /var/lib/apt/lists/*
```

The full list of what the image must contain is in
[What a custom image must contain](../design/tools/microvm-sandbox.md#what-a-custom-image-must-contain).

## From a local build

Build the image, then save it to a file. Robi does not read your Docker daemon, so
the file is how the image reaches the VM:

```sh
docker build --platform linux/arm64 -t acme/agent:dev -f agent.Dockerfile .
docker save acme/agent:dev -o .robi/images/agent.tar
```

Use `linux/arm64` on Apple silicon and `linux/amd64` on an x86 Linux host. An image
built for the other architecture is refused when it is imported.

Point the workspace at the file in `.robi/sandbox.toml`:

```toml
[microvm]
image_archive = ".robi/images/agent.tar"
```

A relative path starts at the workspace root, even for a session in its own
worktree. An absolute path works too, such as `/Users/me/images/agent.tar`; `~`
is not expanded. An OCI image-layout archive (`docker buildx build --output
type=oci,dest=agent.tar`) works the same way.

The file is read only once **Settings → Sandbox → Project files** is on and you
have accepted this `sandbox.toml`. On the next sandboxed command, Robi imports the
archive into the VM's own image cache and says so in the command's result:

```text
Imported /path/to/repo/.robi/images/agent.tar (sha256 3f2a9c01b7e4) as the microVM image.
```

Rebuild and save again whenever you change the image. Robi notices that the
file's contents changed, imports it again, and restarts the session's VM on the
next command. The VM's Docker cache and `/root` survive the restart. Saving
identical contents again changes nothing.

An archive can be large. Add `.robi/images/` to `.gitignore` unless you mean to
commit it.

## From a registry

```toml
[microvm]
image = "ghcr.io/acme/agent-docker:3"
```

To use one image on every workspace, set **Settings → Sandbox → MicroVM → Image**
(`sandbox_microvm_image`) instead. A workspace's `[microvm]` table wins over it.
Private registries are not supported yet.

## What is refused

- Both `image` and `image_archive` in one table.
- An `image` that is a path, such as `/` or `./rootfs`. Use `image_archive` for a
  file.
- An archive that is a directory, or that sits in `~/.ssh`, `~/.aws`, `~/.robi`, or
  the other credential directories.

The top-level `image` key in `sandbox.toml`, and `sandbox_image`, are for the
`container` mechanism only. The VM never boots them.
