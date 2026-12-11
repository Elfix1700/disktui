<div align="center">
  <h2>TUI for disk management and partitioning</h2>
</div>

> [!IMPORTANT]
> **This is a modified fork of [mkbula/disktui](https://github.com/mkbula/disktui).**
> It is not an upstream release. The upstream crates.io/AUR packages do **not**
> contain these changes. This fork adds:
>
> - rename filesystem labels with `r` (partitions and whole-disk filesystems)
> - `R` to resize and `s` to scan for new devices
> - privileged operations that authenticate **inside the TUI** through `sudo`
>   on a private pty, with `pkexec` fallback (fixes polkit's
>   `No session for cookie`)
> - `disktui-auth-check`, a Rust diagnostic for password/session problems
> - `Enter` focuses the partition list like `Tab`
>
> See [Installation](#-installation) to install this fork.

## Demo
https://github.com/user-attachments/assets/841aec6a-0d4b-4738-a637-a3a27469348e

## 💡 Prerequisites

### A Linux based system.

### Required packages
- `parted` - partition management
- `sfdisk` - partition resizing (usually included with `util-linux`)
- `e2fsprogs` - ext4 filesystem support
- `cryptsetup` - LUKS encryption support

### Optional packages
- `dosfstools` - FAT32 filesystem support
- `ntfs-3g` - NTFS filesystem support
- `exfatprogs` - exFAT filesystem support
- `btrfs-progs` - Btrfs filesystem support
- `xfsprogs` - XFS filesystem support
- `smartmontools` - SMART disk health monitoring

> [!WARNING]
> This tool can perform destructive disk operations. The first operation that needs root asks for your **user account password** in a dialog inside the TUI; the password is passed to `sudo` (or `pkexec` when `sudo` is unavailable) through a private pseudo-terminal and never touches the main terminal. This is normally the same password you use to log in, not the root account password.

## 🚀 Installation

### From the release (recommended)

Download `disktui-1.4.0-x86_64-linux.tar.gz` from the
[latest release](https://github.com/Elfix1700/disktui/releases/latest), then:

```bash
tar -xzf disktui-1.4.0-x86_64-linux.tar.gz
cd disktui-1.4.0-x86_64-linux
install -Dm755 disktui disktui-helper disktui-auth-check ~/.local/bin/
hash -r
disktui
```

`~/.local/bin` comes before `/usr/bin` in `PATH`, so this version overrides a
distro package. If the old package is installed, remove it first to avoid
conflicts:

```bash
# Arch/Manjaro: remove only the old package, keep its runtime dependencies
sudo pacman -R disktui
```

### ⚒️ Build from source

```bash
git clone https://github.com/Elfix1700/disktui
cd disktui
cargo build --release
install -Dm755 target/release/disktui target/release/disktui-helper target/release/disktui-auth-check ~/.local/bin/
hash -r
```

Do not run the TUI itself with `sudo`: privileged disk operations are executed
by a separate helper after authenticating through `sudo` or `pkexec`.

## 🪄 Usage

```bash
disktui
```

## ⌨️ Keybindings

### Global

`Tab`, `Shift + Tab`, or `Enter`: Switch between disks and partitions sections. Pressing `Enter` on a disk opens its partition list.

`j` or `Down`: Scroll down.

`k` or `Up`: Scroll up.

`s`: Scan for new disks/devices (USB, external drives) and reload the list.

`?`: Show help.

`q` or `Esc`: Quit the app.

`Ctrl + c`: Force quit.

### Disks

`i`: Show detailed disk information and SMART data.

`f`: Format entire disk with a filesystem.

`p`: Create a new partition table (GPT/MBR).

`n`: Create a new partition.

`r`: Rename the label of a whole-disk filesystem (no partition table).

### Partitions

`f`: Format selected partition.

`m`: Mount/unmount selected partition.

`R` (Shift+r): Resize selected partition (must be unmounted, encrypted partitions cannot be resized).

`d`: Delete selected partition.

`e`: Encrypt partition with LUKS2 (destroys all data).

`l`: Lock/unlock encrypted partition (requires passphrase).

`r`: Rename the filesystem label of the selected partition. Non-destructive.
ext4/Btrfs can be relabeled while mounted; FAT/exFAT/NTFS/XFS must be unmounted;
encrypted partitions must be unlocked first.

### Custom keybindings

Keys are customizable via `[disk] rename = "r"` and `[disk] scan = "s"`
(and the other key fields) in ~/.config/disktui/config.toml.

## 🔑 Authentication troubleshooting

disktui asks for the password only when the first operation that needs root is
started, not when the app opens. The authenticated helper is reused for the rest
of the session, and `sudo` caches authorization for a few minutes, so a rename
right after entering the app does not ask twice.

If the in-TUI password dialog rejects a password that works with `sudo`, run the
Rust diagnostic from the same terminal where `disktui` is started:

```shell
./target/release/disktui-auth-check
```

It asks for the password once and only runs `/bin/true`; it never touches disks.
The report shows whether `sudo`, `pkexec`, and the current login session are
working, and whether the account is temporarily locked after failed attempts.
disktui prefers `sudo` automatically because `pkexec`'s built-in text agent can
fail with `No session for cookie` when it uses a private terminal.

## Theming
disktui follows terminal ANSI colors

## 🔐 LUKS Encryption

Press `e` to encrypt a partition with LUKS2, then `l` to lock/unlock it (requires passphrase). Encrypted partitions show 🔒 (locked) or 🔓 (unlocked) and must be unlocked before mounting or formatting.

## ⚖️ License

MIT
