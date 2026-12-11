//! `resolved`: systemd-resolved, with dns-delegate files. Built-in because each delegate holds
//! its own list of domains, a nested repetition the declarative grammar cannot express.
use crate::builtin::host::unit_default;
use crate::{
    Child, Field, LowerCtx, LowerError, LowerOutput, Module, ModuleId, NodeSchema, ValueTy,
};
use kdl::KdlNode;
use knixl_ir::{Assignment, AttrKey, AttrPath, NixExpr};
use knixl_kdl::{children_named, first_arg_str};
use std::collections::BTreeMap;

pub struct Resolved {
    schema: NodeSchema,
}

impl Resolved {
    pub fn new() -> Self {
        Self { schema: schema() }
    }
}
impl Default for Resolved {
    fn default() -> Self {
        Self::new()
    }
}

impl Module for Resolved {
    fn id(&self) -> ModuleId {
        ModuleId {
            name: "resolved".into(),
            version: "1.0.0".parse().unwrap(),
        }
    }
    fn node_name(&self) -> &str {
        "resolved"
    }
    fn schema(&self) -> &NodeSchema {
        &self.schema
    }
    fn lower(&self, node: &KdlNode, ctx: &mut LowerCtx) -> Result<LowerOutput, LowerError> {
        let path = |segs: &[AttrKey]| {
            AttrPath(
                [
                    AttrKey::Ident("services".into()),
                    AttrKey::Ident("resolved".into()),
                ]
                .into_iter()
                .chain(segs.iter().cloned())
                .collect(),
            )
        };
        let mut units = vec![unit_default(assign(
            path(&[AttrKey::Ident("enable".into())]),
            NixExpr::Bool(true),
        ))];
        for d in children_named(node, "delegate") {
            let name =
                first_arg_str(d).ok_or_else(|| LowerError::missing("resolved.delegate name"))?;
            let Some(dns) = d.get("dns").and_then(|v| v.as_string()) else {
                ctx.reject(
                    d.span(),
                    format!("resolved: delegate \"{name}\" needs dns=, e.g. dns=\"127.0.0.1\""),
                );
                continue;
            };
            let domains: Vec<NixExpr> = children_named(d, "domain")
                .filter_map(first_arg_str)
                .map(NixExpr::Str)
                .collect();
            if domains.is_empty() {
                ctx.reject(
                    d.span(),
                    format!("resolved: delegate \"{name}\" needs at least one domain, e.g. domain \"~example.internal\""),
                );
                continue;
            }
            let mut body = BTreeMap::new();
            body.insert(AttrKey::Ident("DNS".into()), NixExpr::Str(dns.to_string()));
            body.insert(AttrKey::Ident("Domains".into()), NixExpr::List(domains));
            units.push(unit_default(assign(
                path(&[
                    AttrKey::Ident("dnsDelegates".into()),
                    AttrKey::Quoted(name),
                    AttrKey::Ident("Delegate".into()),
                ]),
                NixExpr::AttrSet(body),
            )));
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

fn schema() -> NodeSchema {
    NodeSchema {
        summary: "systemd-resolved (services.resolved), with dns-delegate files that send some domains to their own DNS server.".into(),
        args: vec![],
        props: vec![],
        children: vec![Child {
            name: "delegate".into(),
            ty: ValueTy::Node,
            required: false,
            repeated: true,
            delegate: false,
            doc: "A dns-delegate (services.resolved.dnsDelegates.<name>, systemd 258 or later): dns= and repeated domain children, e.g. domain \"~example.internal\".".into(),
            args: vec![Field {
                name: "name".into(),
                ty: ValueTy::Str,
                required: true,
                doc: "The delegate's name, used for its file name.".into(),
            }],
            props: vec![Field {
                name: "dns".into(),
                ty: ValueTy::Str,
                required: true,
                doc: "The DNS server (or space-separated servers) for these domains.".into(),
            }],
        }],
        open_children: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Diagnostic, Scope, Unit};

    fn lower(src: &str) -> (Vec<Unit>, Vec<Diagnostic>) {
        let node = src.parse::<kdl::KdlDocument>().unwrap().nodes()[0].clone();
        let mut diags = Vec::new();
        let mut ctx = LowerCtx::new(Scope { host: "h".into() }, &mut diags, vec![]);
        let units = Resolved::new().lower(&node, &mut ctx).expect("lower").units;
        (units, diags)
    }

    fn render(e: &NixExpr) -> String {
        let mut w = knixl_ir::Writer::new();
        knixl_ir::emit::emit_expr(&mut w, e);
        w.into_string()
    }

    #[test]
    fn a_delegate_writes_dns_and_its_domains_in_order() {
        let (units, diags) = lower(
            "resolved {\n    delegate \"tailnet\" dns=\"127.77.0.1\" {\n        domain \"~stern-terrapin.ts.net\"\n        domain \"~test-cloud.trigger.dev\"\n    }\n}",
        );
        assert!(diags.is_empty(), "{diags:?}");
        assert_eq!(units.len(), 2);
        assert!(matches!(units[0].assignment.value, NixExpr::Bool(true)));
        let a = &units[1].assignment;
        assert!(matches!(&a.path.0[3], AttrKey::Quoted(n) if n == "tailnet"));
        assert_eq!(
            render(&a.value),
            "{\n  DNS = \"127.77.0.1\";\n  Domains = [\n    \"~stern-terrapin.ts.net\"\n    \"~test-cloud.trigger.dev\"\n  ];\n}"
        );
    }

    #[test]
    fn presence_alone_enables_resolved() {
        let (units, _) = lower("resolved {\n}");
        assert_eq!(units.len(), 1);
    }

    #[test]
    fn a_delegate_needs_dns_and_a_domain() {
        for src in [
            "resolved {\n    delegate \"x\" {\n        domain \"~a\"\n    }\n}",
            "resolved {\n    delegate \"x\" dns=\"1.1.1.1\"\n}",
        ] {
            let (units, diags) = lower(src);
            assert_eq!(units.len(), 1, "{src}");
            assert_eq!(diags.len(), 1, "{src}: {diags:?}");
        }
    }
}
