//! `os`: core host configuration (identity, boot, and system tunables). A built-in module;
//! see docs/04-template-grammar.md for why, and for where networking.hostName lives instead.
use crate::builtin::host::unit_default;
use crate::{
    Child, LowerCtx, LowerError, LowerOutput, Module, ModuleId, NodeSchema, Unit, ValueTy,
};
use kdl::KdlNode;
use knixl_ir::{Assignment, AttrKey, AttrPath, InterpPart, NixExpr};
use knixl_kdl::{child_arg_str, children_named, first_arg_str};
use std::collections::BTreeMap;

pub struct Os {
    schema: NodeSchema,
}

impl Os {
    pub fn new() -> Self {
        Self { schema: schema() }
    }
}
impl Default for Os {
    fn default() -> Self {
        Self::new()
    }
}

impl Module for Os {
    fn id(&self) -> ModuleId {
        ModuleId {
            name: "os".into(),
            version: "1.0.0".parse().unwrap(),
        }
    }
    fn node_name(&self) -> &str {
        "os"
    }
    fn schema(&self) -> &NodeSchema {
        &self.schema
    }
    fn lower(&self, node: &KdlNode, _ctx: &mut LowerCtx) -> Result<LowerOutput, LowerError> {
        let mut units: Vec<Unit> = Vec::new();

        if let Some(v) = child_arg_str(node, "state-version") {
            units.push(unit_default(assign(
                idents(&["system", "stateVersion"]),
                s(&v),
            )));
        }

        if let Some(loader) = child_arg_str(node, "boot-loader") {
            if loader != "systemd-boot" {
                return Err(LowerError::Other(format!(
                    "os: unknown boot-loader `{loader}` (only `systemd-boot`)"
                )));
            }
            units.push(unit_default(assign(
                idents(&["boot", "loader", "systemd-boot", "enable"]),
                NixExpr::Bool(true),
            )));
        }

        if let Some(b) = child_bool(node, "efi-can-touch-variables") {
            units.push(unit_default(assign(
                idents(&["boot", "loader", "efi", "canTouchEfiVariables"]),
                NixExpr::Bool(b),
            )));
        }

        if let Some(kp) = child_arg_str(node, "kernel-package") {
            units.push(unit_default(assign(
                idents(&["boot", "kernelPackages"]),
                pkg(&kp),
            )));
        }

        let sysctl = collect_prop_map(node, "sysctl");
        if !sysctl.is_empty() {
            let mut m: BTreeMap<AttrKey, NixExpr> = BTreeMap::new();
            for (k, v) in &sysctl {
                m.insert(AttrKey::Quoted(k.clone()), scalar_expr(v));
            }
            units.push(unit_default(assign(
                idents(&["boot", "kernel", "sysctl"]),
                NixExpr::AttrSet(m),
            )));
        }

        let modules: Vec<String> = children_named(node, "kernel-module")
            .filter_map(first_arg_str)
            .collect();
        if !modules.is_empty() {
            units.push(unit_default(assign(
                idents(&["boot", "kernelModules"]),
                NixExpr::List(modules.iter().map(|m| s(m)).collect()),
            )));
        }

        let params: Vec<String> = children_named(node, "kernel-param")
            .filter_map(first_arg_str)
            .collect();
        if !params.is_empty() {
            units.push(unit_default(assign(
                idents(&["boot", "kernelParams"]),
                NixExpr::List(params.iter().map(|p| s(p)).collect()),
            )));
        }

        let mut rules: Vec<NixExpr> = Vec::new();
        for child in children_named(node, "tmpfiles-rule") {
            rules.push(tmpfiles_line(child)?);
        }
        if !rules.is_empty() {
            units.push(unit_default(assign(
                idents(&["systemd", "tmpfiles", "rules"]),
                NixExpr::List(rules),
            )));
        }

        if let Some(tz) = child_arg_str(node, "timezone") {
            units.push(unit_default(assign(idents(&["time", "timeZone"]), s(&tz))));
        }
        if let Some(loc) = child_arg_str(node, "locale") {
            units.push(unit_default(assign(
                idents(&["i18n", "defaultLocale"]),
                s(&loc),
            )));
        }
        if let Some(b) = child_bool(node, "nix-channel") {
            units.push(unit_default(assign(
                idents(&["nix", "channel", "enable"]),
                NixExpr::Bool(b),
            )));
        }
        if let Some(b) = child_bool(node, "mutable-users") {
            units.push(unit_default(assign(
                idents(&["users", "mutableUsers"]),
                NixExpr::Bool(b),
            )));
        }

        let features: Vec<String> = children_named(node, "experimental-feature")
            .filter_map(first_arg_str)
            .collect();
        if !features.is_empty() {
            units.push(unit_default(assign(
                idents(&["nix", "settings", "experimental-features"]),
                NixExpr::List(features.iter().map(|f| s(f)).collect()),
            )));
        }
        let trusted: Vec<String> = children_named(node, "trusted-user")
            .filter_map(first_arg_str)
            .collect();
        if !trusted.is_empty() {
            units.push(unit_default(assign(
                idents(&["nix", "settings", "trusted-users"]),
                NixExpr::List(trusted.iter().map(|u| s(u)).collect()),
            )));
        }
        for (k, v) in collect_prop_map(node, "nix-setting") {
            units.push(unit_default(assign(
                AttrPath(vec![
                    AttrKey::Ident("nix".into()),
                    AttrKey::Ident("settings".into()),
                    AttrKey::Ident(k),
                ]),
                scalar_expr(&v),
            )));
        }

        let packages: Vec<String> = children_named(node, "system-package")
            .filter_map(first_arg_str)
            .collect();
        if !packages.is_empty() {
            units.push(unit_default(assign(
                idents(&["environment", "systemPackages"]),
                NixExpr::List(packages.iter().map(|p| pkg(p)).collect()),
            )));
        }

        let session = collect_prop_map(node, "session-variable");
        if !session.is_empty() {
            let mut m: BTreeMap<AttrKey, NixExpr> = BTreeMap::new();
            for (k, v) in &session {
                // Ident, so a conventional NAME renders bare; the emitter quotes anything that
                // is not a valid bare attribute name.
                m.insert(AttrKey::Ident(k.clone()), scalar_expr(v));
            }
            units.push(unit_default(assign(
                idents(&["environment", "sessionVariables"]),
                NixExpr::AttrSet(m),
            )));
        }

        Ok(LowerOutput::units(units))
    }
}

// ---- helpers ----

fn s(v: &str) -> NixExpr {
    NixExpr::Str(v.to_string())
}

fn pkg(name: &str) -> NixExpr {
    NixExpr::Select(
        Box::new(NixExpr::Ref("pkgs".into())),
        vec![name.to_string()],
    )
}

fn idents(segs: &[&str]) -> AttrPath {
    AttrPath(segs.iter().map(|s| AttrKey::Ident((*s).into())).collect())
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

/// A bool-flag child: present with an explicit bool wins, bare presence is true, absence is None.
fn child_bool(node: &KdlNode, name: &str) -> Option<bool> {
    let child = children_named(node, name).next()?;
    Some(
        child
            .entries()
            .iter()
            .find(|e| e.name().is_none())
            .and_then(|e| e.value().as_bool())
            .unwrap_or(true),
    )
}

/// Read the props of every `<name>` child into one map, preserving native scalar types. Keys sort
/// (BTreeMap) so emit is deterministic regardless of KDL source order.
fn collect_prop_map(node: &KdlNode, name: &str) -> BTreeMap<String, kdl::KdlValue> {
    let mut map = BTreeMap::new();
    for child in children_named(node, name) {
        for entry in child.entries().iter().filter(|e| e.name().is_some()) {
            map.insert(
                entry.name().unwrap().value().to_string(),
                entry.value().clone(),
            );
        }
    }
    map
}

/// Compose one `systemd.tmpfiles.rules` line: `type path mode user group age argument`. Unset
/// fields become `-`, which is tmpfiles' own "leave this to the default" marker, so the seven
/// columns are always present and the line stays readable next to the KDL that produced it.
fn tmpfiles_line(child: &KdlNode) -> Result<NixExpr, LowerError> {
    let path = first_arg_str(child).ok_or_else(|| {
        LowerError::Other(
            "os: tmpfiles-rule needs a path argument, e.g. tmpfiles-rule \"/var/lib/x\" type=\"d\""
                .into(),
        )
    })?;
    let ty = opt_prop(child, "type").ok_or_else(|| {
        LowerError::Other(format!(
            "os: tmpfiles-rule \"{path}\" needs type=, e.g. type=\"d\" for a directory"
        ))
    })?;
    let field = |name: &str| opt_prop(child, name).unwrap_or_else(|| "-".into());
    let head = [
        ty,
        path.clone(),
        field("mode"),
        field("user"),
        field("group"),
        field("age"),
    ]
    .join(" ");
    let Some(package) = opt_prop(child, "package") else {
        for key in ["path", "from"] {
            if opt_prop(child, key).is_some() {
                return Err(LowerError::Other(format!(
                    "os: tmpfiles-rule \"{path}\": {key}= only goes with package="
                )));
            }
        }
        return Ok(s(&format!("{head} {}", field("argument"))));
    };
    if opt_prop(child, "argument").is_some() {
        return Err(LowerError::Other(format!(
            "os: tmpfiles-rule \"{path}\": package= and argument= cannot both be set: package= is the argument"
        )));
    }
    let pkg_expr = crate::builtin::package::pkg_ref(&package, opt_prop(child, "from").as_deref())
        .map_err(|e| LowerError::Other(format!("os: tmpfiles-rule \"{path}\": {e}")))?;
    let mut parts = vec![
        InterpPart::Lit(format!("{head} ")),
        InterpPart::Expr(pkg_expr),
    ];
    if let Some(sub) = opt_prop(child, "path") {
        parts.push(InterpPart::Lit(format!("/{}", sub.trim_start_matches('/'))));
    }
    Ok(NixExpr::Interp(parts))
}

fn opt_prop(node: &KdlNode, key: &str) -> Option<String> {
    node.get(key)
        .and_then(|v| v.as_string())
        .map(str::to_string)
}

fn scalar_expr(v: &kdl::KdlValue) -> NixExpr {
    if let Some(b) = v.as_bool() {
        NixExpr::Bool(b)
    } else if let Some(i) = v.as_integer() {
        NixExpr::Int(i)
    } else {
        NixExpr::Str(v.as_string().unwrap_or_default().to_string())
    }
}

fn schema() -> NodeSchema {
    NodeSchema {
        summary: "Core host configuration: identity, boot, and system tunables.".into(),
        args: vec![],
        props: vec![],
        children: vec![
            node_child(
                "state-version",
                ValueTy::Str,
                "system.stateVersion, e.g. \"25.11\".",
            ),
            node_child(
                "boot-loader",
                ValueTy::Str,
                "Boot loader (only \"systemd-boot\"): boot.loader.systemd-boot.enable.",
            ),
            node_child(
                "efi-can-touch-variables",
                ValueTy::Bool,
                "boot.loader.efi.canTouchEfiVariables.",
            ),
            node_child(
                "kernel-package",
                ValueTy::Str,
                "boot.kernelPackages, a pkgs attr, e.g. \"linuxPackages_6_18\".",
            ),
            node_child("timezone", ValueTy::Str, "time.timeZone."),
            node_child("locale", ValueTy::Str, "i18n.defaultLocale."),
            node_child("mutable-users", ValueTy::Bool, "users.mutableUsers."),
            node_child(
                "nix-channel",
                ValueTy::Bool,
                "nix.channel.enable; #false for a flake-only system.",
            ),
            list_child(
                "sysctl",
                ValueTy::Node,
                "boot.kernel.sysctl entries as props, e.g. sysctl \"net.ipv4.ip_forward\"=1.",
            ),
            list_child(
                "kernel-module",
                ValueTy::Str,
                "boot.kernelModules entry, e.g. \"br_netfilter\". Repeatable.",
            ),
            list_child(
                "kernel-param",
                ValueTy::Str,
                "boot.kernelParams entry, e.g. \"xe.enable_psr=0\". Repeatable.",
            ),
            list_child(
                "tmpfiles-rule",
                ValueTy::Node,
                "systemd.tmpfiles.rules entry: a path plus type= and optional mode=/user=/group=/age=/argument=. package= (with optional path= and from=) makes the argument a package's store path, e.g. tmpfiles-rule \"/bin/bash\" type=\"L+\" package=\"bashInteractive\" path=\"bin/bash\". Repeatable.",
            ),
            list_child(
                "experimental-feature",
                ValueTy::Str,
                "nix.settings.experimental-features entry. Repeatable.",
            ),
            list_child(
                "trusted-user",
                ValueTy::Str,
                "nix.settings.trusted-users entry. Repeatable.",
            ),
            list_child(
                "nix-setting",
                ValueTy::Node,
                "Scalar nix.settings entries as props, e.g. nix-setting \"max-jobs\"=4.",
            ),
            list_child(
                "system-package",
                ValueTy::Str,
                "environment.systemPackages entry, a pkgs attr. Repeatable.",
            ),
            list_child(
                "session-variable",
                ValueTy::Node,
                "environment.sessionVariables entries as props, e.g. session-variable \"EDITOR\"=\"vim\".",
            ),
        ],
        open_children: false,
    }
}

/// A child that takes one value per host (the list-shaped ones use `list_child`).
fn node_child(name: &str, ty: ValueTy, doc: &str) -> Child {
    Child {
        repeated: false,
        ..list_child(name, ty, doc)
    }
}

/// A child that may appear any number of times, each occurrence adding entries.
fn list_child(name: &str, ty: ValueTy, doc: &str) -> Child {
    Child {
        name: name.into(),
        ty,
        required: false,
        repeated: true,
        delegate: false,
        doc: doc.into(),
        args: vec![],
        props: vec![],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Scope;

    fn node(src: &str) -> KdlNode {
        src.parse::<kdl::KdlDocument>()
            .unwrap()
            .nodes()
            .first()
            .unwrap()
            .clone()
    }

    fn lower_ok(src: &str) -> Vec<Unit> {
        let m = Os::new();
        let mut diags = Vec::new();
        let mut ctx = LowerCtx::new(Scope { host: "nas".into() }, &mut diags, vec![]);
        m.lower(&node(src), &mut ctx).expect("lower ok").units
    }

    #[test]
    fn a_scalar_child_given_twice_is_refused() {
        // #107: every child was repeatable, so the second timezone passed validation and
        // lower() silently took the first.
        for child in [
            "state-version \"25.11\"",
            "boot-loader \"systemd-boot\"",
            "efi-can-touch-variables #true",
            "kernel-package \"linuxPackages_6_18\"",
            "timezone \"UTC\"",
            "locale \"en_GB.UTF-8\"",
            "mutable-users #false",
            "nix-channel #false",
        ] {
            let src = format!("os {{\n    {child}\n    {child}\n}}");
            let errs = Os::new().schema().validate(&node(&src)).unwrap_err();
            assert_eq!(errs.len(), 1, "{child}: {errs:?}");
        }
    }

    #[test]
    fn list_children_stay_repeatable() {
        let src = "os {\n    kernel-module \"kvm-amd\"\n    kernel-module \"vfio\"\n    system-package \"git\"\n    system-package \"htop\"\n    sysctl \"vm.swappiness\"=10\n    sysctl \"net.core.somaxconn\"=1024\n}";
        assert!(Os::new().schema().validate(&node(src)).is_ok());
    }

    fn find<'a>(units: &'a [Unit], path: &str) -> Option<&'a NixExpr> {
        units
            .iter()
            .map(|u| &u.assignment)
            .find(|a| {
                a.path
                    .0
                    .iter()
                    .map(|k| match k {
                        AttrKey::Ident(s) => s.clone(),
                        AttrKey::Quoted(s) => format!("\"{s}\""),
                    })
                    .collect::<Vec<_>>()
                    .join(".")
                    == path
            })
            .map(|a| &a.value)
    }

    #[test]
    fn identity_and_boot_lower() {
        let units = lower_ok(
            "os {\n    state-version \"25.11\"\n    boot-loader \"systemd-boot\"\n    efi-can-touch-variables #true\n    kernel-package \"linuxPackages_6_18\"\n    timezone \"Europe/London\"\n    locale \"en_GB.UTF-8\"\n}",
        );
        assert!(
            matches!(find(&units, "system.stateVersion"), Some(NixExpr::Str(s)) if s == "25.11")
        );
        assert!(matches!(
            find(&units, "boot.loader.systemd-boot.enable"),
            Some(NixExpr::Bool(true))
        ));
        assert!(matches!(
            find(&units, "boot.loader.efi.canTouchEfiVariables"),
            Some(NixExpr::Bool(true))
        ));
        assert!(matches!(
            find(&units, "boot.kernelPackages"),
            Some(NixExpr::Select(_, segs)) if segs == &["linuxPackages_6_18".to_string()]
        ));
        assert!(
            matches!(find(&units, "time.timeZone"), Some(NixExpr::Str(s)) if s == "Europe/London")
        );
        assert!(
            matches!(find(&units, "i18n.defaultLocale"), Some(NixExpr::Str(s)) if s == "en_GB.UTF-8")
        );
    }

    #[test]
    fn sysctl_emits_a_native_typed_attrset() {
        let units = lower_ok("os {\n    sysctl \"net.ipv4.ip_forward\"=1 \"vm.swappiness\"=10\n}");
        let NixExpr::AttrSet(m) = find(&units, "boot.kernel.sysctl").unwrap() else {
            panic!("sysctl not an attrset")
        };
        assert!(matches!(
            m.get(&AttrKey::Quoted("net.ipv4.ip_forward".into())),
            Some(NixExpr::Int(1))
        ));
        assert!(matches!(
            m.get(&AttrKey::Quoted("vm.swappiness".into())),
            Some(NixExpr::Int(10))
        ));
    }

    #[test]
    fn nix_settings_lists_and_scalars() {
        let units = lower_ok(
            "os {\n    experimental-feature \"nix-command\"\n    experimental-feature \"flakes\"\n    trusted-user \"wes\"\n    nix-setting \"max-jobs\"=4\n}",
        );
        let NixExpr::List(feats) = find(&units, "nix.settings.experimental-features").unwrap()
        else {
            panic!()
        };
        assert_eq!(feats.len(), 2);
        let NixExpr::List(users) = find(&units, "nix.settings.trusted-users").unwrap() else {
            panic!()
        };
        assert!(matches!(&users[0], NixExpr::Str(s) if s == "wes"));
        assert!(matches!(
            find(&units, "nix.settings.max-jobs"),
            Some(NixExpr::Int(4))
        ));
    }

    #[test]
    fn mutable_users_and_packages() {
        let units = lower_ok(
            "os {\n    mutable-users #false\n    system-package \"vim\"\n    system-package \"git\"\n}",
        );
        assert!(matches!(
            find(&units, "users.mutableUsers"),
            Some(NixExpr::Bool(false))
        ));
        let NixExpr::List(pkgs) = find(&units, "environment.systemPackages").unwrap() else {
            panic!()
        };
        assert_eq!(pkgs.len(), 2);
        assert!(matches!(
            &pkgs[0],
            NixExpr::Select(_, segs) if segs == &["vim".to_string()]
        ));
    }

    #[test]
    fn empty_os_emits_nothing() {
        assert!(lower_ok("os {\n}").is_empty());
    }

    #[test]
    fn kernel_modules_lower_to_a_string_list_in_source_order() {
        let units =
            lower_ok("os {\n    kernel-module \"br_netfilter\"\n    kernel-module \"overlay\"\n}");
        let NixExpr::List(mods) = find(&units, "boot.kernelModules").unwrap() else {
            panic!("kernelModules is not a list")
        };
        assert!(matches!(&mods[0], NixExpr::Str(s) if s == "br_netfilter"));
        assert!(matches!(&mods[1], NixExpr::Str(s) if s == "overlay"));
    }

    #[test]
    fn kernel_params_lower_to_a_string_list_in_source_order() {
        let units = lower_ok(
            "os {\n    kernel-param \"xe.enable_psr=0\"\n    kernel-param \"xe.enable_panel_replay=0\"\n}",
        );
        let NixExpr::List(params) = find(&units, "boot.kernelParams").unwrap() else {
            panic!("kernelParams is not a list")
        };
        assert!(matches!(&params[0], NixExpr::Str(s) if s == "xe.enable_psr=0"));
        assert!(matches!(&params[1], NixExpr::Str(s) if s == "xe.enable_panel_replay=0"));
    }

    #[test]
    fn nix_channel_false_disables_channels() {
        let units = lower_ok("os {\n    nix-channel #false\n}");
        assert!(matches!(
            find(&units, "nix.channel.enable"),
            Some(NixExpr::Bool(false))
        ));
    }

    #[test]
    fn session_variables_render_bare_when_the_name_allows() {
        let units = lower_ok(
            "os {\n    session-variable \"KDIR\"=\"/var/lib/bench/kdir\" \"EDITOR\"=\"vim\"\n}",
        );
        let NixExpr::AttrSet(m) = find(&units, "environment.sessionVariables").unwrap() else {
            panic!("sessionVariables is not an attrset")
        };
        assert!(
            matches!(m.get(&AttrKey::Ident("KDIR".into())), Some(NixExpr::Str(s)) if s == "/var/lib/bench/kdir")
        );
        assert!(
            matches!(m.get(&AttrKey::Ident("EDITOR".into())), Some(NixExpr::Str(s)) if s == "vim")
        );
    }

    #[test]
    fn tmpfiles_rules_fill_every_column_and_default_to_dash() {
        let units = lower_ok(
            "os {\n    tmpfiles-rule \"/var/lib/bench\" type=\"d\" mode=\"0755\" user=\"wes\" group=\"users\"\n    tmpfiles-rule \"/tmp/scratch\" type=\"d\" mode=\"1777\" age=\"10d\"\n    tmpfiles-rule \"/etc/foo.conf\" type=\"L\" argument=\"/nix/store/x-foo.conf\"\n}",
        );
        let NixExpr::List(rules) = find(&units, "systemd.tmpfiles.rules").unwrap() else {
            panic!("tmpfiles.rules is not a list")
        };
        let line = |i: usize| match &rules[i] {
            NixExpr::Str(s) => s.clone(),
            other => panic!("rule {i} is not a string: {other:?}"),
        };
        assert_eq!(line(0), "d /var/lib/bench 0755 wes users - -");
        assert_eq!(line(1), "d /tmp/scratch 1777 - - 10d -");
        assert_eq!(line(2), "L /etc/foo.conf - - - - /nix/store/x-foo.conf");
    }

    fn emitted(e: &NixExpr) -> String {
        let mut w = knixl_ir::Writer::new();
        knixl_ir::emit::emit_expr(&mut w, e);
        w.into_string()
    }

    #[test]
    fn a_tmpfiles_rule_can_point_at_a_package() {
        let units = lower_ok(
            "os {\n    tmpfiles-rule \"/bin/bash\" type=\"L+\" package=\"bashInteractive\" path=\"bin/bash\"\n    tmpfiles-rule \"/opt/py\" type=\"L+\" package=\"python3Packages.python\"\n    tmpfiles-rule \"/usr/bin/mise\" type=\"L+\" package=\"mise\" path=\"/bin/mise\" from=\"nixpkgs-unstable\"\n}",
        );
        let NixExpr::List(rules) = find(&units, "systemd.tmpfiles.rules").unwrap() else {
            panic!("tmpfiles.rules is not a list")
        };
        assert_eq!(
            emitted(&rules[0]),
            r#""L+ /bin/bash - - - - ${pkgs.bashInteractive}/bin/bash""#
        );
        assert_eq!(
            emitted(&rules[1]),
            r#""L+ /opt/py - - - - ${pkgs.python3Packages.python}""#
        );
        let from = emitted(&rules[2]);
        assert!(
            from.starts_with(r#""L+ /usr/bin/mise - - - - ${(import inputs."nixpkgs-unstable""#)
                && from.ends_with(r#")."mise"}/bin/mise""#),
            "{from}"
        );
    }

    #[test]
    fn a_tmpfiles_package_conflicts_are_errors() {
        for (rule, want) in [
            ("package=\"bash\" argument=\"/x\"", "cannot both be set"),
            ("path=\"bin/bash\"", "only goes with package="),
            ("from=\"nixpkgs-unstable\"", "only goes with package="),
            ("package=\"bash\" from=\"nixpkgs\"", "host's own pkgs"),
        ] {
            let src = format!("os {{\n    tmpfiles-rule \"/bin/bash\" type=\"L+\" {rule}\n}}");
            let mut diags = Vec::new();
            let mut ctx = LowerCtx::new(Scope { host: "nas".into() }, &mut diags, vec![]);
            match Os::new().lower(&node(&src), &mut ctx) {
                Err(e) => assert!(e.to_string().contains(want), "{rule}: {e}"),
                Ok(_) => panic!("{rule} should be refused"),
            }
        }
    }

    #[test]
    fn a_tmpfiles_rule_without_a_type_is_an_error() {
        let m = Os::new();
        let mut diags = Vec::new();
        let mut ctx = LowerCtx::new(Scope { host: "nas".into() }, &mut diags, vec![]);
        // LowerOutput has no Debug impl, so match rather than expect_err.
        match m.lower(
            &node("os {\n    tmpfiles-rule \"/var/lib/bench\"\n}"),
            &mut ctx,
        ) {
            Err(e) => assert!(
                e.to_string().contains("needs type="),
                "error should name the missing field: {e}"
            ),
            Ok(_) => panic!("a rule with no type cannot be composed"),
        }
    }
}
