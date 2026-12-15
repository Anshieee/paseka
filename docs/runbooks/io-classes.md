# Runbook: IO and CPU classes of the paseka units and Hive heads

A procedure run on a live host, never in CI: the owner, or an agent on the owner's word, runs it on the deployment host as the account that runs the paseka
units. It puts the class slices of ADR-0103 in force: it delegates the io controller to the user
manager if it is missing, gives `paseka.toml` the disk's values, installs the slices, removes the
drop-ins that would override them, and checks the caps the kernel applies. Section 1 is
the reference for reading the classes at any time.

Placeholders. Fill them on the host only; never write a value into this repository.

| Placeholder | Meaning |
|---|---|
| `<PASEKA_CHECKOUT>`, `<RELEASE_DIR>` | A checkout of the release's commit and the release directory, as in `docs/dev/runbooks/mvp-pilot-cutover.md` 1.3. |
| `<CONFIG_HOME>` | `$XDG_CONFIG_HOME` of the account (default `$HOME/.config`). |
| `<UID>` | The account's uid (`id -u`). |
| `<DEVICE>` | The whole block device the data's filesystem sits on, such as `/dev/vdz`: `findmnt -no SOURCE -T <data dir>`, and for a partition its disk, `lsblk -no PKNAME <source>`. A device-mapper device (LVM, crypt) is named itself: the slice's reads are throttled and counted there, not on the disk below. |
| `<READ_IOPS>`, `<WRITE_IOPS>` | What `<DEVICE>` sustains in random 4 KiB reads and writes, from the provider's figure or a measurement with a random 4 KiB O_DIRECT reader. |
| `<HIVE_CONFIG>` | The Hive's config file (`HIVE_CONFIG` of the dispatcher). |
| `<MANAGER>` | `/sys/fs/cgroup/user.slice/user-<UID>.slice/user@<UID>.service`. |
| `<RUNTIME>` | `$XDG_RUNTIME_DIR` of the account (`/run/user/<UID>`). |
| `<SLICE>` | One of `paseka.slice`, `hive.slice`, `hive-heads.slice`, `hive-urgent.slice` and `background.slice`. |
| `<KEY>=<VALUE>` | A key of a slice the host keeps that is no CPU or IO key, such as the heads' memory ceiling `MemoryHigh`. |

## 1. The classes and how to read them

| Class | Slice | Members | Caps |
|---|---|---|---|
| interactive | `paseka.slice` | paseka-engine, paseka-inbox, paseka-tg, paseka-plugins, paseka-api, paseka-memory, paseka-hive-mcp, paseka-garden, paseka-uncertain, paseka-hive-watchdog, paseka-alert@, and the hive's dispatcher paseka-hive (nice 5, idle IO class) | none |
| Hive heads | `hive-heads.slice` | every head and script of the hive, idle IO class, nice 10 | `CPUWeight=50`, `CPUQuota` half the CPUs, 33 % of the read and 20 % of the write IOPS |
| urgent owner heads | `hive-urgent.slice` | the urgent-lane runs, `CPUWeight=1000`, best-effort IO class at level 0 | `CPUWeight=1000`, 15 % and 10 % |
| background | `background.slice` | paseka-night, paseka-connectors and its runs, paseka-backup, paseka-backup-replicate, paseka-backup-replica-watch, paseka-backup-replica-check, paseka-hive-steward, paseka-hive-rotation, the host's own backups, imports and other batch work, idle IO class | `CPUWeight=1`, `CPUQuota` a quarter of the CPUs, 25 % and 20 % |

`hive-heads.slice` and `hive-urgent.slice` lie under `hive.slice`, which has `CPUWeight=30` and
no cap: the whole hive yields the CPU to `paseka.slice` and `app.slice` at 100. Their cgroups are
`<MANAGER>/hive.slice/hive-heads.slice` and `<MANAGER>/hive.slice/hive-urgent.slice`, the
others `<MANAGER>/<slice>`. A slice's cgroup exists while a unit runs in it.

A CPU or IO key is one whose name starts with `CPU`, `IO`, `AllowedCPUs`, `StartupCPU`,
`StartupIO` or `StartupAllowedCPUs`. The slice files set those; any other key the host needs on a
slice lives in a host drop-in `<CONFIG_HOME>/systemd/user/<SLICE>.d/<name>.conf`, which
`install.sh` never writes or removes.

- `systemctl --user show <slice> -p IOReadIOPSMax -p IOWriteIOPSMax -p CPUQuotaPerSecUSec -p CPUWeight -p DropInPaths`:
  what systemd holds for the slice and every drop-in that changes it.
- `cat <cgroup>/io.max`: one line per capped device, `MAJ:MIN rbps=max wbps=max riops=N wiops=N`;
  empty when nothing caps it, missing when the io controller is not delegated.
- `cat <cgroup>/cpu.max`: `QUOTA PERIOD`, `max 100000` when there is no quota;
  `cat <cgroup>/cpu.weight` the weight.
- `cat <cgroup>/io.stat`: per device the cumulative `rbytes wbytes rios wios`. Two readings `T`
  seconds apart give the IOPS: `(rios2 - rios1) / T`. A capped slice under load stays at about
  its `riops`.
- `cat <cgroup>/io.pressure`: `some avg10` is the share of the last 10 s in which a task of the
  slice waited for IO; the interactive slice's is the owner's view. `full` counts the time all
  its tasks waited.
- `ls <MANAGER>/hive.slice/hive-heads.slice/`: the `hive-run-<id>.service` units now running.

Place the host's own background work in `background.slice`: a drop-in `Slice=background.slice`
with `IOSchedulingClass=idle` for its user units, or
`systemd-run --user --slice=background.slice -p IOSchedulingClass=idle -- <command>` for a one-off.

## 2. Host step

### 2.1 The io controller

```sh
cat <MANAGER>/cgroup.controllers
```

It must name `io`. If not, as root:

```sh
mkdir -p /etc/systemd/system/user@.service.d
printf '[Service]\nDelegate=cpu cpuset io memory pids\n' > /etc/systemd/system/user@.service.d/90-paseka-io.conf
systemctl daemon-reload
systemctl restart user@<UID>.service
```

The restart stops every user unit of the account; plan it with the owner. Rollback: remove the
drop-in, `systemctl daemon-reload` and restart `user@<UID>.service` again.

### 2.2 The disk's values

Add to `<CONFIG_HOME>/paseka/paseka.toml`, in this table form only:

```toml
[host.io]
device = "<DEVICE>"
read_iops = <READ_IOPS>
write_iops = <WRITE_IOPS>
```

### 2.3 Install the slices

```sh
cd <PASEKA_CHECKOUT> && deploy/install.sh <RELEASE_DIR>
```

It writes `paseka.slice`, `hive.slice`, `hive-heads.slice`, `hive-urgent.slice` and
`background.slice` into `<CONFIG_HOME>/systemd/user/` with the caps of section 1 and prints a line
when `[host.io]` is missing or the user manager has no io controller. Before it replaces a slice
file of other bytes, it prints `the new <SLICE> drops from <path>: <KEY>=<VALUE>; ...`, each
`Key=value` the installed file has and the new one lacks. Keep a named key the host needs that is
no CPU or IO key in a host drop-in (2.4).

### 2.4 Remove the drop-ins that override the classes

A slice's drop-ins live in three directories:

- `<CONFIG_HOME>/systemd/user/<SLICE>.d/`: written by hand or `systemctl --user edit`;
- `<CONFIG_HOME>/systemd/user.control/<SLICE>.d/`: written by `systemctl --user set-property`;
- `<RUNTIME>/systemd/user.control/<SLICE>.d/`: written by `systemctl --user set-property
  --runtime`, in force until removed or until the account's runtime directory goes.

A drop-in in any of them that sets a CPU or IO key overrides the installed caps: an empty
assignment such as `IOReadIOPSMax=` resets the list, drop-ins apply after the unit file, and
`user.control` wins over the same name in `<CONFIG_HOME>/systemd/user`. Remove each that exists:

- `<CONFIG_HOME>/systemd/user.control/background.slice.d/50-IOReadIOPSMax.conf`
- `<CONFIG_HOME>/systemd/user.control/background.slice.d/50-IOWriteIOPSMax.conf`
- `<CONFIG_HOME>/systemd/user.control/background.slice.d/50-IOReadBandwidthMax.conf`
- `<CONFIG_HOME>/systemd/user.control/background.slice.d/50-IOWriteBandwidthMax.conf`
- `<CONFIG_HOME>/systemd/user.control/hive-heads.slice.d/50-IOReadIOPSMax.conf`
- `<CONFIG_HOME>/systemd/user.control/hive-heads.slice.d/50-IOWriteIOPSMax.conf`
- `<CONFIG_HOME>/systemd/user/hive-heads.slice.d/20-iops-budget.conf`
- `<CONFIG_HOME>/systemd/user/hive-heads.slice.d/30-cpu.conf`
- the drop-in of `<CONFIG_HOME>/systemd/user/hive.slice.d/` that sets `CPUWeight=30`, the shipped
  weight of `hive.slice`
- `<RUNTIME>/systemd/user.control/hive.slice.d/50-CPUWeight.conf`
- any other drop-in of a `<SLICE>` in the three directories that sets a CPU or IO key
- a `Slice=` drop-in of `hive-run-.service`, if one exists: the dispatcher names each head's slice.

Keep a host drop-in that sets no CPU or IO key, such as
`<CONFIG_HOME>/systemd/user/hive-heads.slice.d/10-memory-high.conf` with the heads' `MemoryHigh`.
A key `install.sh` named as dropped in 2.3 that the host needs goes into one:

```sh
mkdir -p <CONFIG_HOME>/systemd/user/<SLICE>.d
printf '[Slice]\n<KEY>=<VALUE>\n' > <CONFIG_HOME>/systemd/user/<SLICE>.d/10-<name>.conf
```

`systemctl --user revert <SLICE>` removes the slice's `<SLICE>.d/` in all three directories at
once, host drop-ins included, and keeps the installed slice file, which has no vendor copy under
`/usr`. It is safe for a slice with no host drop-in to keep, such as `hive.slice` on the
deployment host; for a slice with one, such as `hive-heads.slice` with its `MemoryHigh`, remove
the overriding files one by one instead.

In `<HIVE_CONFIG>`, replace the `head_io_device`, `head_io_read_max` and `head_io_write_max`
lines, commented out or not, with `head_io_device` and the per-head `head_io_read_iops` and
`head_io_write_iops`, or delete them. The hive refuses a config that still names a bandwidth key,
`head_io_read_max` or `head_io_write_max`, or the removed `[admission]` keys `urgent_reserve` and
`urgent_max_step`: its dispatcher and commands, the install's `paseka-hive migrate` included,
fail with one error naming the file, the key and what replaced it.

### 2.5 Reload and check

```sh
systemctl --user daemon-reload
slices="paseka.slice hive.slice hive-heads.slice hive-urgent.slice background.slice"
systemctl --user show $slices -p Id -p DropInPaths
systemctl --user show $slices -p DropInPaths --value | tr ' ' '\n' |
  xargs -r grep -HE '^[[:space:]]*(Startup)?(CPU|IO|AllowedCPUs)'
```

`DropInPaths` may list only host drop-ins of 2.4, each under `<CONFIG_HOME>/systemd/user/`, and
the `grep` must print nothing: no remaining drop-in sets a CPU or IO key. `systemctl --user cat
<SLICE>` shows the slice file and each drop-in's lines under its path. With a head and a
background unit running:

```sh
cat <MANAGER>/hive.slice/cpu.weight
cat <MANAGER>/hive.slice/hive-heads.slice/io.max <MANAGER>/hive.slice/hive-heads.slice/cpu.max
cat <MANAGER>/background.slice/io.max <MANAGER>/background.slice/cpu.max
```

`hive.slice`'s weight is 30, `io.max` names the device of `<DEVICE>` with the `riops` and `wiops`
of section 1 and `cpu.max` the quota. Rollback: put the removed files back from the account's backup and
`systemctl --user daemon-reload`.
