//! `service`: run a program as a systemd service started at boot. Built-in because `ExecStart`
//! usually needs a package's store path, which only a built-in can splice into the command.
use crate::builtin::host::unit_default;
use crate::{
    Child, Field, LowerCtx, LowerError, LowerOutput, Module, ModuleId, NodeSchema, Unit, ValueTy,
};
use kdl::KdlNode;
use knixl_ir::{Assignment, AttrKey, AttrPath, InterpPart, NixExpr};
use knixl_kdl::{child_arg_str, child_flag, children_named, first_arg_str};
use std::collections::BTreeMap;

pub struct Service {
    schema: NodeSchema,
}

impl Service {
    pub fn new() -> Self {
        Self { schema: schema() }
    }
}
impl Default for Service {
    fn default() -> Self {
        Self::new()
    }
}

impl Module for Service {
    fn id(&self) -> ModuleId {
        ModuleId {
            name: "service".into(),
            version: "1.0.0".parse().unwrap(),
        }
    }
    fn node_name(&self) -> &str {
        "service"
    }
    fn schema(&self) -> &NodeSchema {
        &self.schema
    }
    fn lower(&self, node: &KdlNode, _ctx: &mut LowerCtx) -> Result<LowerOutput, LowerError> {
        let name = first_arg_str(node).ok_or_else(|| LowerError::missing("service name"))?;
        let err = |msg: String| LowerError::Other(format!("service \"{name}\": {msg}"));
        let prop = |key: &str| {
            node.get(key)
                .and_then(|v| v.as_string())
                .map(str::to_string)
        };
        let exec = prop("exec").ok_or_else(|| err("needs exec=, the command to run".into()))?;

        let exec_start = match prop("package") {
            Some(package) => {
                let pkg = crate::builtin::package::pkg_ref(&package, prop("from").as_deref())
                    .map_err(err)?;
                NixExpr::Interp(vec![
                    InterpPart::Expr(pkg),
                    InterpPart::Lit(format!("/{}", exec.trim_start_matches('/'))),
                ])
            }
            None if prop("from").is_some() => {
                return Err(err("from= only goes with package=".into()))
            }
            None if !exec.starts_with('/') => {
                return Err(err(format!(
                    "exec \"{exec}\" is not an absolute path: add package= to run it from a package, e.g. package=\"my-tool\" exec=\"bin/my-tool\""
                )))
            }
            None => NixExpr::Str(exec),
        };

        let dynamic_user = child_flag(node, "dynamic-user") == Some(true);
        let user = child_arg_str(node, "user");
        if dynamic_user && user.is_some() {
            return Err(err(
                "dynamic-user and user cannot both be set: dynamic-user makes a user for the service".into(),
            ));
        }

        let base = AttrPath(vec![
            AttrKey::Ident("systemd".into()),
            AttrKey::Ident("services".into()),
            AttrKey::Quoted(name.clone()),
        ]);
        let at = |segs: &[&str]| {
            let mut p = base.clone();
            p.0.extend(segs.iter().map(|s| AttrKey::Ident((*s).into())));
            p
        };
        let strs = |child: &str| -> Vec<NixExpr> {
            children_named(node, child)
                .filter_map(first_arg_str)
                .map(NixExpr::Str)
                .collect()
        };
        let mut units: Vec<Unit> = Vec::new();
        let mut push =
            |path: AttrPath, value: NixExpr| units.push(unit_default(assign(path, value)));

        if let Some(d) = child_arg_str(node, "description") {
            push(at(&["description"]), NixExpr::Str(d));
        }
        push(
            at(&["wantedBy"]),
            NixExpr::List(vec![NixExpr::Str("multi-user.target".into())]),
        );
        let after = strs("after");
        if !after.is_empty() {
            push(at(&["after"]), NixExpr::List(after.clone()));
            push(at(&["wants"]), NixExpr::List(after));
        }
        let mut env = BTreeMap::new();
        for child in children_named(node, "environment") {
            for e in child.entries().iter() {
                let (Some(k), Some(v)) = (e.name(), e.value().as_string()) else {
                    return Err(err(
                        "environment takes NAME=\"value\" properties, e.g. environment RUST_LOG=\"info\"".into(),
                    ));
                };
                env.insert(AttrKey::Ident(k.value().into()), NixExpr::Str(v.into()));
            }
        }
        if !env.is_empty() {
            push(at(&["environment"]), NixExpr::AttrSet(env));
        }

        push(at(&["serviceConfig", "ExecStart"]), exec_start);
        push(
            at(&["serviceConfig", "Restart"]),
            NixExpr::Str(child_arg_str(node, "restart").unwrap_or_else(|| "on-failure".into())),
        );
        if dynamic_user {
            push(at(&["serviceConfig", "DynamicUser"]), NixExpr::Bool(true));
        }
        if let Some(u) = user {
            push(at(&["serviceConfig", "User"]), NixExpr::Str(u));
        }
        for (child, key) in [
            ("state-directory", "StateDirectory"),
            ("runtime-directory", "RuntimeDirectory"),
        ] {
            if let Some(d) = child_arg_str(node, child) {
                push(at(&["serviceConfig", key]), NixExpr::Str(d));
            }
        }
        for (child, key) in [
            ("supplementary-group", "SupplementaryGroups"),
            ("capability", "AmbientCapabilities"),
        ] {
            let list = strs(child);
            if !list.is_empty() {
                push(at(&["serviceConfig", key]), NixExpr::List(list));
            }
        }
        Ok(LowerOutput::units(units))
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

fn field(name: &str, ty: ValueTy, required: bool, doc: &str) -> Field {
    Field {
        name: name.into(),
        ty,
        required,
        doc: doc.into(),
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

fn schema() -> NodeSchema {
    NodeSchema {
        summary: "Run a program as a systemd service, started at boot and restarted on failure (systemd.services.<name>).".into(),
        args: vec![field("name", ValueTy::Str, true, "The service's name.")],
        props: vec![
            field("exec", ValueTy::Str, true, "The command and its arguments: relative to the package with package=, otherwise an absolute path."),
            field("package", ValueTy::Str, false, "Run the command from this package's store path, e.g. package=\"my-tool\" exec=\"bin/my-tool --flag\"."),
            field("from", ValueTy::Str, false, "Take the package from this flake input (declared in system {}) instead of the host's pkgs."),
        ],
        children: vec![
            child("description", ValueTy::Str, false, "The unit's description."),
            child("after", ValueTy::Str, true, "A unit to start after, and to want, e.g. \"network-online.target\"."),
            child("environment", ValueTy::Node, true, "Environment variables as props, e.g. environment RUST_LOG=\"info\"."),
            child("restart", ValueTy::Str, false, "serviceConfig.Restart. Defaults to \"on-failure\"."),
            child("dynamic-user", ValueTy::Bool, false, "serviceConfig.DynamicUser: a throwaway user made for the service."),
            child("user", ValueTy::Str, false, "serviceConfig.User: run as this existing user instead."),
            child("state-directory", ValueTy::Str, false, "serviceConfig.StateDirectory, under /var/lib."),
            child("runtime-directory", ValueTy::Str, false, "serviceConfig.RuntimeDirectory, under /run."),
            child("supplementary-group", ValueTy::Str, true, "serviceConfig.SupplementaryGroups entry. Repeatable."),
            child("capability", ValueTy::Str, true, "serviceConfig.AmbientCapabilities entry, e.g. \"CAP_NET_BIND_SERVICE\". Repeatable."),
        ],
        open_children: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Scope;

    fn lower(src: &str) -> Result<Vec<Unit>, LowerError> {
        let node = src.parse::<kdl::KdlDocument>().unwrap().nodes()[0].clone();
        let mut diags = Vec::new();
        let mut ctx = LowerCtx::new(Scope { host: "h".into() }, &mut diags, vec![]);
        Service::new().lower(&node, &mut ctx).map(|o| o.units)
    }

    fn render(units: &[Unit]) -> String {
        units
            .iter()
            .map(|u| {
                let path: Vec<String> = u
                    .assignment
                    .path
                    .0
                    .iter()
                    .map(|k| match k {
                        AttrKey::Ident(s) => s.clone(),
                        AttrKey::Quoted(s) => format!("{s:?}"),
                    })
                    .collect();
                let mut w = knixl_ir::Writer::new();
                knixl_ir::emit::emit_expr(&mut w, &u.assignment.value);
                format!("{} = {};\n", path.join("."), w.into_string())
            })
            .collect()
    }

    #[test]
    fn a_packaged_daemon_lowers_to_one_service() {
        let units = lower(
            "service \"proxy\" package=\"trigger-tailnet-proxy\" exec=\"bin/proxy --listen 127.77.0.1:53\" {\n    description \"tailnet proxy\"\n    after \"network-online.target\"\n    environment RUST_LOG=\"info\"\n    dynamic-user #true\n    state-directory \"proxy\"\n    runtime-directory \"proxy\"\n    supplementary-group \"tailscale\"\n    capability \"CAP_NET_ADMIN\"\n    capability \"CAP_NET_BIND_SERVICE\"\n}",
        )
        .expect("lower");
        let s = "systemd.services.\"proxy\"";
        assert_eq!(
            render(&units),
            [
                format!("{s}.description = \"tailnet proxy\";\n"),
                format!("{s}.wantedBy = [\n  \"multi-user.target\"\n];\n"),
                format!("{s}.after = [\n  \"network-online.target\"\n];\n"),
                format!("{s}.wants = [\n  \"network-online.target\"\n];\n"),
                format!("{s}.environment = {{\n  RUST_LOG = \"info\";\n}};\n"),
                format!("{s}.serviceConfig.ExecStart = \"${{pkgs.trigger-tailnet-proxy}}/bin/proxy --listen 127.77.0.1:53\";\n"),
                format!("{s}.serviceConfig.Restart = \"on-failure\";\n"),
                format!("{s}.serviceConfig.DynamicUser = true;\n"),
                format!("{s}.serviceConfig.StateDirectory = \"proxy\";\n"),
                format!("{s}.serviceConfig.RuntimeDirectory = \"proxy\";\n"),
                format!("{s}.serviceConfig.SupplementaryGroups = [\n  \"tailscale\"\n];\n"),
                format!("{s}.serviceConfig.AmbientCapabilities = [\n  \"CAP_NET_ADMIN\"\n  \"CAP_NET_BIND_SERVICE\"\n];\n"),
            ]
            .concat()
        );
    }

    #[test]
    fn an_absolute_exec_needs_no_package() {
        let units =
            lower("service \"tick\" exec=\"/run/current-system/sw/bin/true\" {\n    user \"wes\"\n    restart \"always\"\n}")
                .expect("lower");
        let out = render(&units);
        assert!(
            out.contains("ExecStart = \"/run/current-system/sw/bin/true\""),
            "{out}"
        );
        assert!(out.contains("Restart = \"always\""), "{out}");
        assert!(out.contains("User = \"wes\""), "{out}");
    }

    #[test]
    fn conflicting_or_missing_fields_are_errors() {
        for (src, want) in [
            ("service \"x\" {\n}", "needs exec="),
            ("service \"x\" exec=\"bin/x\"", "not an absolute path"),
            (
                "service \"x\" exec=\"/bin/x\" from=\"u\"",
                "only goes with package=",
            ),
            (
                "service \"x\" package=\"x\" exec=\"bin/x\" from=\"nixpkgs\"",
                "host's own pkgs",
            ),
            (
                "service \"x\" exec=\"/bin/x\" {\n    dynamic-user #true\n    user \"wes\"\n}",
                "cannot both be set",
            ),
            (
                "service \"x\" exec=\"/bin/x\" {\n    environment \"bare\"\n}",
                "NAME=\"value\"",
            ),
        ] {
            match lower(src) {
                Err(e) => assert!(e.to_string().contains(want), "{src}: {e}"),
                Ok(_) => panic!("{src} should be refused"),
            }
        }
    }
}
