//! `ssh-client`: per-host ssh client options, written as `Host` blocks into
//! `programs.ssh.extraConfig`. Built-in because each host block holds its own options, and the
//! text is checked before it is written so a stray newline can't start a new block.
use crate::builtin::host::unit_default;
use crate::{
    Child, Field, LowerCtx, LowerError, LowerOutput, Module, ModuleId, NodeSchema, ValueTy,
};
use kdl::KdlNode;
use knixl_ir::{Assignment, AttrKey, AttrPath, NixExpr};
use knixl_kdl::children_named;

pub struct SshClient {
    schema: NodeSchema,
}

impl SshClient {
    pub fn new() -> Self {
        Self { schema: schema() }
    }
}
impl Default for SshClient {
    fn default() -> Self {
        Self::new()
    }
}

impl Module for SshClient {
    fn id(&self) -> ModuleId {
        ModuleId {
            name: "ssh-client".into(),
            version: "1.0.0".parse().unwrap(),
        }
    }
    fn node_name(&self) -> &str {
        "ssh-client"
    }
    fn schema(&self) -> &NodeSchema {
        &self.schema
    }
    fn lower(&self, node: &KdlNode, ctx: &mut LowerCtx) -> Result<LowerOutput, LowerError> {
        let mut blocks = Vec::new();
        for host in children_named(node, "host") {
            match host_block(host) {
                Ok(b) => blocks.push(b),
                Err(e) => ctx.reject(host.span(), format!("ssh-client: {e}")),
            }
        }
        if blocks.is_empty() {
            return Ok(LowerOutput::new());
        }
        Ok(LowerOutput::units(vec![unit_default(Assignment {
            path: AttrPath(vec![
                AttrKey::Ident("programs".into()),
                AttrKey::Ident("ssh".into()),
                AttrKey::Ident("extraConfig".into()),
            ]),
            value: NixExpr::IndentStr(blocks.join("\n")),
            priority: None,
            condition: None,
            doc: None,
        })]))
    }
}

/// `Host <patterns>` followed by one indented `<Option> <values>` line per child, in source order.
fn host_block(host: &KdlNode) -> Result<String, String> {
    let patterns = words(host)?;
    if patterns.is_empty() {
        return Err("host needs at least one pattern, e.g. host \"github.com\"".into());
    }
    let mut lines = vec![format!("Host {}", patterns.join(" "))];
    for opt in host.children().into_iter().flat_map(|d| d.nodes()) {
        let name = opt.name().value();
        if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return Err(format!("{name:?} is not an ssh option name"));
        }
        let values = words(opt)?;
        if values.is_empty() {
            return Err(format!("{name} needs a value"));
        }
        lines.push(format!("  {name} {}", values.join(" ")));
    }
    if lines.len() == 1 {
        return Err(format!("host {} has no options", patterns.join(" ")));
    }
    Ok(lines.join("\n"))
}

/// A node's positional arguments as ssh_config words. Ints are allowed (e.g. `Port 2222`);
/// anything that would break the line (a newline, a quote) is refused.
fn words(n: &KdlNode) -> Result<Vec<String>, String> {
    n.entries()
        .iter()
        .map(|e| {
            if let Some(key) = e.name() {
                return Err(format!(
                    "{} takes values, not properties ({}=)",
                    n.name().value(),
                    key.value()
                ));
            }
            let v = match (e.value().as_string(), e.value().as_integer()) {
                (Some(s), _) => s.to_string(),
                (_, Some(i)) => i.to_string(),
                _ => {
                    return Err(format!(
                        "{}: values are strings or numbers",
                        n.name().value()
                    ))
                }
            };
            if v.is_empty() || v.chars().any(|c| c.is_control() || c == '"') {
                return Err(format!("{v:?} is not a valid ssh_config value"));
            }
            Ok(v)
        })
        .collect()
}

fn schema() -> NodeSchema {
    NodeSchema {
        summary: "ssh client options for some hosts, as Host blocks in programs.ssh.extraConfig.".into(),
        args: vec![],
        props: vec![],
        children: vec![Child {
            name: "host".into(),
            ty: ValueTy::Node,
            required: false,
            repeated: true,
            delegate: false,
            doc: "A Host block: its args are the host patterns, and each child is an ssh_config option with its values, e.g. host \"github.com\" { KexAlgorithms \"mlkem768x25519-sha256\" }.".into(),
            args: vec![Field {
                name: "pattern".into(),
                ty: ValueTy::Str,
                required: true,
                doc: "A host pattern, e.g. \"github.com\" or \"*.internal\". Repeatable as further args.".into(),
            }],
            props: vec![],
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
        let units = SshClient::new()
            .lower(&node, &mut ctx)
            .expect("lower")
            .units;
        (units, diags)
    }

    #[test]
    fn hosts_become_host_blocks_in_source_order() {
        let (units, diags) = lower(
            "ssh-client {\n    host \"github.com\" \"type40\" {\n        KexAlgorithms \"mlkem768x25519-sha256,sntrup761x25519-sha512\"\n    }\n    host \"*.internal\" {\n        Port 2222\n        User \"wes\"\n    }\n}",
        );
        assert!(diags.is_empty(), "{diags:?}");
        let NixExpr::IndentStr(text) = &units[0].assignment.value else {
            panic!("not an indented string")
        };
        assert_eq!(
            text,
            "Host github.com type40\n  KexAlgorithms mlkem768x25519-sha256,sntrup761x25519-sha512\nHost *.internal\n  Port 2222\n  User wes"
        );
    }

    #[test]
    fn bad_hosts_are_refused() {
        for src in [
            "ssh-client {\n    host {\n        Port 22\n    }\n}",
            "ssh-client {\n    host \"a\"\n}",
            "ssh-client {\n    host \"a\" {\n        Port\n    }\n}",
            "ssh-client {\n    host \"a\" {\n        Port 22 extra=1\n    }\n}",
            "ssh-client {\n    host \"a\\nHost *\" {\n        Port 22\n    }\n}",
            "ssh-client {\n    host \"a\" {\n        \"Bad Name\" 22\n    }\n}",
        ] {
            let (units, diags) = lower(src);
            assert!(units.is_empty(), "{src}");
            assert_eq!(diags.len(), 1, "{src}: {diags:?}");
        }
    }
}
