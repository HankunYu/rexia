# Rexia

A native Linux client for [Rex](https://www.superlogical.com/rex), built on
[GPUI](https://github.com/zed-industries/zed/tree/main/crates/gpui) and themed by
[Noctalia](https://noctalia.dev). It attaches to Rex servers (API revisions 8–18,
including Rex v0.1.0-preview.21) and follows Noctalia's palette, corner
radius, borders, and fonts. The interface and the terminal can each follow one of
Ghostty's themes, or a Ghostty or iTerm theme you import, instead of Noctalia's colors.

Rexia is unofficial and isn't affiliated with Superlogical.

See [docs/parity.md](docs/parity.md) for how it compares with Rex for Mac.

## Noctalia integration

Rexia follows Noctalia's palette, corner radius, borders, fonts, and
accessibility settings, and reloads them whenever Noctalia's theme changes.

### Palette

Rexia reads its palette from the first of:

1. `$XDG_CONFIG_HOME/rexia/noctalia.toml` — written by Noctalia from a user
   template. This is the file that keeps Rexia in sync.
2. Another enabled user template whose output has the same `mode` + `[colors]`
   format.
3. `$XDG_CONFIG_HOME/noctalia/colors.json` — Noctalia v4's legacy file.
4. Noctalia's default dark palette.

### Registering the template

For Rexia to track Noctalia's palette, register the bundled template as a user
template in Noctalia. Run:

```sh
rexia --noctalia-template
```

It prints the TOML snippet to add to Noctalia's config. Create or edit
`~/.config/noctalia/config.toml` with that snippet, then reload and apply:

```sh
noctalia msg config-reload
noctalia msg templates-apply
```

You also need `enableUserTheming = true` under `[templates]` in Noctalia's
`settings.json`. Once set, Noctalia runs `templates-apply` automatically on
every theme change, and Rexia's file watcher picks up the new colors within
milliseconds.

### Shell style

rex also reads Noctalia's shell configuration (font, corner rounding, borders,
shadows, animation, accessibility) at startup and whenever Noctalia changes it,
via `noctalia msg config-get shell`.

## Install

```sh
curl -fsSL https://rexia.app/install.sh | sh
```

The script installs the latest release with the system package manager on
Debian, Ubuntu, Fedora, openSUSE, and Arch Linux, and as an AppImage in
`~/.local/bin` elsewhere. Without Rex, it offers to install it. It then starts
this computer's Rex server, at boot where systemd runs, and creates a first
session if there's none. Run it again to update. Set `REXIA_FORMAT` to `deb`,
`rpm`, `pacman`, or `appimage` to choose a format. The packages and AppImage are
also attached to each [release](https://github.com/hackrdotsh/rexia/releases),
for x86_64 and aarch64. On NixOS or with Nix, run `nix run github:hackrdotsh/rexia`.

Rexia needs a Wayland or X11 session with Vulkan, and a running Rex server. It
never starts or stops one.

### Updates

Once a day, Rexia checks GitHub for a newer release. When there is one, a
notice at the bottom right offers it. Nothing downloads until you choose
Install. The AppImage replaces itself. The `.deb`, `.rpm`, and Arch Linux
packages install the update with your package manager after an administrator
password prompt. A Nix install only says that an update is out. Dismissing an
offer hides that version until a newer one comes out.

A check downloads the latest release's `SHA256SUMS` and its signature, with a
plain `rexia` User-Agent, so GitHub sees your address but nothing else. Turn
checks off in Settings › Notifications › Updates; Rexia then makes no requests
for updates. Check for Updates in the command palette checks right away.

## Development requirements

- Nix with flakes, and direnv with nix-direnv for automatic shell loading.

## Development

```sh
direnv allow          # once per checkout; loads the dev shell from flake.nix
nix run .#dev         # run from source
```

| Command | Purpose |
| --- | --- |
| `nix run .` | Build and run the packaged client |
| `nix build` | Build the package into `./result` |
| `nix run .#dev -- ARGS` | Run from source |
| `nix run .#build` | Release build with Cargo |
| `nix run .#test -- FILTER` | Run the test suite |
| `nix run .#lint` | Clippy with warnings denied |
| `nix run .#fmt` / `.#fmt-check` | Format or check Rust sources |
| `nix run .#check` | Formatting, lint, and tests |
| `nix run .#showcase -- [SEED]` | Randomized screenshots for rexia.app, in `target/screenshots` |
| `nix fmt` | Format Nix files |
| `nix flake check` | Package build with tests, plus format checks |

Development commands run from the checkout root inside the dev shell. The shell
pins Zig 0.17 and the libghostty-vt source, so builds don't download anything.

### Packages and releases

`packaging/build.sh` builds the release binary and packages it as a `.deb`,
`.rpm`, Arch Linux `.pkg.tar.zst`, and AppImage in `dist/`. It runs on a Debian
or Ubuntu host prepared by `packaging/build-deps.sh`, which installs the system
libraries and pinned versions of Rust, Zig, nfpm, linuxdeploy, and appimagetool.
`packaging/smoke-test.sh PACKAGE` installs a built package on a fresh
distribution and checks that Rexia starts. To build without changing your
system, run both in a container:

```sh
podman run --rm -v "$PWD":/src:Z -w /src ubuntu:22.04 \
  sh -c 'packaging/build-deps.sh && . "$HOME/.cargo/env" && packaging/build.sh'
```

Notable changes go under Unreleased in [CHANGELOG.md](CHANGELOG.md), which
follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and appears at
[rexia.app/changelog](https://rexia.app/changelog). Before a release, move them
into a section for the new version.

Pushing a `v*` tag that matches the `Cargo.toml` version runs
`.github/workflows/release.yml`. It builds on Ubuntu 22.04 for x86_64 and
aarch64, so the packages run on any distribution with glibc 2.35 or newer, tests
them on Debian, Ubuntu, Fedora, openSUSE, and Arch Linux, and publishes a GitHub release
with a `SHA256SUMS` file. The x86_64 jobs and the publish job run on a self-hosted runner
labeled `self-hosted`, `Linux`, and `X64`, which needs Docker for their containers; the
aarch64 jobs run on GitHub's arm64 runners. Tags with a hyphen, such as `v0.2.0-beta.1`, become
prereleases, which the install script skips.

### Release signing

The publish job signs each release's `SHA256SUMS` with
[minisign](https://jedisct1.github.io/minisign/), putting `rexia VERSION` in the
signed trusted comment, and attaches `SHA256SUMS.minisig`. The secret key is the
`MINISIGN_SECRET_KEY` secret of the `release` environment, which only `v*` tags
can use. Rexia trusts the release key and an offline backup key, both in
`src/update/keys.rs`. To rotate, sign with the backup key, and replace the lost
key with a new backup in a release signed by it.

Check a release by hand with:

```sh
minisign -V -P RWTvdBtBZudB+iwXajT41v6fl6qnpeNDspq6PFS9SaOaaunCpWdq6RzM -m SHA256SUMS
```

### Package updates

`rexia-install-update` installs a package update as root, through the
`dev.hackr.rexia.install-update` polkit action. It takes no arguments. Rexia
streams it the release's `SHA256SUMS`, signature, and package. It installs only
when the signature checks against the keys built into it, the version is newer
than its own, and the package is the one `SHA256SUMS` lists for the format in
`/usr/share/rexia/package-format`. It keeps the package in a root-owned
directory under `/var/cache/rexia-update` while it checks and installs it. The
packages install the helper, its policy, and the format file. A package built
some other way has no format file, so Rexia only says that an update is out.

### Privileged local ports

If Linux denies a forward's local bind, Rexia offers a free port. To also
authorize the requested port, use a system installation of the bind helper and
polkit policy, with a polkit authentication agent running in your desktop session.
The Nix package includes both; install it in the NixOS system configuration
(`environment.systemPackages`, with `security.polkit.enable = true`) so polkit
can see its policy. A per-user package or `nix run` alone doesn't register it.

The `.deb`, `.rpm`, and Arch Linux packages install both. The AppImage leaves
them out, so it offers a free port instead. For other Linux packages, install
`rexia-bind-port` to
`/usr/libexec/rexia-bind-port` and `resources/dev.hackr.rexia.bind-port.policy`
to `/usr/share/polkit-1/actions/`. Both must be system-owned and not writable
by ordinary users. The helper must not be setuid; polkit authorizes each bind.
