# 04: EmitTemplate grammar

The substitution grammar for declarative modules. Parsed once from a module's `emit { ... }` block into a small AST, then interpreted per-node against a bindings tree built from the validated input. Full types in `crates/knixl-modules/src/template.rs`.

## Statement forms

Matching exactly the boundary in docs/03 (substitute, repeat-into-list, fold-into-list-of-attrsets, gate-on-flag, gate-at-runtime):

- `set <path> <value>` : assign a value into an option path.
- `when-flag "<flag>" { ... }` : generation-time gate on a bool input. Includes or drops its body.
- `when-set "<lookup>" { ... }` : generation-time gate on an optional field. Includes its body only when the lookup (e.g. `p.from`) was given in the KDL; the lookup is dry-checked at load like any other.
- `when-config "<cond>" { ... }` : runtime gate. Always emits its body, wrapping each assignment in `lib.mkIf (<cond>) <value>`. The condition is raw Nix off `config.*` with `{lookup}` interpolation (dry-checked at load like a `set` path); the Nix expression itself is opaque and unvalidated. Nested `when-config` conjoin: `(A) && (B)`.
- `for-each "<var>" in "<repeated-child>" { ... }` : iterate a repeated child, binding `<var>` per item, in KDL source order.
- `list "<path>" from "<repeated-child>" { set "<attr>" <value> ... }` : fold a repeated child into a list of attribute sets (`[ { ... } { ... } ]`) at `<path>`, one element per child in KDL source order. The child name is the loop binding (`from "network"` binds `{network.field}`). Each element is built from inner `set` statements (relative attr paths, so nested and quoted keys like `config."ipv4.address"` work), optionally gated by `when-flag` (generation-time) or `when-config` (which wraps that attr's value in `lib.mkIf`). Two inner sets writing the same path is an error. With no children it emits `[ ]`.
- `list-opt "<path>" from "<repeated-child>" { ... }` : like `list`, but the whole assignment is omitted when the child is absent, the same way `(collect-opt)` relates to `(collect)`.

## Values

- scalars: `#true`, `16`, `"literal"`
- interpolated string: `"{upstream}"`, parts are literal or `{lookup}`
- indent string: `(indent-str)#""" ... """#`, interpolated, emits a `'' ... ''` block
- `(collect)"child"` : fold a repeated child's first arg into a `List`. The only value form that reads a repeated child directly into a flat list. Use `for-each` when each item must produce distinct structure (a path per item) rather than a flat list. (Both are KDL type annotations: `(type)value`.)
- `(collect-opt)"child"` : like `(collect)`, but the whole `set` is omitted when the
  child is empty, rather than emitting `[ ]`. Use it for an optional list-valued option
  whose absence should leave the NixOS default in place (e.g. `services.openssh.ports`,
  which defaults to `[ 22 ]`). `(collect)` still emits `[ ]` when empty.
- `(list)"a" "b" ...` : a literal list. The `(list)` value and every positional value after it on the `set` line become the elements, each a plain bool, int or interpolated string, so `set "...overlay.lowerdir" (list)"/mnt/shares/{s.tag}"` emits `[ "/mnt/shares/<tag>" ]`. Use it for a list-typed option whose elements come from one item rather than from a repeated child (that is `(collect)`).
- `(secret)"name"` : a reference to a decrypted secret path, emitting `config.<backend>.secrets."name".path`. The name may interpolate bindings (e.g. `(secret)"{k.secret}"`). The backend is the project's `secrets backend=` setting (default sops-nix; the other value is agenix). knixl never sees the secret material: reference-only, no declaration and no name validation.
- `(pkg)"{lookup}"` : a package reference, `pkgs.<name>`, with a dotted name as a nested attr (`"python3Packages.requests"`) and any segment that is not a bare Nix identifier quoted. A `from="{lookup}"` property on the same `set` takes the package from that flake input instead, emitting the same `(import inputs."<input>" { ... })."<name>"` form as `package from=` (ADR 0015), so the pipeline checks the input against `system {}` and adds `inputs` to the module's formals. `from=` on a `set` whose value is not `(pkg)` is a load error, and `from="nixpkgs"` is refused at generate. Pair it with `when-set` when `from=` is optional, e.g. `when-set "p.from" { set "...package" (pkg)"{p.name}" from="{p.from}" }`.
- `(scalar)"{lookup}"` : emit a bound arg as its native Nix type (bool, int, or string), instead of stringifying it the way a plain `"{lookup}"` would. It takes exactly one `{interpolation}` and no surrounding literal text (anything else is an error). Use it to pass a user-chosen bool or int through faithfully, e.g. `set "boot.zfs.forceImportRoot" (scalar)"{f.value}"` where `value` is a `type="bool"` arg emits `false`, not `"false"`.

## Paths

A dotted option path where each segment is literal or interpolated:

- bare word (`services`, `nginx`, `forceSSL`) -> `AttrKey::Ident`
- quoted literal (`"/"`) -> `AttrKey::Quoted`, may itself interpolate
- interpolation (`{host}`, `{loc.match}`) -> `AttrKey::Quoted` (a dynamic name)

This is where the oracle's `to_option_key()` promise is kept: every `Quoted` segment collapses to `<name>` for option lookup, so `services.nginx.virtualHosts."example.com".forceSSL` matches the option `services.nginx.virtualHosts.<name>.forceSSL`.

## Bindings tree

`bind()` walks the *schema*, not the raw node, so resolution is total and typed (validation already ran, so every referenceable name is present). Three shapes:

- `Scalar` : `"example.com"`, `16`, `true`
- `Scope` : a structured child, e.g. `acme -> { email }`, resolved with a dotted lookup `{acme.email}`
- `List` : a repeated child, in KDL source order

How each schema field maps:

- arg field -> `Scalar` (positional value)
- prop field -> `Scalar` (key=value on the node)
- flag child -> `Scalar::Bool` (present-and-true)
- scalar child -> `Scalar` (child's first arg)
- structured child -> `Scope` over its own args/props
- repeated child -> `List` of the above

## Lookup resolution

`{host}` resolves top-level. `{acme.email}` walks `Scope("acme")` then `Scalar("email")`. `{loc.match}` resolves the loop var `loc` (a `Scope` pushed by `for-each`) then `Scalar("match")`.

Loop variables live in a separate `LoopScopes` stack, checked before top-level bindings, so `for-each "host" in ...` shadows the node's `host` rather than colliding (the loader warns on shadow). Resolving a lookup to a non-`Scalar` in value position is a template authoring error, caught at module-load time by a dry type-pass, not at generation time.

## Worked expansion (both list forms)

Input:

```kdl
web-service "example.com" {
    upstream "http://127.0.0.1:3000"
    acme email="ops@example.com"
    alias "www.example.com"
    alias "example.org"
    location "/api" upstream="http://127.0.0.1:4000"
    location "/metrics" upstream="http://127.0.0.1:9090"
}
```

Template fragment:

```kdl
set "services.nginx.virtualHosts.{host}.serverAliases" (collect)"alias"
for-each "loc" in "location" {
    set "services.nginx.virtualHosts.{host}.locations.{loc.match}.proxyPass" "{loc.upstream}"
}
```

Emits (post-nixfmt):

```nix
services.nginx.virtualHosts."example.com".serverAliases = [
  "www.example.com"
  "example.org"
];
services.nginx.virtualHosts."example.com".locations."/api".proxyPass = "http://127.0.0.1:4000";
services.nginx.virtualHosts."example.com".locations."/metrics".proxyPass = "http://127.0.0.1:9090";
```

`collect` gives the flat list, `for-each` gives one dynamic-keyed path per item. Both iterate in KDL source order, so the output hash is a pure function of the input, which is the property the lock depends on.

## Migration notes (optional)

A module may declare notes that `knixl upgrade` prints when it moves the module across a version. They live in a `migrations` block alongside `schema` and `emit`, keyed by the target version:

```kdl
migrations {
    to "1.1.0" {
        note "enableACME now defaults on; drop any manual security.acme.certs entry per host."
    }
    to "1.2.0" {
        note "serverAliases is generated from the repeated `alias` children; remove any hand-written list."
    }
}
```

A step applies when its `to` version lands in the half-open range `(recorded, running]`, so an upgrade from 1.0.0 to 1.2.0 shows both notes (ascending), while 1.1.0 to 1.2.0 shows only the last. The block is metadata: it does not affect emitted Nix or the output hash. Built-in modules provide the same notes through `Module::migration_notes`.

## Built-in modules

Some modules are written in Rust because their logic exceeds what the declarative template grammar can express. Each claims a KDL node and owns its own output structure.

### disko

`disko` claims the `disko` node and generates NixOS disko configuration. It is built-in because disko's config is name-keyed attribute sets nested several levels deep with heterogeneous per-partition content, which the single-level declarative template grammar cannot express.

Node shape: `disk "<label>" device="<path>"` holds `partition "<name>" size="<size>" [type="<code>"]` children. Each partition holds exactly one content child, which is one of:

- `filesystem format="<fmt>" mountpoint="<path>"` : a mounted filesystem. Repeated `mount-option "<opt>"` children add to disko's `mountOptions` list (e.g. `mount-option "umask=0077"` for an ESP).
- `zfs pool="<name>"` : a ZFS member of the pool `<name>`. The pool itself must be declared as `zpool "<name>"` in the same node.
- `swap [resume=#true]` : a swap partition, optionally resuming to it.
- `luks name="<name>" [password-file="<path>"] [key-file="<path>"]` wrapping one inner content : LUKS encryption around a filesystem, zfs, or swap. `password-file` emits disko's `passwordFile`, the file holding the password disko formats the device with (a nixos-anywhere install with `--disk-encryption-keys /tmp/secret.key <local file>` wants `password-file="/tmp/secret.key"` and nothing else). `key-file` emits `settings.keyFile` (disko deprecated its top-level `keyFile` in favour of that), and disko passes `settings` on to `boot.initrd.luks.devices.<name>`, so it is the keyfile the installed system's initrd reads at every boot as well as the format key: it has to exist at boot (e.g. on a USB stick, or embedded in the initrd), and a missing keyfile stops the scripted initrd unless it falls back to a password. The two can't both be set, since disko formats with the keyfile and ignores `passwordFile` beside it. With neither set, disko asks for the password interactively.

`zpool "<label>"` holds an optional `mountpoint` and zero or more `dataset "<name>" [type="<type>"] [mountpoint="<path>"]` children. Dataset type defaults to `zfs_fs`. Two optional prop-map children tune the pool: `options key="value" ...` (disko's `options`, e.g. `options ashift="12"`) and `root-fs-options key="value" ...` (disko's `rootFsOptions`, e.g. `root-fs-options compression="zstd" acltype="posixacl" xattr="sa" mountpoint="none"`). Values are emitted as strings.

The `preset="boot-root-zfs" pool="<name>" root-size="<size>" [boot-size="<size>"] [data-label="<name>"]` shorthand is pure sugar for the common three-partition layout: an ESP (`512M` by default, or `boot-size` if set), an ext4 root (sized by `root-size`), and a ZFS vdev at 100% of the remaining space handed to `pool`. The data partition is named `data` by default; `data-label` renames it (older layouts used `pool`). It suits single-disk systems that keep the OS on ext4 and the data on ZFS.

Validation of `disko.*` paths (e.g. `disko.devices.disk.main.device`) runs only when the project declares disko as an out-of-tree oracle module via `oracle-modules { module "disko" ... }` in `knixl.kdl`. Without that declaration, disko paths remain unchecked (docs/06, ADR 0008).

### incus

`incus` claims the `incus` node and generates an Incus host. It is built-in because the daemon preseed is name-keyed attribute sets with optional per-network fields, plus a host firewall and an optional runtime API-listener oneshot, none of which the single-level declarative grammar can express.

Node shape: an optional `ui` flag, repeated `storage-pool "<name>" driver= source=`, `network "<name>" type= ipv4= nat= [ipv6= ipv6-nat=]`, and `profile "<name>" pool= network=` children. A profile emits the default shape: a root disk on `pool` and an `eth0` nic on `network`. Optional API listener: at most one of `https-address "<host:port>"` (a static `core.https_address` in the preseed) or `https-address-from-interface "<iface>"` (a systemd oneshot that binds `core.https_address` to that interface's IPv4 at runtime, the tailnet-bind pattern). An optional `firewall { }` block holds repeated `trust-interface "<iface>"` (`networking.firewall.trustedInterfaces`) and `open-api-on "<iface>"` (opens the API port, `networking.firewall.interfaces.<iface>.allowedTCPPorts`, defaulting to 8443 or the port from a static `https-address`).

The module sets `virtualisation.incus.enable = true`, enables the web UI via `virtualisation.incus.ui.enable` when `ui` is set, and configures the daemon preseed from pools, networks, and profiles. Virtual machine support (via `package "qemu"`) and administrative access (via the `user` module with `group "incus-admin"`) are configured separately, which the incus module does not emit.

### os

`os` claims the `os` node: core host configuration (identity, boot, and system tunables). It is built-in because it carries arbitrary-key attribute sets (`boot.kernel.sysctl`, `nix.settings`) and `pkgs` references (`boot.kernelPackages`, `environment.systemPackages`), which the declarative grammar cannot express.

Node shape (all children optional): `state-version "25.11"` (`system.stateVersion`), `boot-loader "systemd-boot"` (`boot.loader.systemd-boot.enable`; only systemd-boot today), `efi-can-touch-variables #true` (`boot.loader.efi.canTouchEfiVariables`), `kernel-package "linuxPackages_6_18"` (`boot.kernelPackages = pkgs.<name>`), `timezone "Europe/London"` (`time.timeZone`), `locale "en_GB.UTF-8"` (`i18n.defaultLocale`), `mutable-users #false` (`users.mutableUsers`), `sysctl "<key>"=<value> ...` (a prop map, `boot.kernel.sysctl`, values kept native), repeated `kernel-module "<name>"` (`boot.kernelModules`), repeated `tmpfiles-rule` (see below), repeated `experimental-feature "<name>"` and `trusted-user "<name>"` (`nix.settings.experimental-features` / `trusted-users` lists), `nix-setting "<key>"=<value> ...` (a prop map of scalar `nix.settings.<key>` entries), repeated `system-package "<name>"` (`environment.systemPackages = [ pkgs.<name> ... ]`), and `session-variable "<NAME>"="<value>" ...` (a prop map, `environment.sessionVariables`).

`kernel-module` and `sysctl` are a pair in practice: a sysctl often only exists once its module is loaded, so `net.bridge.bridge-nf-call-iptables` needs `kernel-module "br_netfilter"` alongside it to be settable at boot.

`session-variable` writes `environment.sessionVariables`, which NixOS puts in `/etc/pam/environment` for `pam_env` to load into every session, including a non-interactive `ssh host cmd`. `environment.variables` reaches interactive shells only, so it is not offered here. A name that is a valid bare Nix attribute renders unquoted (`KDIR = "..."`); anything else is quoted by the emitter.

`tmpfiles-rule "<path>" type="<t>" [mode=] [user=] [group=] [age=] [argument=]` emits one `systemd.tmpfiles.rules` line, with the fields named rather than positional, because the bare tmpfiles line is not readable. `type` is required; every other field defaults to `-`, tmpfiles' own "leave this to the default" marker, so all seven columns are always present:

```kdl
os {
    tmpfiles-rule "/var/lib/bench" type="d" mode="0755" user="wes" group="users"
    tmpfiles-rule "/tmp/scratch" type="d" mode="1777" age="10d"
}
```

```nix
systemd.tmpfiles.rules = [
  "d /var/lib/bench 0755 wes users - -"
  "d /tmp/scratch 1777 - - 10d -"
];
```

Rules keep KDL source order, since tmpfiles applies them in order.

`networking.hostName` is NOT part of `os`: the `host` module sets it to the host's label by default, overridable with a `hostname "x"` child on `host` (only `host` knows the label, and every host gets a hostName even with no `os` block). `mutable-users` here is the host-level half of enforcing a declarative password (the per-user `hashedPassword` lives on the `user` module).

### guest

`guest "<name>"` claims the `guest` node: a NixOS system container (`containers.<name>`) whose configuration is a nested knixl module tree (ADR 0011). It is built-in because it lowers a `config { }` block through the ordinary module registry (a guest is a mini-host) and re-roots every resulting assignment under `containers.<name>.config`, which no fixed-path module can do.

Node shape: a required name, envelope children `autostart`/`ephemeral`/`private-network` (bool flags), `host-address`/`local-address` (strings), repeated `bind-mount "/mount" host-path="..." [read-only=#true]`, and a `config { }` block holding ordinary knixl module nodes (`os`, `user`, `openssh`, `web-service`, ...). Envelope children map to `containers.<name>.<opt>` (`autoStart`, `privateNetwork`, `hostAddress`, `bindMounts`, ...); the config block's modules are lowered and re-rooted, so `web-service` inside a guest emits `containers.<name>.config.services.nginx.enable = true`.

Paths inside `containers.*.config` are exempt from oracle validation: `nixosOptionsDoc` types the container config as one submodule, so its interior is not in the flat option set (ADR 0011), the same opaque treatment `raw-nix` gets. In v1 the config block re-roots normal (`Bucket::Default`) assignments only; a nested module that emits a side-file or raw-nix is rejected.

### nix-ld

`nix-ld` claims the `nix-ld` node: running prebuilt dynamically linked binaries (`programs.nix-ld`). It is built-in because the library list is `pkgs` references, which the declarative grammar cannot express (interpolation stringifies).

It comes up whenever a host runs binaries it did not build: a rustup toolchain a project pins for itself, or prebuilt binaries from a GitHub release. `/lib64/ld-linux-x86-64.so.2` on NixOS is `stub-ld`, so without nix-ld none of them execute at all.

Node shape: repeated `library "<name>"`, each a `pkgs` attr, dotted names allowed. The node's presence is the opt-in, so there is no `enable` child:

```kdl
nix-ld {
    library "stdenv.cc.cc.lib"
    library "zlib"
}
```

```nix
programs.nix-ld.enable = true;
programs.nix-ld.libraries = [
  pkgs.stdenv.cc.cc.lib
  pkgs.zlib
];
```

The library list is the part worth having typed: it is per-host, discovered by running `ldd` against the actual binaries, and it is what you come back and edit. Libraries keep KDL source order.

### service

`service` claims the `service` node: a program run as a systemd service at boot. It is built-in because `ExecStart` usually needs a package's store path, spliced into the command as `"${pkgs.<name>}/<exec>"` (an interpolated string, which the declarative grammar cannot write). Node shape: `service "<name>" exec="<command>" [package="<attr>" [from="<input>"]]` with optional `description`, repeated `after` (each also added to `wants`), repeated `environment NAME="value"`, `restart` (default `"on-failure"`), `dynamic-user` or `user` (not both), `state-directory`, `runtime-directory`, repeated `supplementary-group` and repeated `capability` (`AmbientCapabilities`). It always sets `wantedBy = [ "multi-user.target" ]`. Without `package=`, `exec` must be an absolute path.

### resolved

`resolved` claims the `resolved` node: systemd-resolved. It is built-in because each `delegate` holds its own list of domains, a nested repetition the single-level grammar cannot express. The node's presence sets `services.resolved.enable = true`. Repeated `delegate "<name>" dns="<server>" { domain "<domain>" ... }` writes `services.resolved.dnsDelegates."<name>".Delegate = { DNS = ...; Domains = [ ... ]; }` (dns-delegate files, systemd 258 or later), domains in source order. A delegate without `dns=` or without a domain is refused.

### ssh-client

`ssh-client` claims the `ssh-client` node: per-host ssh client options. It is built-in because each `host` holds its own options, and the text goes into `programs.ssh.extraConfig`, so it is checked before it is written. Repeated `host "<pattern>" ... { <Option> <value> ... }` writes one `Host <patterns>` block per child, then one indented `<Option> <values>` line per child node, in source order. Option names must be letters and digits; values are strings or integers with no control characters or quotes, so a value cannot end the line and start a new block.

### firewall

`firewall` claims the `firewall` node: the NixOS firewall. It started as a declarative stdlib module and became built-in at 1.1.0, because `allow` writes nftables text into `networking.firewall.extraInputRules` and every field of it has to be checked first (the template grammar has no way to check a value).

Node shape: an optional `nftables` flag (the nftables backend; without it NixOS uses iptables), repeated `allowed-tcp-port <n>` and `allowed-udp-port <n>`, repeated `allowed-tcp-range from=<n> to=<n>` and `allowed-udp-range from=<n> to=<n>` (inclusive), repeated `trusted-interface "<name>"` (e.g. `"tailscale0"`, whose traffic bypasses the firewall), and at-most-one `enable <bool>`, `allow-ping <bool>` and `log-refused-connections <bool>` children. Repeated `interface "<name>" { ... }` takes the same four port children and writes them under `networking.firewall.interfaces."<name>"`. Repeated `allow iface= saddr= proto= dport= sport=` writes one accept rule per child, and repeated `extra-input-rules "<nft>"` is passed through unchecked; both go into `extraInputRules` in source order and need `nftables #true`, since NixOS only applies that option with the nftables backend.

`allow` checks: `iface` is 1 to 15 letters, digits, `-`, `_` or `.`; `saddr` parses as an IPv4 or IPv6 address with an optional prefix length (IPv6 writes `ip6 saddr`); `proto` is `tcp` or `udp` and is required with a port; a port is 1 to 65535 and a range is `a-b` with `a < b`. An `allow` with no fields is refused, as it would accept everything.

The first block of output (enable, nftables, the port lists, `trustedInterfaces`, `allowPing`, `logRefusedConnections`) is byte for byte what the 1.0.0 declarative module wrote. NixOS defaults `enable`, `allowPing` and `logRefusedConnections` to true, so the node leaves the firewall on unless `enable #false` says otherwise. Every list merges with what other modules open (e.g. tailscale's `open-firewall`).

## Declarative modules shipped with knixl

These are authored in the grammar above, not in Rust. They are embedded in the binary from `crates/knixl-modules/stdlib/<name>/knixl-module.kdl` (the stdlib), so they are available in any project with no local files. A project can still shadow one by dropping a `modules/<name>/knixl-module.kdl` of its own.

### zfs

`zfs` claims the `zfs` node and enables ZFS with the mandatory host id. Node shape: `zfs "<host-id>"` (an 8 hex-digit machine id, required because ZFS refuses to import a pool whose host id does not match) with optional `auto-scrub` (a bool flag), repeated `extra-pool "<name>"` (imported at boot), an at-most-one `arc-max-bytes <n>` child, and an at-most-one `force-import-root <bool>` child.

It sets `networking.hostId`, `boot.supportedFilesystems.zfs = true`, collects `extra-pool` into `boot.zfs.extraPools`, enables `services.zfs.autoScrub` when `auto-scrub` is set, caps the ARC via `boot.extraModprobeConfig` when `arc-max-bytes` is given, and sets `boot.zfs.forceImportRoot` (via `(scalar)`, so `force-import-root #false` emits `false`, not `"false"`) when `force-import-root` is given.

### user

`user` claims the `user` node: a normal login user. Node shape: `user "<name>"` with an at-most-one `description "<text>"`, repeated `group "<name>"` (supplementary groups), repeated `ssh-key "<key>"`, and an at-most-one `hashed-password "<hash>"` child.

It sets `users.users.<name>.isNormalUser = true`, collects groups into `extraGroups`, authorised keys into `openssh.authorizedKeys.keys`, and sets `hashedPassword` when `hashed-password` is given (a mkpasswd hash, so no plaintext). Enforcing a declarative password also needs `users.mutableUsers = false`, which is a host-level tunable, not a per-user one.

### openssh

`openssh` claims the `openssh` node: a hardened OpenSSH server (password and keyboard-interactive auth off, public-key auth on). Node shape: repeated `port <n>`, an at-most-one `permit-root "<value>"` (e.g. `"prohibit-password"`), and an optional `x11-forwarding` flag.

It sets `services.openssh.enable = true`, forces `PasswordAuthentication`/`KbdInteractiveAuthentication` off, collects `port` into `services.openssh.ports` (omitted leaves the NixOS default `[ 22 ]`), and applies `PermitRootLogin`/`X11Forwarding` when given.

### tailscale

`tailscale` claims the `tailscale` node and generates NixOS tailscale configuration. Node shape: an optional `open-firewall` (a bool flag), optional `up-flag` children hold flags passed to `tailscale up` (e.g. `up-flag "--ssh"`), optional `set-flag` children hold flags passed to `tailscale set` (e.g. `set-flag "--operator=alice"`), and an `auth-key secret="name"` child wires `services.tailscale.authKeyFile` to a named secret via `(secret)`.

The module sets `services.tailscale.enable = true`, sets `services.tailscale.openFirewall = true` when `open-firewall` is given, collects `up-flag` children into `services.tailscale.extraUpFlags` and `set-flag` children into `services.tailscale.extraSetFlags` (NixOS runs these in a `tailscaled-set` unit after the daemon starts, so they apply to an already logged-in node, which `up` flags do not), and wires the `auth-key` secret reference to `services.tailscale.authKeyFile`. If no `auth-key` is declared, `authKeyFile` is not set, leaving interactive login as the fallback.

### home-manager

`home-manager` claims the `home-manager` node and configures home-manager for one user (as a NixOS module). Node shape: `home-manager "<user>" state-version="<rel>"` with repeated `session-var "<name>" "<value>"` and `program "<name>" [from="<input>"]` children. Each `program` child enables `programs.<name>`; with `from=` it also sets `programs.<name>.package` to that package from the named flake input (via `when-set` and `(pkg)`), and without it the output is what 1.0.0 wrote.

The module sets `home.stateVersion` (required), collects `session-var` children into `home.sessionVariables` (sourced only in home-manager-managed shells; display managers and non-login shells do not see them), and always sets `useUserPackages` and `useGlobalPkgs` to true for safe NixOS integration. It never emits `nix.gc` or `nix.settings` (left to NixOS). In v1, only one `home-manager` node per host is supported; multi-user and `home.packages` are follow-ups.

Validation of `home-manager.*` paths and the home-manager NixOS module import run only when the project declares home-manager as an oracle module via `oracle-modules { module "home-manager" ... }` in `knixl.kdl`, like disko or sops.
