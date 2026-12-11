# MicroVM sandbox

The `microvm` mechanism runs each chat session's sandboxed `shell` commands in one
[microsandbox](https://github.com/superradcompany/microsandbox) virtual machine:
libkrun on Hypervisor.framework on macOS, and on KVM on Linux. The guest runs its
own `dockerd`, so the agent uses `docker` and `docker compose` directly to validate
what it builds. Robi starts, stops, and isolates the VM. It does not manage
services.

It is a third value of `sandbox_mechanism`, beside `os` (the default) and
`container`. Nothing about `os` or `container` changes: a workspace that keeps
either never loads the VM code. The code is in
`crates/robi/src/agent/sandbox/microvm/`.

A session keeps the mechanism it started with: the first sandboxed command stores
it on the session row, and a chat's row cannot change afterwards. So the card
that offers the workspace's own `mechanism` is shown only before that first
command, and switching a chat from `container` to `microvm` means a new chat. The
VM's disks and network grant belong to one mechanism, which is why.

What every mechanism shares (the profile, the floor, the network rule, and
`.robi/sandbox.toml`) is in [Sandboxing](sandbox.md). The tool contract is in
[shell-tool.md](shell-tool.md). The container mechanism this page is compared
against is [container-sandbox.md](container-sandbox.md).

## What this page does not cover

| Topic | Where it belongs |
|---|---|
| `ShellAccess`, `read_paths`, `write_paths`, `unsandboxed` | [shell-tool.md](shell-tool.md). This page adds a mechanism, not an argument |
| The secret proxy (`secret_env`) | Not built. It writes raw values to disk and has the inner-container CA problem, so it needs its own plan |
| Port forwarding to the host | Not built. The agent validates from inside the guest |
| A root session of the main checkout | Refused, see [Which sessions can use it](#which-sessions-can-use-it) |

## The rule: the host draws every boundary

Docker needs root, and so does anyone in the `docker` group. To use Docker the
agent's commands run as root in the guest, so **anything the guest sets up, the
agent can undo**:

- a guest bind of `/dev/null` over `/workspace/.env` is removed with `umount`;
- a guest tmpfs over `.robi/worktrees` is removed the same way;
- a guest `mount -o ro` is reversed with `mount -o remount,rw`;
- the virtio-fs tag behind `/workspace` can be mounted a second time at `/mnt`,
  where none of the guest's overlays apply (a spike confirmed this);
- a privileged inner container (`docker run --privileged`) has the same powers.

The container mechanism does not face this: its commands run as the host UID with
no capabilities, and Docker builds the mount table outside the container. Here the
only boundaries that hold are the ones the **host** enforces:

1. **The share table**: which host directories the virtio-fs server exports, and
   whether each is read-only. Read-only holds against a guest `remount,rw`
   (confirmed by a spike).
2. **The network policy**, enforced by microsandbox's network stack on the host.
3. **The process environment and arguments** the host hands the VM.
4. **The VM's own disks**, which belong to that VM alone.

A boundary that can only be drawn in the guest is not drawn at all. The command is
refused, and the refusal says why and names the mechanism that can do it. There are
no guest-side masks.

## Which sessions can use it

microsandbox has no exclude or hide option on a share, so a path inside a shared
directory cannot be hidden. Only a session whose share table needs nothing hidden
runs:

| Session | Allowed | Why |
|---|---|---|
| In its own worktree (`workspace_floor: false`) | yes | No floor inside the tree. `.git` is a pointer file, and the directory it names is shared on its own, read-only |
| Root session of the main checkout | **no** | The share would expose `.git` writable, other sessions' trees, and every floor file |
| A session with a `deny_reads` or `deny_writes` path inside a share | **no** | The host cannot enforce it and the guest cannot be trusted to |
| A session whose directory grant contains a floor file that was not granted by name | **no** | Closes the floor-in-a-grant gap the container mechanism had |

## The share table

`ShareTable::build(profile, protected)` in `shares.rs` is a function of the
profile. It canonicalises, walks the floor over grants, and reads the shared git
config, so callers run it on the blocking pool.

| Share | Host source | Guest path | Mode |
|---|---|---|---|
| The worktree | the tree, canonical | `/workspace` | `rw` in Agent, `ro` in Ask and Plan |
| Plan's `.robi/plans` | the session root's `.robi/plans` | `/workspace/.robi/plans` | `rw`, nested over the `ro` tree |
| Common git directory | the directory `.git` names | the same host path | `ro` |
| Grants outside the tree | not shared | — | Dropped by `Profile::without_outside_grants` in `sandbox::launch`, as for the container |

Every workspace share sets `HostPermissions::Mirror`, so `chmod` and the executable
bit reach the host. The default keeps guest modes in an overlay, which left
`node_modules/.bin` unrunnable on the host.

The refusals, each with its own message and its own test:

1. **Root session**: the main checkout, or any profile asking for the floor inside
   its tree.
2. **No ancestors of protected trees.** A source that equals or contains `/`,
   `$HOME`, a credential directory (`~/.ssh`, `~/.aws`, `~/.kube`, `~/.gnupg`,
   `~/Library/Keychains`, `~/.robi`), the microVM state directory, or `/var/run`
   (the host Docker socket) is refused. A grant of `~` no longer mounts `~/.ssh`.
3. **No sharing the main checkout.** A source that contains it is refused.
4. **A file grant is skipped**, not refused: only directories can be shared, and
   a file inside the tree is exported with it. A session is never refused over a
   granted file such as the tree's `.env`.
5. **The floor applies to grants.** `masks::floor_files` walks each directory
   grant; a floor file that was not granted by name refuses the share.
6. **Deny rules inside a share** refuse.
7. **No credentials in the shared git config.** A `remote.*.url`, `pushurl`, or
   `url.*.insteadOf` with userinfo refuses and names the remote. For `http` and
   `https` any userinfo counts, because a token is often the user name; for other
   schemes only a `user:password` pair does, so `ssh://git@host` passes.
8. **Nesting.** A `rw` share inside a `ro` share is allowed (Plan mode): a guest
   that unmounts it sees the `ro` directory beneath. A `ro` share inside a `rw` one
   is refused, because the parent already exposes the path for writing.

`services` and `service_network` are refused too (`policy::check_config`): they name
hosts on the container's Docker network, and nothing on the host network is
reachable from the guest. Run the service in the sandbox with `docker compose`.

So is an image that names a host path (`policy::check_image`, checked again in
`spec::builder`): `/`, `~`, `.`, `..`, and anything starting with `/`, `./`,
`../`, or a drive letter. microsandbox reads such a string as a host directory to
bind as the guest's root filesystem, or a `.raw`/`.qcow2`/`.vmdk` file to boot as
its disk. Either would export host files outside the share table to a guest where
the agent is root, so only a registry reference reaches `SandboxBuilder::image`.

The table is sorted by guest path, so the order of grants does not matter, and
hashed. The hash is part of the VM's identity.

## Identity and recreation

A VM's shares, network policy, and resources are fixed when it boots. Each `exec`
rebuilds three inputs and compares them with the running VM's:

- the share table hash, which covers `WriteAccess`, grants, and the floor walk;
- the egress posture;
- the resolved `Config` (image, memory, CPUs).

Any difference stops the VM and boots a new one before the command runs. The disks
survive, so only the boot repeats. This is also how Ask and Plan get a read-only
tree: the table differs, so the VM does.

A floor file created in a granted directory *after* the VM booted is caught by the
next `exec`'s walk. One that a background process in the guest reads *between* two
calls is not. The container mechanism has the same window.

## Environment

- `msb` inherits the environment of the process that spawns it, provider keys
  included, and the SDK has no option to clear it. Robi points the SDK
  at a generated wrapper, `runtime/msb-robi`, that runs the real `msb` under
  `env -i` with an allowlist: `MSB_HOME`, `MSB_LIBKRUNFW_PATH`, `MSB_AGENTD_PATH`,
  `MSB_PATH`, and a fixed `PATH`. The wrapper is tested against a stand-in `msb`. It names
  the **canonical** path of `msb`: a process preflights once, so a wrapper
  rewritten through a linked runtime directory (as the ignored test suites do)
  and left pointing into a deleted scratch home would break every later boot with
  microsandbox's "does not advertise protected sandbox state" upgrade error.
- The guest environment is the image's own `ENV`, overridden by `spec::guest_env`:
  `HOME=/root` and a short list of fixed names, plus `[env]` from `sandbox.toml`
  through the same secret filter the container uses. `PATH` is not one of them, so
  the image's applies (see [What a custom image must contain](#what-a-custom-image-must-contain)).
  The host environment is never copied. `DOCKER_HOST` is
  unset, so the guest daemon's default socket is used.
- `~/.docker/config.json` (registry credentials) is never shared or copied. A
  private-registry image needs a later, explicit grant.

## Docker in the guest

- The default image is `robi/agent-docker:1`: the agent base plus Docker Engine,
  the compose plugin, and `dockerd-entrypoint.sh`
  (`resources/docker/agent-docker.Dockerfile`). microsandbox cannot build images, so
  it is published for arm64 and amd64 by
  `.github/workflows/agent-docker-image.yml`. A workspace can boot another one: see
  [The image](#the-image).
- `msb create` does not run the image's `CMD`, so Robi starts `dockerd` after every
  boot and waits for `docker info`.
- `/var/lib/docker` is an ext4 disk owned by the VM, never a virtio-fs share:
  overlayfs cannot use virtio-fs as its upper directory, and a share would expose
  the layer store to other VMs.
- Inner containers inherit the guest's view. `docker run -v /workspace:/w` works,
  and `-v /:/host` reaches only the guest's own root, whose host-backed parts are
  exactly the share table. `--privileged` inside the guest gives the powers the
  agent already has as guest root, and no more.

## The image

The VM never boots the container's image. `sandbox_image` and the top-level `image`
of `sandbox.toml` name a container image with no `dockerd`, so they apply to the
`container` mechanism only. The VM's image comes from, narrowest last:

1. the default, `robi/agent-docker:1`;
2. the global `sandbox_microvm_image`, a registry reference;
3. the `[microvm]` table of a trusted `.robi/sandbox.toml`, which sets **one** of
   `image` (a registry reference) or `image_archive` (a local archive).

```toml
[microvm]
image_archive = ".robi/images/agent.tar"
```

`image_archive` is a `docker save` tarball or an OCI image-layout archive. A
relative path is joined to the workspace root, the main checkout for a worktree
session too. An absolute path is allowed; `~` is not expanded and is refused.
Robi never reads the host Docker daemon.

**The path is a boundary; the contents are not.** The agent is root in the guest
whatever the image holds, so an image cannot widen a host boundary. But a string
microsandbox reads as a path becomes a host export:

- An image **reference** that looks like a host path (`/`, `~`, `.`, `..`, or
  anything starting with `/`, `./`, `../`, or a drive letter) is refused by
  `config::resolve`, by the settings service, by `policy::check_config`, and again
  in `spec::builder`. microsandbox would otherwise bind that directory as the
  guest's root filesystem, or boot a `.raw`/`.qcow2`/`.vmdk` file as its disk,
  outside the share table.
- An **archive** is canonicalised (links followed) and must be a regular file. It
  is refused inside the credential directories (`~/.ssh`, `~/.aws`, `~/.robi`,
  and the rest) and `~/.robi/microvm/`, because its bytes become the guest's
  filesystem. Elsewhere, `~/images/` included, is fine.

### Import (`image.rs`)

1. **Digest.** `~/.robi/microvm/images.json` keeps each archive's SHA-256 by
   canonical path while its size, mtime, and inode are unchanged, so a
   multi-gigabyte archive is hashed once per change and every other call costs a
   `stat`.
2. **Tag.** The archive boots as `robi-local/w<workspace scope>:<first 16 hex of
   the SHA-256>`. The tag is part of the VM's identity, so a rebuilt archive
   reboots the VM on the next call; a touched but identical one does not. The
   docker and home disks carry over.
3. **Load.** When the tag is not cached, `Image::load` imports the archive into
   microsandbox's cache under `MSB_HOME`. The archive's own `RepoTags` are then
   untagged: an archive tagged `robi/agent-docker:1` would otherwise replace the
   image every other workspace boots. An image whose architecture is not the
   host's is removed and refused with the `--platform` to rebuild with.
4. **Clean up.** This workspace's earlier `robi-local` tags are removed one by one
   (forced: a running VM keeps its backing). Never `Image::prune`, which deletes
   every image no VM is using at that moment, the pulled default included.
5. **Boot.** An archive boots with `PullPolicy::Never`, so a missing tag fails
   rather than asking a registry for a name a workspace chose. A reference boots
   with `IfMissing`.

The first command after an import carries a notice in its tool result, `Imported
<path> (sha256 <prefix>) as the microVM image.`, so the user sees when the image
changed.

### Running binaries from a share

Every share is mounted `nosuid`, and that is load-bearing rather than hardening.
microsandbox hides a set of security xattrs from the guest, and since 0.7.16 it
answers `EACCES` for them where the guest expects `ENODATA`. `execve` reads
`security.capability` to compute file capabilities, and treats any error but
`ENODATA` as a reason to abort, so a binary on a virtio-fs share fails with
`EACCES` while a script beside it runs: a script's capabilities come from its
interpreter, which lives on the root filesystem. On a `nosuid` mount the kernel
skips that read.

The symptom misleads. The error looks like `noexec` or a permission bit, and the
workaround of copying the binary to `/tmp` and pointing an environment variable at
it appears to confirm it, but the mount options are `rw,relatime`. Tools that run a
native binary out of `node_modules` (`esbuild`, `playwright-core`, `puppeteer`) hit
it first. Tracked upstream as microsandbox #2121, fixed after 0.8.4.

### Trust

`sandbox.toml` contributes nothing until it is acknowledged, and the
acknowledgement covers its text: `image_archive` is included, the archive's bytes
are not. The agent can write the workspace, so it can replace the archive and the
next boot uses it. That is the same exposure as editing a `Makefile` a later
session runs, and it widens no host boundary; the import notice makes it visible.

### What a custom image must contain

`dockerd_script` and `QUIESCE_SCRIPT` rely on:

- `/bin/sh`, `setsid`, `tail`, `sleep`, `sync`, `cat`, and `kill`;
- `dockerd`, `docker`, and `dockerd-entrypoint.sh` on `PATH`, as in
  `resources/docker/dockerd-entrypoint.sh`;
- the host's architecture (`arm64` on Apple silicon);
- a `PATH` in its `ENV` that names its tools. The guest uses the image's `PATH`
  as is: Robi sets `HOME`, `USER`, `LOGNAME`, `TMPDIR`, `LANG`, and the git config
  variables on top of the image's `ENV`, never `PATH`. In a derived image, extend
  the base's (`ENV PATH=/root/.local/bin:${PATH}:/usr/local/sbin:/usr/sbin:/sbin`)
  rather than writing a fixed list, or the base's tool directories drop off.
  Robi's own scripts append the system directories themselves, so `dockerd` finds
  `iptables` even when the image's `PATH` omits `/usr/sbin`;
- nothing it relies on under `/root`: that is the VM's own home disk, mounted
  over the image's `/root`. Install into `/usr/local`, `/opt`, or another
  system path, readable by root.

A tool that resolves only through a `PATH` entry is invisible to a probe that
lists `/usr/local/bin` and the other usual directories first. That is how an
agent concludes pnpm is missing and tries to install it. Link such a tool into
`/usr/local/bin` as well: it is on every `PATH` a caller can have, and it is
where the probe looks. `agent-docker.Dockerfile` does this for nvm's node, npm,
and pnpm. To see what the guest really gets, set `PATH` under `[env]` in
`sandbox.toml`; that overrides the image's, and `pnpm: not found` then tells you
which half is wrong.

Tools installed for a non-root user in the base work as they are: the agent is
root, and root reads them, so there is nothing to reinstall.

Start `FROM robi/agent-docker:1` and add to it. Without `dockerd` the boot fails
with "dockerd did not start".

## Disks and state

Everything Robi keeps for the mechanism is under `~/.robi/microvm/`, inside a
credential directory, so check 2 can never export it.

```text
~/.robi/microvm/
  runtime/                  msb, libkrunfw, runtime.sha256, the wrapper
  msb/                      microsandbox's home (MSB_HOME): configs, OCI cache, logs
  workspaces/<hash>/        one per main checkout
    docker.seed.img         the last cleanly stopped session's docker disk
    home.seed.img           the same for /root
  sessions/<session-id>/
    docker.img              this session's /var/lib/docker
    home.img                this session's /root
    run.pid                 Robi's pid and the sandbox name
```

- **A disk belongs to one VM.** Two sessions never mount one ext4 image: two
  `dockerd`s on one disk corrupt it, and so does a shared `/root`. Each session
  gets a copy of the workspace's seed (`std::fs::copy`, which clones on APFS and
  reflink-capable filesystems), or a blank sparse ext4 image from microsandbox's
  own formatter when there is no seed.
- **Seed promotion.** On a clean stop, the session's disk becomes the seed, unless
  a newer seed was written since it was cloned. Image pulls are paid once per
  workspace.
- **The isolation unit is the workspace.** A volume in the seed, a Postgres volume
  say, reaches later sessions of the same workspace and never another. The plan
  specified one `home.img` per workspace; two live sessions would then share an
  image, so `/root` is seeded the same way as the docker disk.
- **`MSB_HOME` is `~/.robi/microvm/msb`**, and the preflight checks its length
  (64 bytes) rather than letting `create` fail on a 104-byte socket path.
- **Session delete** removes the VM, `sessions/<id>/`, and
  `msb/sandboxes/<name>/`, which holds `exec.log` (every command's output) and the
  writable `guest-state`. The workspace seeds stay.

## Network

| Setting | Guest policy |
|---|---|
| Default | No network device |
| An approved `network: "unrestricted"` call | `public` for the rest of the session |
| `sandbox_network = "off"` | `public` for every call |
| `services` or `service_network` | Refused |
| An image that names a host path | Refused |

These are denied in **every** row, as explicit rules ahead of the allow (first match
wins): the host (the gateway, so `robi-api` on `127.0.0.1:1431`), loopback, private
ranges, link-local, and cloud metadata. A sandbox that can reach the API can approve
its own escalations. `policy.rs` only ever uses `none` or `public`: microsandbox's
`host` and `all` postures reach a listener bound to the host's loopback.

One rule sits ahead of those denies: `udp/tcp` port `53` to the `host` group. The
guest's resolver is the sandbox gateway, so a deny-by-default policy that blocks the
whole `host` group also blocks name resolution, and every lookup answers NXDOMAIN.
The guest then reports `ENOTFOUND` with the network open, which reads like a policy
that failed to open rather than one that opened too little.
`NetworkPolicy::from_profiles` adds this rule itself; a policy built by hand from
`default_deny()` does not, so `spec.rs` adds it explicitly.

That rule needs its own `egress` closure. Protocol and port state stick to the
`RuleBuilder`, so a rule committed later in the same closure inherits them, and
`port(53)` sharing a closure with `allow_public()` allows public traffic on port 53
only. The failure is quiet and one-sided: DNS resolves, and every HTTPS connection is
refused at once, which reads like a routing fault rather than a policy that opened
too little. Each rule set therefore gets its own closure, ordered DNS allow, denies,
allow.

The policy cannot change on a running sandbox, so the first approved call recreates
the VM once with `public`, and the session keeps it. The grant is recorded on the
session's sandbox entry, outside the VM, so a reaped or recreated VM comes back
open and a new session starts closed. The approval card says the grant lasts for the
session, and the tool result for the approving call carries a `notice` saying the
network is now open. The installed packages in the root disk's overlay do not
survive the recreation; the docker disk does. A Robi restart forgets the grant and
asks again.

`docker pull` is egress, so a session on the default policy cannot pull. The first
`docker compose up` in a workspace needs an approved call; after that the seed has
the images.

## Lifecycle, orphans, and the runtime

- One VM per session, created on the first sandboxed command and reused. It stops
  on session delete, after ten idle minutes (the container reaper's `IDLE_TIMEOUT`,
  shared), and on a clean exit. Every stop asks `dockerd` to finish and runs
  `sync` first, so the disk is consistent when it is promoted.
- VMs are created attached, never detached. The SDK then gives `msb` a watchdog pipe
  that closes when Robi dies, `SIGKILL` included. `run.pid` and a startup sweep
  are the backstop: a VM whose Robi pid is gone is killed.
- The preflight (`runtime.rs`) refuses, with the setting to change, on an Intel Mac,
  on Linux without a usable `/dev/kvm`, on a missing runtime, on a runtime whose
  files no longer match `runtime.sha256`, on a bundled `msb` without
  `com.apple.security.hypervisor`, and on an `MSB_HOME` that is too long. A refused
  preflight never falls back to `os` or to the host.
- `microsandbox` is pinned to `=0.8.4` with `default-features = false` and
  `features = ["local", "net"]`. With that, `cargo build -p robi` needs neither
  libkrun nor `msb` (confirmed by a build with no runtime present), and CI
  builds without them. The SDK spawns a separate `msb` process. Robi never calls
  `setup::ensure_runtime()`. `make microvm-runtime` fetches the pinned release,
  checks it against the release's own `checksums.sha256`, and writes
  `runtime.sha256`.
- The SDK's future types are deep enough to overflow the compiler's `Send` check
  where `shell` is awaited inside the recursive worktree merge futures, so
  `microvm::launch` returns a boxed future. Keep it boxed.

## Logs

Provisioning logs at `info` (the default, `robi=info`), with `session` on every line
and `elapsed_ms` per phase, so a slow boot shows where its time went. They go to the
log file under `~/.robi/logs/` and, in debug builds, to stderr.

| Message | When | Fields |
|---|---|---|
| `no microvm running; booting one` | first command, or after an idle reap | |
| `microvm inputs changed; replacing the vm` | the identity changed | `changed`: `shares`, `egress`, `image`, `config` |
| `microvm boot starting` | | `image`, `pull`, `egress`, `shares`, `memory_mb`, `cpus` |
| `microvm runtime ready` | preflight (once per process) and SDK set-up | `elapsed_ms` |
| `hashed a microvm image archive …` | an archive's size, mtime, or inode changed | `archive`, `bytes`, `elapsed_ms` |
| `importing` / `imported a microvm image archive` | the archive's tag is not cached | `tag`, `bytes`, `references`, `elapsed_ms` |
| `microvm image archive ready` | every boot from an archive | `imported`, `tag`, `elapsed_ms` |
| `microvm disks ready` | | `docker`, `home`: `kept`, `cloned from seed`, or `blank` |
| `microvm created` | `create` returned; includes pulling a registry image that is not cached | `elapsed_ms` |
| `dockerd ready` | | `elapsed_ms`, `budget_ms` (60 s) |
| `microvm boot finished` / `microvm boot failed` | | total `elapsed_ms`, and `err` |
| `microvm stop starting` → `dockerd quiesced` → `microvm stopped` → `microvm disks promoted …` → `microvm stop finished` | replacing, reaping, or deleting | `promote`, per-phase `elapsed_ms`, `total_ms`, `clean` |
| `stopped an idle microvm` | the reaper | `idle_seconds` |

These are `warn`: `dockerd` ready but past half of its 60 s budget; `dockerd` not
ready; the quiesce timing out or failing (the disks are then not promoted); the
VM not stopping within `STOP_TIMEOUT` (30 s) and being killed; and a command
hitting its `shell` timeout (`timeout_secs`). `already imported` is `debug`.

To see only these lines, `RUST_LOG=robi::agent::sandbox::microvm=info`.

## Tests

- Unit tests in `shares.rs`, `policy.rs`, `disk.rs`, `runtime.rs`, `spec.rs`, and
  `mod.rs` need no VM and run under `make test`: each refusal, the identity hash
  changing on grant, deny, and `WriteAccess`, the policy table with the host denied
  in every row, seed promotion, the preflight, and the env-scrubbing wrapper.
- `crates/robi/tests/microvm_leaks.rs` is `#[ignore]`. It boots a real VM over a
  scratch worktree with planted secrets, and as guest root and from a
  `--privileged` inner container asserts that remounting every tag shows nothing
  beyond the share table, planted secrets are unreachable by any path, `ro` shares
  reject writes after a remount, the sentinel environment variable is absent, the
  host, gateway, private ranges, and metadata are unreachable with the network open,
  and a second workspace sees neither volumes nor `/root`. Run it with
  `make microvm-runtime` done and the guest image pulled:

  ```sh
  cargo test -p robi --test microvm_leaks -- --ignored --test-threads=1
  ```

## Verification status

The share table, policy, disks, preflight, wrapper, and builder are covered by unit
tests. The boot path itself, `dockerd` start-up, the exec stream, the stop and
promote sequence, and the whole leak suite need a machine with the runtime, and have
**not** been run against this code. The behaviour it relies on was checked by hand on an
Apple silicon Mac with the `msb` CLI (microsandbox 0.8.4); the SDK calls here are checked by the compiler,
not by a boot. Not yet done: the same checks on Linux with KVM, notarisation of the
bundled `msb`, and bundling the runtime into the Tauri app.

## Rejected alternatives

- **A `microvm` Cargo feature.** The user decided on a normal dependency, so the
  rule that `tui` is the only feature holds.
- **Guest-side masks** (a generated file mounted over `.env`). The agent is root in
  the guest and removes them with `umount`.
- **Sharing the main checkout** and hiding `.git`, `.robi/worktrees`, and the floor
  inside it. No host-side exclude exists.
- **One `home.img` per workspace.** Two concurrent sessions would mount one ext4
  image. The seed-per-session scheme gives the same per-workspace isolation.
- **A global home or docker disk.** One workspace's volumes and shell history would
  reach every other's.
- **Host-network services.** `services` mapped to a `host` network profile exposes
  loopback, and with it `robi-api`.
- **Recreating the VM on every approved call and again afterwards.** It loses
  installed packages twice per call, and a `docker pull` mid-session would need a
  fresh approval each time.
