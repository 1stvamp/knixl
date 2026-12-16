# Changelog

All notable changes to knixl are recorded here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and knixl uses
[semantic versioning](https://semver.org/spec/v2.0.0.html). Release notes on
GitHub are generated from the matching section here (cargo-dist reads this file);
see `docs/release-changelog.md` for how each entry is written.

## [Unreleased]

## [1.13.0] - 2026-12-16

`check` and `generate` build a missing NixOS option set themselves, so a lock upgraded on
another machine is validated straight away, and building one is faster.

### Changed
- `check` and `generate` build a NixOS option set the lock pins but the local cache is missing,
  e.g. after pulling a lock upgraded elsewhere, and fail if it doesn't match the lock's
  `options-hash`. `KNIXL_OFFLINE=1` skips the build and keeps the old warning (#166).
- Building an option set fetches nixpkgs with `fetchTree` where nix has it, which reuses a
  nixpkgs the project's flake already fetched, and as a tarball otherwise: a cold build takes
  about 18 seconds rather than 45.

## [1.12.0] - 2026-12-11

Settings that used to need raw-nix: firewall rules by interface and source, package references
in tmpfiles rules and home-manager programs, and new `service`, `resolved` and `ssh-client`
modules.

### Added
- `os` takes `kernel-param` for `boot.kernelParams` (repeatable) and `nix-channel` for
  `nix.channel.enable`, so a flake-only system can turn channels off with `nix-channel #false`
  (#152, #158).
- `knixl doc` with no node lists every node the project can use, each with its summary (#160).
- `firewall` takes `interface "<name>" { ... }` for ports open on one interface only, `allow` for
  checked accept rules restricted by interface, source address and source or destination port,
  and `extra-input-rules` for raw nftables text (#153).
- `tmpfiles-rule` takes `package=` (with optional `path=` and `from=`), so a rule can point at
  a package's store path, e.g. `L+ /bin/bash` to `bashInteractive`'s `bin/bash` (#154).
- `home-manager`'s `program` takes `from=`, which sets `programs.<name>.package` from another
  flake input (home-manager module 1.1.0) (#159).
- `service` runs a program as a systemd service started at boot, with `package=` to run it
  from a package's store path (#156).
- `resolved` turns on systemd-resolved and writes dns-delegate files with `delegate` (#155).
- `ssh-client` writes per-host ssh client options as `Host` blocks (#157).
- Declarative modules can write package references: `(pkg)"{lookup}"`, optionally with `from=`
  on the `set`, and a `when-set "<lookup>" { ... }` block for optional fields (#159).

### Changed
- `firewall` is now a built-in module (version 1.1.0), so it can check the fields of an `allow`
  rule before writing them. Its existing children produce the same output as before. A local
  module claiming `firewall` is now shadowed by the built-in.

## [1.11.3] - 2026-11-25

A clearer version skew error, and knixl.dev as the crates.io homepage.

### Changed
- The version skew error now names each version that differs, as in "formatter 1.4.0 in the
  lock, 1.5.0 running", and gives both ways out: run with the locked version (for nixfmt, on
  `PATH` or through `KNIXL_FORMATTER`), or `knixl upgrade` to move to the running one. With
  `--json` the deltas are printed as a `skew` object (#150).
- The crates.io homepage now points at knixl.dev (#150).

## [1.11.2] - 2026-11-24

A fix for `knixl updates` in CI, and a restructure of the code behind it.

### Fixed
- `knixl updates` failed with "building the oracle option set failed: no output (exit
  status: 1)" whenever the refreshed nixpkgs had no cached option set, which is every run in
  CI. Its refresh ran with the option set build switched off by a stand-in `nix-build` that
  always failed; it now builds the option set (#147).

### Changed
- Internal restructure, with no change in behaviour: a `Lowerer` walks the module tree, so
  modules no longer see the registry (ADR 0011 amended); the emitter decides an expression's
  brackets by position; the CLI, the declarative module loader and the integration tests are
  split into smaller files by responsibility (#147).

## [1.11.1] - 2026-11-24

A nix failure that prints nothing now still says how it ended.

### Fixed
- When nix exited non-zero with an empty stderr, the error read "building the oracle option set
  failed: " with nothing after it. Nix failures now include stdout when stderr is empty, and
  always the exit status (#145).
- The guide says to use `nixpkgs#vulnix^out` for `KNIXL_VULNIX`, since `--print-out-paths` on
  `nixpkgs#vulnix` also prints the man page path.

## [1.11.0] - 2026-11-24

Reports of available updates, with the CVEs they fix, and ways to take only part of a refresh.

### Added
- `knixl updates` shows what `upgrade --refresh` would change on each host without touching the
  project: version changes classified as major, minor or patch, the CVEs the update fixes with
  their CVSS severity (from vulnix), and an `install` line for each directly installed package
  that would change. `--json` gives the same for scripts. The guide has a GitHub Actions
  workflow that runs it daily and opens a draft PR with the report (#142).
- `upgrade --refresh --if-security [--min-severity LEVEL]` only refreshes when the update fixes
  a CVE at or above that severity.
- `upgrade --refresh --keep PACKAGE=PATTERN` moves to the newest official channel release that
  keeps each package inside its version pattern, e.g. `--keep curl=8.19.*`.
- The TUI has a "Check for updates" screen with the report, the whole or security-only refresh,
  and per-package pins.

## [1.10.0] - 2026-11-23

A template value for literal lists.

### Added
- Module templates can write a literal list with `(list)`: `set "<path>" (list)"a" "b"` makes the
  `(list)` value and every value after it the elements, each a bool, number or interpolated
  string. It covers list options whose entries come from one item, such as an overlay's
  `lowerdir` for a single share, which previously needed raw-nix (#139).

## [1.9.0] - 2026-11-23

A user guide on [knixl.dev](https://knixl.dev/guide/introduction/), validation that turns itself
on, `upgrade --refresh` for taking updates within a nixpkgs release, and a batch of fixes found
while writing the guide.

One entry below changes generated output for an existing project: an input-free system flake
regenerates (`knixl upgrade` shows it as a regeneration). The first `upgrade` after updating
also builds the NixOS option set for each host's nixpkgs, which takes a minute or so per commit.

### Added
- A user guide, from installing through a first host, deploying with the generated flake, the
  everyday loop, the TUI, every module with an example, writing modules, validation and
  troubleshooting (#136). The design specs move to a Design specs section at `/design/`, and the
  old `/docs/` URLs redirect there.
- `knixl upgrade --refresh` moves every `nixpkgs release` to the newest commit on its branch, the
  job `nix flake update` does for a hand-written flake. A host pinned with `rev=` stays put
  (#129).
- A top-level `nixpkgs release="25.11"` in `knixl.kdl` is resolved by `upgrade` into the lockfile's
  `oracle` line (which gains `release=`). Hosts without a release of their own are validated
  against it, and installers and guest images build from it in an input-free flake (#134).

### Changed
- `upgrade` builds the NixOS option set for each host's nixpkgs when it isn't cached, so option
  validation no longer needs a manual setup step; a failed build only warns. `plan`, `generate`
  and `check` warn for every host they can't validate (#128).
- Validation errors give the line (``hosts/laptop.kdl:8: unknown child `prot` ``), and an
  unknown option reads as a sentence naming the file and the option (#130).
- Every flag has `--help` text, written in user terms (#132).
- The TUI's install screen, opened from the home screen, starts on the default host, and a typed
  `name@version` points you at `knixl install name@version` (#133).

### Fixed
- The input-free system flake only evaluated with `--impure`, so `nixos-rebuild --flake` failed
  on it (#127). **Projects using it regenerate `flake.nix`.**
- Installer and guest-image targets were silently left out of the input-free flake (#134).
- A mistake in `knixl.kdl` or a module file exited 1, the internal-error code; it now exits 5
  (#131).
- In input mode, `upgrade` accepted a second host on a different nixpkgs release, dropped the
  flake from the lockfile and exited 0. It now refuses (#135).
- `generate` exited 6 instead of 3 when a hand-edited file and an orphaned one occurred together
  (#135).

## [1.8.0] - 2026-11-23

A `firewall` node, `set-flag` for tailscale, and a template list form that drops when empty.
Nothing here changes generated output for an existing project.

### Added
- A stdlib `firewall` node: `nftables #true` for the nftables backend, repeated
  `allowed-tcp-port`/`allowed-udp-port`, `allowed-tcp-range from= to=`/`allowed-udp-range`,
  `trusted-interface "tailscale0"`, and `enable`, `allow-ping` and `log-refused-connections`
  bools that emit only when given, so the NixOS defaults stand otherwise (#123).
- `tailscale` takes repeated `set-flag` children, collected into
  `services.tailscale.extraSetFlags`, e.g. `set-flag "--operator=wes"` (#124). NixOS passes
  `up-flag`s only on an auth-key login, while set flags apply on every start.
- Module templates can use `list-opt`, a `list` fold that leaves the assignment out when the
  repeated child is absent, the way `(collect-opt)` relates to `(collect)` (#125). `list` still
  writes `[ ]`.

## [1.7.0] - 2026-11-21

Packages can come from any flake input, luks devices take a password or key file, and pinned
packages now respect the host's nixpkgs config (so unfree pins build).

Two entries below change generated output for an existing project: an input-mode system flake
gains `specialArgs`, and every pinned package gains a `config` line. `knixl upgrade` shows both
as a regeneration.

### Added
- `package "<name>" from="<input>"` takes a package from a flake input that has no NixOS module,
  e.g. `package "handy" from="nixpkgs-unstable"` (#117, ADR 0015). The input is imported with the
  host's `nixpkgs.config` and system, dotted names like `kdePackages.kate` work, and an input
  that is not declared in `knixl.kdl` is refused. `from=` needs input mode, and it cannot be
  combined with `version=`.
- Raw-nix modules in an input-mode project can take `inputs` as a module argument (#117).
- `luks` in a disko layout accepts `password-file` (emits `passwordFile`, used while
  formatting) and `key-file` (emits `settings.keyFile`, used to unlock at boot) (#118). Setting
  both is refused.

### Changed
- The input-mode system flake passes `specialArgs = { inherit inputs; }` to every host,
  installer and guest image, so every input-mode project regenerates `flake.nix` (#117).
- `knixl install` refuses a package the host already takes with `from=`, with exit 5 (#117).
- `knixl install --build` (and the TUI build check) allows unfree packages when the host's
  generated config sets `nixpkgs.config.allowUnfree = true`, or when `NIXPKGS_ALLOW_UNFREE=1` is
  set (#119).

### Fixed
- A pinned package (`version=`) was built from a nixpkgs import that ignored the host's
  `nixpkgs.config`, so an unfree pin failed to evaluate even with `allowUnfree` set (#119). The
  import now carries `config = config.nixpkgs.config;`. **Every host with a pinned package
  regenerates.**

## [1.6.0] - 2026-09-30

The Nix flake stops overriding your own `nixfmt`, a duplicated `os` setting is refused
rather than dropped, and some generated output gets tidier. knixl also has a site now:
[knixl.dev](https://knixl.dev).

Two entries below change behaviour for an existing project: a duplicated scalar child of
`os` now refuses, and the output changes regenerate a few files, which `knixl upgrade` shows
as a regeneration.

### Added
- [knixl.dev](https://knixl.dev): a landing page with recorded demos, the docs and ADRs, a
  page per example host and this changelog, all built from the repo (#106).

### Changed
- The flake's bundled `nixfmt` now goes on the end of knixl's `PATH`, so a `nixfmt` you
  already have wins (#115). It used to take precedence, and since the lock records the
  formatter version, anyone with their own `nixfmt` saw version skew whenever the flake's
  nixpkgs shipped a different release. The overlay now builds knixl against the nixpkgs it
  is applied to, and the package itself lives in `nix/package.nix`.
- Generated Nix drops redundant parentheses around function arguments, e.g.
  `builtins.fetchGit { ... }` in a pinned package, and writes an empty list as `[ ]` on one
  line (#109). A host with a pinned package or an empty list option regenerates.
- The input-mode system flake leaves out an empty `let`/`in` when it has no image targets
  (#109).

### Fixed
- A scalar child of `os` given twice (`timezone`, `state-version`, `locale` and four more)
  was accepted, and only the first reached the Nix (#107). It now refuses with exit 5. **A
  project carrying such a duplicate has been generating from the first one and will fail
  until it is removed.**
- `knixl doc <node>` failed when any host in the project was invalid or failed to parse
  (#108). It now reads only the module registry.
- `knixl doc` no longer leaves trailing spaces on lines with no description (#109).

## [1.5.2] - 2026-09-30

Release artefacts now carry GitHub build provenance.

### Added
- Each prebuilt archive on the GitHub release has a build provenance
  attestation, so `gh attestation verify <archive> -R 1stvamp/knixl` checks it
  was built by this repository's release workflow, and `mise` verifies it when
  installing from GitHub releases. Earlier releases have none.

## [1.5.1] - 2026-09-29

The oracle now type-checks two kinds of option it was letting through
unchecked, found by a real build that `check` had passed.

### Fixed
- A union with a singular enum, e.g. `virtualisation.diskSize` (`"auto"` or a
  positive integer), accepted any value, so a string `"16384"` passed `check` and
  only failed at `nix build`. The `value "auto" (singular enum)` side is now
  parsed, and a union's error lists what each alternative expected.
- Paths under `virtualisation.vmVariant` (and `vmVariantWithBootLoader`,
  `vmVariantWithDisko`) and `specialisation.<name>.configuration` are now
  checked against the host's option set. They were all left unchecked since
  1.5.0. Options only a variant imports, such as `virtualisation.memorySize` in
  the VM variant, are still unchecked there. `knixl check` may now refuse a
  project it passed before, where such a path carries a value of the wrong type.

## [1.5.0] - 2026-09-29

knixl can now generate the whole system flake for a system that uses other
flakes' NixOS modules (ADR 0014), and hosts and image targets can import
hand-written modules.

Nothing here changes the generated output of an existing project: a `system {}`
without `input` nodes emits the same flake byte for byte. Anyone using the crates
directly should read the last `Changed` entry.

### Added
- Flake inputs in `system {}`: `input "disko" url="github:nix-community/disko"
  [rev="<commit>"] [flake=#false] { follows nixpkgs="nixpkgs" }` (#96, ADR 0014).
  With any input declared, `generated/flake.nix` takes those inputs with each rev
  written into its url, and builds hosts and images with
  `nixpkgs.lib.nixosSystem`. An `input "nixpkgs"` is required and replaces
  `nixpkgs-url`; its rev is the hosts' shared baseline, so hosts on different
  baselines are refused in this mode. `knixl upgrade` pins every other input as a
  `flake-input` line in `knixl.lock.kdl`, recording a declared `rev=` as written
  and resolving the rest.
- `knixl check` reads the nix-owned `generated/flake.lock` in input mode and exits
  5 when it is missing or pins an input at a different rev than
  `knixl.lock.kdl` (#96). Run `nix flake lock` in `generated/` and commit it.
- `nixpkgs release="unstable" rev="<commit>"` on a host pins its baseline to an
  exact commit, e.g. the one a running system was built from, instead of the
  release branch tip (#96, ADR 0014).
- `formatter "<attr>"` in `system {}` adds a `formatter.<system>` output for each
  host system, so `nix fmt` works (#96).
- `module "disko" input="disko" attr="disko"` in `oracle-modules` takes a module
  from a declared input: the oracle validates against it and each host's
  `nixosSystem` imports `inputs."disko".nixosModules."disko"` (#97, ADR 0014).
  Hosts only, never installer or guest-image targets.
- `secrets backend="sops-nix" input="sops-nix" { default-file "..";
  ssh-key-paths ".." }` wires sops-nix into every host of an input-mode flake:
  the sops module, `sops.defaultSopsFile`, `sops.age.sshKeyPaths`, and a
  `sops.secrets."<name>" = { }` for each `(secret)` the host references (#98).
- `import "../modules/foo.nix"` on a host imports a hand-written NixOS module,
  merged into the same `imports` list as the host's side-files, which a raw-nix
  `imports = [ ... ]` would clash with (#95). The path is relative to the host's
  KDL file and has to stay inside the project.
- `import` also works in `installer` and `guest-image` targets, relative to
  `knixl.kdl`, so an image module that raw-nix can't express (a `let` reading
  `builtins.getEnv`, say) carries over unchanged (#102).

### Changed
- Library API, for anyone using the crates directly: `LowerOutput` gains an
  `imports` field, `Lock` a `flake_inputs` field, `OracleModule` an `input` field,
  `SystemConfig` `inputs` and `formatter`, `ProjectConfig` `sops`,
  `GeneratedFile` `secrets`, `FlakeHost` `system`, `input_modules` and
  `inline_modules`, and `gather::Project` `flake_lock_problems`, so constructing
  any of them by literal no longer compiles.

### Fixed
- The oracle rejected real options inside an option that takes arbitrary keys,
  e.g. `nix.settings.experimental-features`, `nixpkgs.config.allowUnfree`, and
  anything under `home-manager.users.<name>` once home-manager is in
  `oracle-modules` (#100). Those paths are now let through unchecked, like a
  submodule's interior; a declared child such as `nix.settings.cores` is still
  type-checked.

## [1.4.0] - 2026-08-04

A breaking change, released as a minor deliberately: KDL that knixl cannot fully
interpret is now refused instead of being silently dropped.

Read the first entry below before upgrading. A project carrying a stray or
misspelt node has been generating without it and will start failing, which is the
point of the change. Anyone resolving these crates as `^1` picks this up
automatically, both the CLI behaviour and the library API changes noted at the
end.

### Changed
- KDL that knixl cannot fully interpret now refuses to generate, with exit 5
  (#85). A node no module claims, or an unknown child of a claimed one, was a
  warning at any depth below the top level, so a typo (`timezon` for `timezone`)
  was dropped from the emitted Nix while `generate` wrote the file and `check`
  exited 0. The lock records the emitted Nix rather than the intent of the KDL, so
  nothing downstream could see the loss. `docs/05-cli.md` already documented exit
  5 as covering a KDL schema error; only the top-level path honoured it. There is
  no flag to downgrade this: an escape hatch would restore exactly the
  silently-wrong output. **A project carrying a stray or misspelt node has been
  generating without it and will now fail until the node is fixed or removed.**
- `--json` carries diagnostics: `{"files":[...],"warnings":[...]}` normally, and
  `{"validation":[...]}` when validation refused (#85). Both only existed on
  stderr, so CI could not branch on them.
- A top-level unclaimed node reports exit 5 rather than exit 1 (#85). It was
  raised as an internal error, when a typo in the input is validation.
- Library API, for anyone using the crates directly rather than the CLI:
  `knixl_modules::Diagnostic` gains a `severity` field (so constructing one by
  literal no longer compiles; a new `Severity` enum accompanies it), and
  `knixl_pipeline::GenerateError::UnknownNode` is removed in favour of
  `Validation` (#85).

## [1.3.0] - 2026-08-04

Four knobs that previously needed `raw-nix`, and an oracle that was rejecting
values NixOS accepts.

### Added
- `os` gains `session-variable "<NAME>"="<value>"`, a prop map emitting
  `environment.sessionVariables` (#86). NixOS writes those into
  `/etc/pam/environment`, which `pam_env` loads for every session including a
  non-interactive `ssh host cmd`; `environment.variables` reaches interactive
  shells only, so it is not offered. A name that is a valid bare Nix attribute
  renders unquoted.
- `os` gains repeated `kernel-module "<name>"` (`boot.kernelModules`), the other
  half of the existing `sysctl` child: a sysctl often only exists once its module
  is loaded, so `net.bridge.bridge-nf-call-iptables` needs `br_netfilter`
  alongside it (#87).
- `os` gains repeated `tmpfiles-rule "<path>" type="d" [mode=] [user=] [group=]
  [age=] [argument=]` (`systemd.tmpfiles.rules`), with the fields named because
  the bare tmpfiles line is not readable (#88). `type` is required; the rest
  default to `-`, tmpfiles' own leave-this-to-the-default marker. Rules keep KDL
  source order, since tmpfiles applies them in order.
- `nix-ld` module: repeated `library "<name>"` emitting `programs.nix-ld.enable`
  and `programs.nix-ld.libraries` (#89), for hosts that run binaries they did not
  build (a project-pinned rustup toolchain, a prebuilt release binary), where
  `/lib64/ld-linux-x86-64.so.2` is NixOS's `stub-ld`. The node's presence is the
  opt-in, so there is no `enable` child. Dotted names work, so
  `library "stdenv.cc.cc.lib"` emits `pkgs.stdenv.cc.cc.lib`.

### Fixed
- The oracle no longer rejects a legitimate value for an option whose type is a
  top-level union, which is how `nixosOptionsDoc` renders an `either` (#86, #87).
  `environment.sessionVariables` was typed as an integer and `boot.kernelModules`
  as an attribute set that refuses the list form, so both failed validation with
  `WrongType`. Any project setting an option of that shape, through knixl's own
  modules or a fetched one, was blocked.
- The oracle no longer panics on an option whose type description carries a
  multibyte character, such as nixpkgs' `3×3 matrix of floating point numbers`.
  Every command that loads the option set was affected.

## [1.2.1] - 2026-07-31

Image targets generate. Both kinds emitted invalid Nix in 1.2.0, so neither had
ever worked.

### Fixed
- `installer` and `guest-image` targets now generate (#81). The base module
  reached the generated `imports` list as a bare `modulesPath + "/..."`, which
  cannot be a list element, so every run aborted at the formatter and wrote
  nothing. Fixed in the emitter, so a raw seam holding a binary expression is
  bracketed wherever a single value is required.
- A formatter failure now reports what the formatter said (#81). `knixl plan`
  gave only `formatter exited non-zero: 1` and swallowed the stderr naming the
  line and column, which for the above meant the cause was invisible. A
  formatter that rejects its input can also exit before reading all of it, and
  the resulting broken pipe was reported in place of the real complaint.

## [1.2.0] - 2026-07-27

Incus lxc guest images, and one image-target code path behind them.

### Added
- `guest-image "<name>" [system=]` targets (#75): a NixOS system built as an lxc
  image for Incus, the sibling of the nspawn `guest` module. Alongside a
  `system {}` block the assembly flake gains `nixosConfigurations.<name>` and two
  package outputs, `packages.<system>."<name>-lxc"` (the rootfs) and
  `"<name>-lxc-metadata"`, so `nix build .#<name>-lxc` produces what
  `incus image import` takes. knixl builds the image; importing and launching it
  stays with the operator (ADR 0013).

### Changed
- The installer and guest-image paths are now one image-target abstraction
  (`ImageKind`), so a future image format is a new variant rather than a new code
  path (#75).

### Fixed
- Two image targets on the same system no longer emit a duplicate
  `packages.<system>` attribute in the assembly flake, which Nix rejects (#75).

## [1.1.0] - 2026-07-26

The homelab-migration feature set: the modules and knobs a real host needed that
were previously worked around with `raw-nix` (#57-#65).

### Added
- `os` module: core host config in one place, `system.stateVersion`, boot loader,
  kernel package, `time.timeZone`, `i18n.defaultLocale`, `boot.kernel.sysctl`,
  `nix.settings`, `environment.systemPackages`, and `users.mutableUsers` (#59, #60).
- `guest` module: NixOS system containers, a nested module tree re-rooted under
  `containers.<name>.config` (#64, ADR 0011).
- `installer "<name>"`: bootable installer media, a generated `installation-cd`
  module plus a `.#<name>-iso` flake output (#65, ADR 0012).
- disko: pool `options`/`root-fs-options`, filesystem `mount-option`, and a
  configurable data-partition label on the `boot-root-zfs` preset (#57).
- A `(scalar)` template value form that emits a bound argument as its native Nix
  bool/int/string instead of a string, and zfs `force-import-root` on top of it
  (#58).
- tailscale `open-firewall` (#63) and user `hashed-password` (#61).

### Changed
- incus is now a built-in module: the daemon preseed gained optional bridge ipv6,
  a `core.https_address` API listener (static or bound to an interface at runtime
  via a oneshot), and host-firewall integration (#62).
- Every host now sets `networking.hostName` from its label, overridable with
  `host { hostname "<name>" }`. Existing projects will see a one-line
  regeneration per host on the next `knixl upgrade`.

### Fixed
- The embedded stdlib is self-contained in the published crate, so a fresh
  `cargo install knixl` builds (#56).

## [1.0.0] - 2026-07-24

First stable release. knixl compiles opinionated KDL into maintainable,
committed, nixfmt-formatted NixOS module source, with a lockfile-backed
reproducibility and drift-detection model.

### Added
- The generate/check/plan/upgrade/doc/install workflow, with stable exit codes,
  and the `Clean`/`Stale`/`Drifted`/`Missing`/`Orphaned` state model over a
  lockfile (whole-file taint, ADR 0004).
- Built-in and declarative modules: host, postgres, backups, package, raw-nix,
  web-service, security-headers, zfs, user, openssh, disko, tailscale, incus,
  home-manager.
- Oracle validation of emitted option paths against a pinned NixOS option set,
  including out-of-tree modules declared in `knixl.kdl` (ADR 0003, 0008).
- Package version pinning with automatic strategy selection, and a per-host
  nixpkgs baseline (ADR 0005, 0006, 0007).
- Reference-by-name secrets (sops-nix or agenix), `let`-hoisting of repeated
  values, an opt-in system-assembly flake (ADR 0009), and an embedded stdlib plus
  flake-based fetched modules (ADR 0010).
- A TUI for installing packages, browsing modules, and authoring declarative
  modules.
- Published to crates.io with prebuilt binaries for Linux (gnu and musl) and
  macOS on x86_64 and aarch64.

[Unreleased]: https://github.com/1stvamp/knixl/compare/v1.13.0...HEAD
[1.13.0]: https://github.com/1stvamp/knixl/compare/v1.12.0...v1.13.0
[1.12.0]: https://github.com/1stvamp/knixl/compare/v1.11.3...v1.12.0
[1.11.3]: https://github.com/1stvamp/knixl/compare/v1.11.2...v1.11.3
[1.11.2]: https://github.com/1stvamp/knixl/compare/v1.11.1...v1.11.2
[1.11.1]: https://github.com/1stvamp/knixl/compare/v1.11.0...v1.11.1
[1.11.0]: https://github.com/1stvamp/knixl/compare/v1.10.0...v1.11.0
[1.10.0]: https://github.com/1stvamp/knixl/compare/v1.9.0...v1.10.0
[1.9.0]: https://github.com/1stvamp/knixl/compare/v1.8.0...v1.9.0
[1.8.0]: https://github.com/1stvamp/knixl/compare/v1.7.0...v1.8.0
[1.7.0]: https://github.com/1stvamp/knixl/compare/v1.6.0...v1.7.0
[1.6.0]: https://github.com/1stvamp/knixl/compare/v1.5.2...v1.6.0
[1.5.2]: https://github.com/1stvamp/knixl/compare/v1.5.1...v1.5.2
[1.5.1]: https://github.com/1stvamp/knixl/compare/v1.5.0...v1.5.1
[1.5.0]: https://github.com/1stvamp/knixl/compare/v1.4.0...v1.5.0
[1.4.0]: https://github.com/1stvamp/knixl/compare/v1.3.0...v1.4.0
[1.3.0]: https://github.com/1stvamp/knixl/compare/v1.2.1...v1.3.0
[1.2.1]: https://github.com/1stvamp/knixl/compare/v1.2.0...v1.2.1
[1.2.0]: https://github.com/1stvamp/knixl/compare/v1.1.0...v1.2.0
[1.1.0]: https://github.com/1stvamp/knixl/compare/v1.0.0...v1.1.0
[1.0.0]: https://github.com/1stvamp/knixl/releases/tag/v1.0.0
