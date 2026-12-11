# Firewall rules and package references

Closes #153, #154 and #159.

## Problem

Three gaps from bessie, the laptop, all of which went through raw-nix:

- **#153**: ports open on one interface only (`networking.firewall.interfaces.<if>.*`), and source-restricted rules (TCP 3500-3509 from 192.168.4.0/22 on wlp0s20f3, UDP from source port 1900). The `firewall` module has neither.
- **#154**: tmpfiles rules whose target is a store path (`L+ /bin/bash - - - - ${pkgs.bashInteractive}/bin/bash`). `tmpfiles-rule` only takes a plain string argument.
- **#159**: `program "mise" from="nixpkgs-unstable"` on `home-manager`, the same way `package ... from=` works.

The last two share a cause: nothing in knixl can emit a package reference inside a string, and the template grammar can't emit a package reference at all.

## Decisions

### Interpolated strings in the IR

Add `NixExpr::Interp(Vec<InterpPart>)`, where `InterpPart` is `Lit(String)` or `Expr(NixExpr)`. It emits `"lit${expr}lit"`, with the same escaping as `Str` for the literal parts (including `${` in literals). It is the only way a store path ends up inside a string, so string assignments stay `Str` everywhere else and existing output doesn't change.

### One package reference helper

`package.rs` already turns `from=` into `import inputs."<input>" { inherit (config.nixpkgs) config; system = ...; }`. That moves to a shared `pkg_ref(name, from: Option<&str>) -> NixExpr` in `knixl-modules`, with `from="nixpkgs"` still refused, so `package`, `tmpfiles-rule` and the template form all build the same expression. The pipeline's existing check that `from=` names an input declared in `system {}` applies to every use.

### tmpfiles-rule package= (#154)

`tmpfiles-rule` gains `package=`, optional `path=` and optional `from=`, as an alternative to `argument=`:

```kdl
os {
    tmpfiles-rule "/bin/bash" type="L+" package="bashInteractive" path="bin/bash"
    tmpfiles-rule "/usr/bin/python3" type="L+" package="python3" path="bin/python3"
}
```

emits `"L+ /bin/bash - - - - ${pkgs.bashInteractive}/bin/bash"`. `package=` and `argument=` together are refused. No separate `link` node: `type="L+"` already says it, and one node is less to learn.

### Template package form (#159)

A new template value, `(pkg)"{p}"`, emits `pkgs.<name>`. A `from=` property on the `set` statement that carries it switches it to the input form. For a `from=` that's only sometimes given, a new `when-set "<lookup>" { ... }` block emits its body only when that lookup is bound. The home-manager module becomes:

```kdl
child "program" repeated=#true doc="..." {
    arg "name" type="string" required=#true
    prop "from" type="string" doc="Take the package from this flake input."
}
...
for-each "p" in "program" {
    set "home-manager.users.{name}.programs.{p.name}.enable" #true
    when-set "p.from" {
        set "home-manager.users.{name}.programs.{p.name}.package" (pkg)"{p.name}" from="{p.from}"
    }
}
```

`program "git"` (no `from=`) emits exactly what it does today. The module goes to 1.1.0.

### firewall becomes a built-in (#153)

Rules go into `networking.firewall.extraInputRules`, which is nft text. A typo or a stray quote there is either a broken firewall or an injection, so every field is parsed before it's written: interface names as 1 to 15 letters, digits, `-`, `_` or `.` (narrower than the kernel allows, since the name sits inside an nft string), addresses as IPv4 or IPv6 addresses with an optional prefix length, ports as 1-65535 or `a-b` ranges with `a < b`, protocol as `tcp` or `udp`. The template grammar can't validate any of that, so `firewall` moves from a declarative stdlib module to a built-in Rust module, as `incus` and `os` are.

Existing children keep their names and their output byte for byte (the golden examples prove it), and the module version goes from 1.0.0 to 1.1.0 so the lock records the change. The new children:

```kdl
firewall {
    nftables #true
    interface "tailscale0" {
        allowed-tcp-port 8765
    }
    allow iface="wlp0s20f3" saddr="192.168.4.0/22" proto="tcp" dport="3500-3509"
    allow iface="wlp0s20f3" saddr="192.168.4.0/22" proto="udp" sport=1900
    extra-input-rules "ip saddr 10.0.0.0/8 tcp dport 9100 accept"
}
```

- `interface "<name>"` takes the same port and range children as the top level and writes `networking.firewall.interfaces.<name>.*`.
- `allow` writes one nft line per rule, e.g. `iifname "wlp0s20f3" ip saddr 192.168.4.0/22 tcp dport 3500-3509 accept`. All fields are optional, apart from `proto` whenever a port is given. An IPv6 `saddr` writes `ip6 saddr`.
- `extra-input-rules` is the raw fallback, repeatable, passed through as-is. It's the one place knixl doesn't check the nft text, which is why it is separate from `allow`.
- `allow` and `extra-input-rules` need `nftables #true`, because `extraInputRules` only works with the nftables backend. Without it they are refused, so they can't be silently ignored.

## Not doing

- A `link` node (see above).
- Output, forward or NAT rules. `extraForwardRules` and nftables tables stay with raw-nix or imported modules.
- `iptables` equivalents for `allow`.
- Package references in `set` values beyond the `(pkg)` form, e.g. lists of packages for `home.packages`. That follows once `(pkg)` exists.

## Tests

- IR: `Interp` escaping and emission.
- `os`: `tmpfiles-rule` with `package=`, with `from=`, and with both `package=` and `argument=` (refused).
- `firewall`: every existing child gives the same bytes as 1.0.0. Each new child lowers as shown. Every validation rule refuses a bad value, including an interface name with a quote, a CIDR with a trailing rule and port 0. `allow` without `nftables` is refused.
- home-manager: `program` with and without `from=`, and the existing example unchanged.
