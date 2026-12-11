//! `firewall`: the NixOS firewall. Built-in because `allow` writes nftables text into
//! `networking.firewall.extraInputRules`, and every field of it is checked before it is written:
//! an unchecked interface name or address there is a broken firewall or an injected rule.
use crate::builtin::host::unit_default;
use crate::{
    Child, Field, LowerCtx, LowerError, LowerOutput, Module, ModuleId, NodeSchema, Unit, ValueTy,
};
use kdl::{KdlNode, KdlValue};
use knixl_ir::{Assignment, AttrKey, AttrPath, NixExpr};
use knixl_kdl::{child_flag, children_named, first_arg_str};
use std::collections::BTreeMap;
use std::net::IpAddr;

pub struct Firewall {
    schema: NodeSchema,
}

impl Firewall {
    pub fn new() -> Self {
        Self { schema: schema() }
    }
}
impl Default for Firewall {
    fn default() -> Self {
        Self::new()
    }
}

impl Module for Firewall {
    fn id(&self) -> ModuleId {
        ModuleId {
            name: "firewall".into(),
            version: "1.1.0".parse().unwrap(),
        }
    }
    fn node_name(&self) -> &str {
        "firewall"
    }
    fn schema(&self) -> &NodeSchema {
        &self.schema
    }
    fn lower(&self, node: &KdlNode, ctx: &mut LowerCtx) -> Result<LowerOutput, LowerError> {
        let fw = |segs: &[&str]| {
            AttrPath(
                ["networking", "firewall"]
                    .iter()
                    .chain(segs)
                    .map(|s| AttrKey::Ident((*s).into()))
                    .collect(),
            )
        };
        let mut units = Vec::new();

        if let Some(b) = child_flag(node, "enable") {
            units.push(unit_default(assign(fw(&["enable"]), NixExpr::Bool(b))));
        }
        let nftables = child_flag(node, "nftables") == Some(true);
        if nftables {
            units.push(unit_default(assign(
                AttrPath(vec![
                    AttrKey::Ident("networking".into()),
                    AttrKey::Ident("nftables".into()),
                    AttrKey::Ident("enable".into()),
                ]),
                NixExpr::Bool(true),
            )));
        }
        ports(node, &fw(&[]), &mut units)?;
        let trusted: Vec<NixExpr> = children_named(node, "trusted-interface")
            .filter_map(first_arg_str)
            .map(NixExpr::Str)
            .collect();
        if !trusted.is_empty() {
            units.push(unit_default(assign(
                fw(&["trustedInterfaces"]),
                NixExpr::List(trusted),
            )));
        }
        if let Some(b) = child_flag(node, "allow-ping") {
            units.push(unit_default(assign(fw(&["allowPing"]), NixExpr::Bool(b))));
        }
        if let Some(b) = child_flag(node, "log-refused-connections") {
            units.push(unit_default(assign(
                fw(&["logRefusedConnections"]),
                NixExpr::Bool(b),
            )));
        }

        for iface in children_named(node, "interface") {
            let name = first_arg_str(iface)
                .ok_or_else(|| LowerError::missing("firewall.interface name"))?;
            if let Err(e) = check_iface(&name) {
                ctx.reject(iface.span(), format!("firewall: interface {e}"));
                continue;
            }
            let mut prefix = fw(&["interfaces"]);
            prefix.0.push(AttrKey::Quoted(name));
            ports(iface, &prefix, &mut units)?;
        }

        // `allow` and `extra-input-rules` share one chain, so they keep their source order.
        let mut rules: Vec<String> = Vec::new();
        for child in node.children().into_iter().flat_map(|d| d.nodes()) {
            let rule = match child.name().value() {
                "allow" => allow_rule(child),
                "extra-input-rules" => first_arg_str(child)
                    .ok_or_else(|| "extra-input-rules needs a string of nft rules".to_string()),
                _ => continue,
            };
            if !nftables {
                ctx.reject(
                    child.span(),
                    "firewall: allow and extra-input-rules need `nftables #true`: NixOS only applies extraInputRules with the nftables backend",
                );
                continue;
            }
            match rule {
                Ok(r) => rules.push(r),
                Err(e) => ctx.reject(child.span(), format!("firewall: {e}")),
            }
        }
        if !rules.is_empty() {
            units.push(unit_default(assign(
                fw(&["extraInputRules"]),
                NixExpr::IndentStr(rules.join("\n")),
            )));
        }

        Ok(LowerOutput::units(units))
    }
}

/// The four open-port lists, under `prefix` (the top-level firewall or one interface).
fn ports(node: &KdlNode, prefix: &AttrPath, units: &mut Vec<Unit>) -> Result<(), LowerError> {
    let at = |leaf: &str| {
        let mut p = prefix.clone();
        p.0.push(AttrKey::Ident(leaf.into()));
        p
    };
    for (child, leaf) in [
        ("allowed-tcp-port", "allowedTCPPorts"),
        ("allowed-udp-port", "allowedUDPPorts"),
    ] {
        let list: Vec<NixExpr> = children_named(node, child)
            .filter_map(|c| c.entries().iter().find(|e| e.name().is_none()))
            .filter_map(|e| e.value().as_integer())
            .map(NixExpr::Int)
            .collect();
        if !list.is_empty() {
            units.push(unit_default(assign(at(leaf), NixExpr::List(list))));
        }
    }
    for (child, leaf) in [
        ("allowed-tcp-range", "allowedTCPPortRanges"),
        ("allowed-udp-range", "allowedUDPPortRanges"),
    ] {
        let mut list = Vec::new();
        for c in children_named(node, child) {
            let mut range = BTreeMap::new();
            for key in ["from", "to"] {
                let v = c
                    .get(key)
                    .and_then(KdlValue::as_integer)
                    .ok_or_else(|| LowerError::missing(&format!("{child}.{key}")))?;
                range.insert(AttrKey::Ident(key.into()), NixExpr::Int(v));
            }
            list.push(NixExpr::AttrSet(range));
        }
        if !list.is_empty() {
            units.push(unit_default(assign(at(leaf), NixExpr::List(list))));
        }
    }
    Ok(())
}

/// One `allow` child as an nft rule, e.g.
/// `iifname "wlp0s20f3" ip saddr 192.168.4.0/22 tcp dport 3500-3509 accept`.
fn allow_rule(node: &KdlNode) -> Result<String, String> {
    for e in node.entries() {
        match e.name().map(|n| n.value()) {
            Some("iface" | "saddr" | "proto" | "dport" | "sport") => {}
            Some(other) => return Err(format!("allow: unknown property `{other}`")),
            None => {
                return Err("allow takes properties only, e.g. allow proto=\"tcp\" dport=80".into())
            }
        }
    }
    let text = |key: &str| -> Result<Option<String>, String> {
        match node.get(key) {
            None => Ok(None),
            Some(v) => v
                .as_string()
                .map(|s| Some(s.to_string()))
                .ok_or_else(|| format!("allow: {key} must be a string")),
        }
    };
    let port = |key: &str| -> Result<Option<String>, String> {
        match node.get(key) {
            None => Ok(None),
            Some(v) => match (v.as_integer(), v.as_string()) {
                (Some(i), _) => check_ports(&i.to_string()).map(Some),
                (_, Some(s)) => check_ports(s).map(Some),
                _ => Err(format!(
                    "allow: {key} must be a port or a range such as \"3500-3509\""
                )),
            }
            .map_err(|e| format!("allow: {key} {e}")),
        }
    };

    let mut parts = Vec::new();
    if let Some(iface) = text("iface")? {
        check_iface(&iface).map_err(|e| format!("allow: iface {e}"))?;
        parts.push(format!("iifname \"{iface}\""));
    }
    if let Some(saddr) = text("saddr")? {
        let family = check_cidr(&saddr).map_err(|e| format!("allow: saddr {e}"))?;
        parts.push(format!("{family} saddr {saddr}"));
    }
    let proto = text("proto")?;
    if let Some(p) = &proto {
        if p != "tcp" && p != "udp" {
            return Err(format!(
                "allow: proto must be \"tcp\" or \"udp\", got {p:?}"
            ));
        }
    }
    let (sport, dport) = (port("sport")?, port("dport")?);
    match (&proto, &sport, &dport) {
        (None, None, None) => {}
        (None, _, _) => return Err("allow: a port needs proto=\"tcp\" or proto=\"udp\"".into()),
        (Some(p), None, None) => parts.push(format!("meta l4proto {p}")),
        (Some(p), _, _) => {
            if let Some(s) = &sport {
                parts.push(format!("{p} sport {s}"));
            }
            if let Some(d) = &dport {
                parts.push(format!("{p} dport {d}"));
            }
        }
    }
    if parts.is_empty() {
        return Err("allow needs at least one of iface, saddr, proto, dport or sport: on its own it would accept everything".into());
    }
    parts.push("accept".into());
    Ok(parts.join(" "))
}

/// A Linux interface name: 1 to 15 bytes. Narrower than the kernel (which allows most
/// printable characters) because the name is written inside an nft string.
fn check_iface(name: &str) -> Result<(), String> {
    let ok = (1..=15).contains(&name.len())
        && name != "."
        && name != ".."
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b));
    if ok {
        Ok(())
    } else {
        Err(format!(
            "{name:?} is not an interface name: 1 to 15 letters, digits, '-', '_' or '.'"
        ))
    }
}

/// An IPv4 or IPv6 address, optionally with a prefix length. Returns the nft family keyword.
fn check_cidr(s: &str) -> Result<&'static str, String> {
    let bad = || format!("{s:?} is not an address or CIDR, e.g. \"192.168.4.0/22\"");
    let (addr, prefix) = match s.split_once('/') {
        Some((a, p)) => (a, Some(p)),
        None => (s, None),
    };
    let ip: IpAddr = addr.parse().map_err(|_| bad())?;
    let max = if ip.is_ipv4() { 32 } else { 128 };
    if let Some(p) = prefix {
        let len: u8 = p.parse().map_err(|_| bad())?;
        if len > max || p.starts_with('+') {
            return Err(bad());
        }
    }
    Ok(if ip.is_ipv4() { "ip" } else { "ip6" })
}

/// A port (1-65535) or an inclusive range `a-b` with `a < b`.
fn check_ports(s: &str) -> Result<String, String> {
    let one = |p: &str| -> Option<u16> {
        if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        p.parse::<u16>().ok().filter(|&n| n > 0)
    };
    let bad = || format!("{s:?} is not a port (1-65535) or a range such as \"3500-3509\"");
    match s.split_once('-') {
        None => one(s).map(|p| p.to_string()).ok_or_else(bad),
        Some((a, b)) => match (one(a), one(b)) {
            (Some(a), Some(b)) if a < b => Ok(format!("{a}-{b}")),
            _ => Err(bad()),
        },
    }
}

fn assign(path: AttrPath, value: NixExpr) -> Assignment {
    Assignment {
        path,
        value,
        priority: None,
        condition: None,
        doc: None,
    }
}

fn child(name: &str, ty: ValueTy, repeated: bool, doc: &str) -> Child {
    Child {
        name: name.into(),
        ty,
        required: false,
        repeated,
        delegate: false,
        doc: doc.into(),
        args: vec![],
        props: vec![],
    }
}

fn int_prop(name: &str, doc: &str) -> Field {
    Field {
        name: name.into(),
        ty: ValueTy::Int,
        required: true,
        doc: doc.into(),
    }
}

fn str_prop(name: &str, doc: &str) -> Field {
    Field {
        name: name.into(),
        ty: ValueTy::Str,
        required: false,
        doc: doc.into(),
    }
}

fn schema() -> NodeSchema {
    let range = |name: &str, doc: &str| Child {
        props: vec![
            int_prop("from", "First port of the range."),
            int_prop("to", "Last port of the range."),
        ],
        ..child(name, ValueTy::Node, true, doc)
    };
    NodeSchema {
        summary: "The NixOS firewall: open ports and ranges, per-interface ports, source-restricted rules, trusted interfaces, nftables.".into(),
        args: vec![],
        props: vec![],
        children: vec![
            child("enable", ValueTy::Bool, false, "Set networking.firewall.enable explicitly. NixOS has it on by default."),
            child("nftables", ValueTy::Bool, false, "Use the nftables backend (networking.nftables.enable). Off means iptables. allow and extra-input-rules need it."),
            child("allowed-tcp-port", ValueTy::Int, true, "A TCP port to open (networking.firewall.allowedTCPPorts)."),
            child("allowed-udp-port", ValueTy::Int, true, "A UDP port to open (networking.firewall.allowedUDPPorts)."),
            range("allowed-tcp-range", "An inclusive TCP port range to open (networking.firewall.allowedTCPPortRanges)."),
            range("allowed-udp-range", "An inclusive UDP port range to open (networking.firewall.allowedUDPPortRanges)."),
            child("trusted-interface", ValueTy::Str, true, "An interface whose traffic bypasses the firewall, e.g. \"tailscale0\" (networking.firewall.trustedInterfaces)."),
            child("allow-ping", ValueTy::Bool, false, "Set networking.firewall.allowPing. NixOS default true."),
            child("log-refused-connections", ValueTy::Bool, false, "Set networking.firewall.logRefusedConnections. NixOS default true."),
            Child {
                args: vec![Field {
                    name: "name".into(),
                    ty: ValueTy::Str,
                    required: true,
                    doc: "The interface, e.g. \"tailscale0\".".into(),
                }],
                ..child("interface", ValueTy::Node, true, "Ports open on one interface only (networking.firewall.interfaces.<name>): takes the allowed-* port and range children.")
            },
            Child {
                props: vec![
                    str_prop("iface", "Incoming interface, e.g. \"wlp0s20f3\"."),
                    str_prop("saddr", "Source address or CIDR, IPv4 or IPv6, e.g. \"192.168.4.0/22\"."),
                    str_prop("proto", "\"tcp\" or \"udp\". Needed with dport or sport."),
                    str_prop("dport", "Destination port or range, e.g. 8080 or \"3500-3509\"."),
                    str_prop("sport", "Source port or range, e.g. 1900."),
                ],
                ..child("allow", ValueTy::Node, true, "One checked accept rule in networking.firewall.extraInputRules. Needs nftables #true.")
            },
            child("extra-input-rules", ValueTy::Str, true, "Raw nft rules appended to networking.firewall.extraInputRules, unchecked. Needs nftables #true."),
        ],
        open_children: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Diagnostic, Scope};

    fn node(src: &str) -> KdlNode {
        src.parse::<kdl::KdlDocument>()
            .unwrap()
            .nodes()
            .first()
            .unwrap()
            .clone()
    }

    fn lower(src: &str) -> (Vec<Unit>, Vec<Diagnostic>) {
        let mut diags = Vec::new();
        let mut ctx = LowerCtx::new(Scope { host: "h".into() }, &mut diags, vec![]);
        let units = Firewall::new()
            .lower(&node(src), &mut ctx)
            .expect("lower ok")
            .units;
        (units, diags)
    }

    fn path(u: &Unit) -> String {
        u.assignment
            .path
            .0
            .iter()
            .map(|k| match k {
                AttrKey::Ident(s) => s.clone(),
                AttrKey::Quoted(s) => format!("{s:?}"),
            })
            .collect::<Vec<_>>()
            .join(".")
    }

    #[test]
    fn the_stdlib_children_keep_their_output() {
        let (units, diags) = lower(
            "firewall {\n    enable #true\n    nftables #true\n    allowed-tcp-port 443\n    allowed-udp-port 51820\n    allowed-tcp-range from=1714 to=1764\n    allowed-udp-range from=60000 to=61000\n    trusted-interface \"tailscale0\"\n    allow-ping #false\n    log-refused-connections #false\n}",
        );
        assert!(diags.is_empty(), "{diags:?}");
        let paths: Vec<String> = units.iter().map(path).collect();
        assert_eq!(
            paths,
            [
                "networking.firewall.enable",
                "networking.nftables.enable",
                "networking.firewall.allowedTCPPorts",
                "networking.firewall.allowedUDPPorts",
                "networking.firewall.allowedTCPPortRanges",
                "networking.firewall.allowedUDPPortRanges",
                "networking.firewall.trustedInterfaces",
                "networking.firewall.allowPing",
                "networking.firewall.logRefusedConnections",
            ]
        );
    }

    #[test]
    fn nftables_false_writes_nothing() {
        let (units, _) = lower("firewall {\n    nftables #false\n}");
        assert!(units.is_empty());
    }

    #[test]
    fn interface_ports_go_under_the_interface() {
        let (units, diags) = lower(
            "firewall {\n    interface \"tailscale0\" {\n        allowed-tcp-port 8765\n        allowed-udp-range from=1 to=2\n    }\n}",
        );
        assert!(diags.is_empty(), "{diags:?}");
        let paths: Vec<String> = units.iter().map(path).collect();
        assert_eq!(
            paths,
            [
                "networking.firewall.interfaces.\"tailscale0\".allowedTCPPorts",
                "networking.firewall.interfaces.\"tailscale0\".allowedUDPPortRanges",
            ]
        );
    }

    #[test]
    fn allow_and_raw_rules_join_in_source_order() {
        let (units, diags) = lower(
            "firewall {\n    nftables #true\n    allow iface=\"wlp0s20f3\" saddr=\"192.168.4.0/22\" proto=\"tcp\" dport=\"3500-3509\"\n    extra-input-rules \"ip saddr 10.0.0.0/8 tcp dport 9100 accept\"\n    allow iface=\"wlp0s20f3\" saddr=\"192.168.4.0/22\" proto=\"udp\" sport=1900\n    allow saddr=\"fd00::/8\" proto=\"tcp\"\n}",
        );
        assert!(diags.is_empty(), "{diags:?}");
        let rules = units
            .iter()
            .find(|u| path(u) == "networking.firewall.extraInputRules")
            .map(|u| &u.assignment.value);
        let Some(NixExpr::IndentStr(text)) = rules else {
            panic!("no extraInputRules: {rules:?}")
        };
        assert_eq!(
            text,
            "iifname \"wlp0s20f3\" ip saddr 192.168.4.0/22 tcp dport 3500-3509 accept\n\
             ip saddr 10.0.0.0/8 tcp dport 9100 accept\n\
             iifname \"wlp0s20f3\" ip saddr 192.168.4.0/22 udp sport 1900 accept\n\
             ip6 saddr fd00::/8 meta l4proto tcp accept"
        );
    }

    #[test]
    fn rules_without_nftables_are_refused() {
        let (units, diags) = lower("firewall {\n    allow proto=\"tcp\" dport=22\n}");
        assert!(units.is_empty());
        assert_eq!(diags.len(), 1);
        assert!(diags[0].message.contains("nftables #true"), "{diags:?}");
    }

    #[test]
    fn every_bad_allow_field_is_refused() {
        for (rule, want) in [
            ("iface=\"eth0\\\" accept\"", "not an interface name"),
            ("iface=\"averyveryverylongname\"", "not an interface name"),
            ("saddr=\"10.0.0.0/8 accept\"", "not an address"),
            ("saddr=\"10.0.0.0/33\"", "not an address"),
            ("saddr=\"10.0.0.0/+8\"", "not an address"),
            ("proto=\"icmp\"", "proto must be"),
            ("dport=22", "needs proto"),
            ("proto=\"tcp\" dport=0", "not a port"),
            ("proto=\"tcp\" dport=\"9-1\"", "not a port"),
            ("proto=\"tcp\" dport=\"80 accept\"", "not a port"),
            ("bogus=1", "unknown property"),
            ("", "at least one"),
        ] {
            let src = format!("firewall {{\n    nftables #true\n    allow {rule}\n}}");
            let (units, diags) = lower(&src);
            assert!(
                units
                    .iter()
                    .all(|u| path(u) != "networking.firewall.extraInputRules"),
                "{rule}"
            );
            assert_eq!(diags.len(), 1, "{rule}: {diags:?}");
            assert!(
                diags[0].message.contains(want),
                "{rule}: {}",
                diags[0].message
            );
        }
    }

    #[test]
    fn a_bad_interface_name_is_refused() {
        let (units, diags) =
            lower("firewall {\n    interface \"a/b\" {\n        allowed-tcp-port 1\n    }\n}");
        assert!(units.is_empty());
        assert_eq!(diags.len(), 1, "{diags:?}");
    }
}
