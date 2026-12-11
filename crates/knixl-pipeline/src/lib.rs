//! Orchestration: KDL source text in, generated + formatted Nix files out.
//!
//! This is the single generation entry point. The CLI's `Ctx::load` and the golden
//! tests both call `generate`, so the pipeline is exercised the same way everywhere.
//! It returns bytes and writes nothing; the caller (or `Plan::compute`) decides what
//! reaches disk.
//!
//! The pipeline runs end to end (parse, dispatch, lower, emit, format). The byte-for-byte
//! golden tests additionally need `nixfmt` on PATH and regenerated `examples/expected/`, so
//! they skip themselves at runtime when no formatter is found; the interpreter and reconcile
//! logic are covered by unit tests regardless.

pub mod flake;
pub mod gather;
pub mod install;
pub mod project;
pub mod strategy;
pub mod updates;

pub use strategy::{commit_mix_test_expr, override_test_expr, select_strategy, SelectError};

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use kdl::{KdlDocument, KdlNode};
use knixl_ir::{
    Assignment, AttrKey, Emit, Formals, ModuleRef, NixExpr, NixModule, Provenance, RawNix, Writer,
};
use knixl_kdl::{parse, ParseError};
use knixl_modules::{Bucket, LowerCtx, LowerError, Lowerer, Registry, Scope};
use knixl_nix::{FormatError, Formatter};
use semver::Version;

/// One KDL input: its repo-relative path (for provenance) and its contents.
pub struct HostSource {
    pub path: PathBuf,
    pub src: String,
}

/// `path:line` for a byte offset into a host's KDL, so a validation error can be found; just the path
/// when there is no offset.
fn locate(host: &HostSource, offset: Option<usize>) -> String {
    match offset {
        Some(offset) => {
            let upto = offset.min(host.src.len());
            let line = host.src[..upto].matches('\n').count() + 1;
            format!("{}:{line}", host.path.display())
        }
        None => host.path.display().to_string(),
    }
}

/// One generated output file, post-format. Not written yet; that is the caller's job.
pub struct GeneratedFile {
    pub path: PathBuf,         // e.g. generated/hosts/web.nix
    pub text: String,          // formatted Nix, the thing that gets hashed
    pub from: PathBuf,         // the KDL input it derived from
    pub modules: Vec<String>,  // modules that contributed (drives the lock entry)
    pub warnings: Vec<String>, // non-fatal lints: unclaimed nodes, value conflicts
    /// sops-nix secret names the host references through `(secret)`, sorted; set on the host's
    /// own file only, for the flake's sops wiring (ADR 0014).
    pub secrets: Vec<String>,
    /// Flake inputs the file's body reads through `inputs."<name>"` (`package from=`, ADR
    /// 0015), sorted. The pipeline checks them against `system {}`, which `generate` can't see.
    pub inputs: Vec<String>,
    /// Whether the body unconditionally sets `nixpkgs.config.allowUnfree = true`, so install's
    /// build checks can allow unfree for this host. Raw nix and predicates are invisible here.
    pub allows_unfree: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum GenerateError {
    #[error(transparent)]
    Parse(#[from] ParseError),
    // An unclaimed node used to have its own variant, which the CLI reported as an internal
    // error. It is defective input, so it is a Validation now (#85).
    #[error("input validation failed:\n{}", .0.join("\n"))]
    Validation(Vec<String>),
    #[error(transparent)]
    Lower(#[from] LowerError),
    #[error(transparent)]
    Format(#[from] FormatError),
}

/// Generate every output file for the given hosts, deterministically. `oracles` is a
/// per-host oracle map (issue #22): when a host has an entry, every option path it emits is
/// validated against that host's NixOS option set; a host absent from the map is skipped
/// (best-effort). `pins` carries the lock's resolved package pins, keyed by host name.
pub fn generate(
    hosts: &[HostSource],
    registry: &Registry,
    formatter: &Formatter,
    tool: &Version,
    oracles: &BTreeMap<String, knixl_oracle::Oracle>,
    pins: &BTreeMap<String, Vec<knixl_lock::model::Pin>>,
    secrets_backend: knixl_modules::SecretsBackend,
) -> Result<Vec<GeneratedFile>, GenerateError> {
    let mut out = Vec::new();
    for host in hosts {
        out.extend(generate_one(
            host,
            registry,
            formatter,
            tool,
            oracles,
            pins,
            secrets_backend,
        )?);
    }
    Ok(out)
}

fn generate_one(
    host: &HostSource,
    registry: &Registry,
    formatter: &Formatter,
    tool: &Version,
    oracles: &BTreeMap<String, knixl_oracle::Oracle>,
    pins: &BTreeMap<String, Vec<knixl_lock::model::Pin>>,
    secrets_backend: knixl_modules::SecretsBackend,
) -> Result<Vec<GeneratedFile>, GenerateError> {
    let doc: KdlDocument = parse(&host.src)?;
    let host_name = first_arg_str(doc.nodes().first().ok_or_else(|| {
        GenerateError::Validation(vec![format!("{}: no top-level node", host.path.display())])
    })?)
    .unwrap_or_else(|| "host".to_string());

    // Dispatch every top-level node to its module and collect the lowered assignments,
    // keyed by output file. Container modules (host) fold their children in via lower(),
    // so the top level is usually a single `host` node.
    let mut files: BTreeMap<String, Vec<Assignment>> = BTreeMap::new();
    let mut raw_files: BTreeMap<String, Vec<RawNix>> = BTreeMap::new();
    // `import` paths as written, in KDL source order; they all land in the host's own file.
    let mut local_imports: Vec<String> = Vec::new();
    // Distinct modules that contributed to each output file, so the lock records honest
    // per-file attribution rather than every module on every file.
    let mut file_modules: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut diags: Vec<knixl_modules::Diagnostic> = Vec::new();

    // Resolved pins for this host, mapped from the lock's `knixl_lock::Pin` into
    // `knixl_modules::ResolvedPin` (knixl-modules must not depend on knixl-lock).
    let resolved_pins: Vec<knixl_modules::ResolvedPin> = pins
        .get(&host_name)
        .map(|ps| {
            ps.iter()
                .map(|p| knixl_modules::ResolvedPin {
                    package: p.package.clone(),
                    version: p.version.clone(),
                    nixpkgs_rev: p.nixpkgs_rev.clone(),
                    strategy: match p.strategy {
                        knixl_lock::model::PinStrategy::CommitMix => {
                            knixl_modules::PinStrategy::CommitMix
                        }
                        knixl_lock::model::PinStrategy::Override => {
                            knixl_modules::PinStrategy::Override
                        }
                    },
                })
                .collect()
        })
        .unwrap_or_default();

    for node in doc.nodes() {
        let name = node.name().value();
        // Validation, not UnknownNode: a typo at the top level is defective input like any
        // other, so it earns the documented exit 5 rather than being reported as an internal
        // error (#85).
        let module = registry.get(name).ok_or_else(|| {
            GenerateError::Validation(vec![format!(
                "{}: no module claims node `{name}`",
                locate(host, Some(node.span().offset()))
            )])
        })?;

        module.schema().validate(node).map_err(|ds| {
            GenerateError::Validation(
                ds.into_iter()
                    .map(|d| {
                        format!(
                            "{}: {}",
                            locate(host, d.span.map(|s| s.offset())),
                            d.message
                        )
                    })
                    .collect(),
            )
        })?;

        let module_name = module.id().name;

        let mut ctx = LowerCtx::new(
            Scope {
                host: host_name.clone(),
            },
            &mut diags,
            resolved_pins.clone(),
        )
        .with_secrets_backend(secrets_backend);
        let mut output = Lowerer::new(registry).lower(module, node, &mut ctx)?;
        // The top-level module claims any unit its delegates did not already attribute.
        output.attribute(&module_name);

        for unit in output.units {
            let key = bucket_key(&unit.bucket, &host_name);
            file_modules
                .entry(key.clone())
                .or_default()
                .insert(unit.module);
            files.entry(key).or_default().push(unit.assignment);
        }
        for r in output.raw {
            let key = bucket_key(&r.bucket, &host_name);
            file_modules
                .entry(key.clone())
                .or_default()
                .insert(r.module);
            raw_files.entry(key).or_default().push(r.raw);
        }
        for i in output.imports {
            file_modules
                .entry(host_name.clone())
                .or_default()
                .insert(i.module);
            local_imports.push(i.path);
        }
    }

    let module_versions = registry.module_versions();

    // Oracle: validate every emitted option path against this host's real NixOS option set.
    // An input defect refuses before anything is emitted (#85). A dropped node is invisible to
    // the lock, which records the emitted Nix rather than the intent of the KDL, so a warning
    // here would leave a host config that looks generated and checked while missing what was
    // written. Reported per source file, since a typo needs locating.
    let input_errors: Vec<String> = diags
        .iter()
        .filter(|d| d.severity == knixl_modules::Severity::Error)
        .map(|d| {
            format!(
                "{}: {}",
                locate(host, d.span.map(|s| s.offset())),
                d.message
            )
        })
        .collect();
    if !input_errors.is_empty() {
        return Err(GenerateError::Validation(input_errors));
    }

    let local_imports: Vec<PathBuf> = local_imports
        .iter()
        .map(|p| {
            import_from_generated(&host.path, p)
                .map_err(|why| format!("{}: import \"{p}\": {why}", host.path.display()))
        })
        .collect::<Result<_, _>>()
        .map_err(|e| GenerateError::Validation(vec![e]))?;

    if let Some(oracle) = oracles.get(&host_name) {
        let mut errors = Vec::new();
        for body in files.values() {
            for a in body {
                // Guest nested config is exempt from oracle validation, see is_guest_config_path.
                if is_guest_config_path(&a.path) {
                    continue;
                }
                if let Err(mismatch) = oracle.check(&a.path, &a.value) {
                    errors.push(format!("{}: {mismatch}", host.path.display()));
                }
            }
        }
        if !errors.is_empty() {
            return Err(GenerateError::Validation(errors));
        }
    }

    let mut secrets = BTreeSet::new();
    if secrets_backend == knixl_modules::SecretsBackend::SopsNix {
        for a in files.values().flatten() {
            // A guest's (secret) resolves against the guest's own config, not the host's.
            if !is_guest_config_path(&a.path) {
                collect_sops_secrets(&a.value, &mut secrets);
            }
        }
    }

    // Every output file: any bucket that produced assignments or raw passthrough.
    let mut keys: BTreeSet<String> = files.keys().cloned().collect();
    keys.extend(raw_files.keys().cloned());
    if !local_imports.is_empty() {
        keys.insert(host_name.clone());
    }

    // Named side-files (anything not the host's own file). The host file imports them.
    let side_files: Vec<String> = keys.iter().filter(|k| *k != &host_name).cloned().collect();

    // Host-level lints (e.g. an unclaimed child node) are not tied to one output file.
    // They ride on the host's own file; if the host emits only side-files, the first
    // generated file carries them instead so they are never dropped.
    // Errors already returned above, so only warnings are left to carry.
    let mut host_lints: Vec<String> = diags
        .iter()
        .filter(|d| d.severity == knixl_modules::Severity::Warning)
        .map(|d| d.message.clone())
        .collect();

    let mut generated = Vec::new();
    for key in &keys {
        let mut body = files.remove(key).unwrap_or_default();
        let raw = raw_files.remove(key).unwrap_or_default();

        // Fold repeated list contributors (e.g. `package` nodes) into one assignment before
        // linting, so list-option merges are not mistaken for value conflicts.
        merge_list_assignments(&mut body);

        // Value-conflict lint is per file; the host-level lints attach to the host's file.
        let mut warnings = detect_conflicts(&body);
        if *key == host_name {
            warnings.append(&mut host_lints);
        }

        // Before hoisting, so a reference never hides inside a binding.
        let inputs = flake_inputs_read(&body);
        let allows_unfree = sets_allow_unfree(&body);

        // let-hoisting: dedupe repeated compound values into top-level bindings.
        let lets = knixl_ir::hoist::hoist(&mut body);
        let imports = if *key == host_name {
            side_files
                .iter()
                .map(|n| NixExpr::Path(PathBuf::from(format!("./{n}.nix"))))
                .chain(local_imports.iter().cloned().map(NixExpr::Path))
                .collect()
        } else {
            Vec::new()
        };

        // Only the modules that actually contributed to this file, resolved to their
        // pinned versions for the header provenance and the lock record.
        let file_module_names: Vec<String> = file_modules
            .get(key)
            .map(|s| s.iter().filter(|n| !n.is_empty()).cloned().collect())
            .unwrap_or_default();
        let module_refs: Vec<ModuleRef> = file_module_names
            .iter()
            .map(|n| ModuleRef {
                name: n.clone(),
                version: module_versions
                    .get(n)
                    .cloned()
                    .unwrap_or_else(|| Version::new(0, 0, 0)),
            })
            .collect();

        let module = NixModule {
            header: with_inputs(module_header(), &inputs),
            imports,
            lets,
            body,
            raw,
            provenance: Provenance {
                tool_version: tool.clone(),
                modules: module_refs,
                sources: vec![host.path.clone()],
            },
        };

        let mut w = Writer::new();
        module.emit(&mut w);
        let text = formatter.format(&w.into_string())?;

        generated.push(GeneratedFile {
            path: PathBuf::from(format!("generated/hosts/{key}.nix")),
            text,
            from: host.path.clone(),
            modules: file_module_names,
            warnings,
            secrets: if *key == host_name {
                secrets.iter().cloned().collect()
            } else {
                Vec::new()
            },
            inputs: inputs.into_iter().collect(),
            allows_unfree,
        });
    }

    // A host that emits only side-files still gets its lints reported.
    if !host_lints.is_empty() {
        if let Some(first) = generated.first_mut() {
            first.warnings.append(&mut host_lints);
        }
    }

    Ok(generated)
}

/// Generate the image-target module files (ADR 0012, 0013). Each target's block children are
/// lowered through the registry like a host's, then emitted into `generated/<dir>/<name>.nix`
/// with `modulesPath` in scope and the kind's base module (installation-cd or lxc-container)
/// imported ahead of the module tree. `nixpkgs.hostPlatform` is set from the target's system so
/// the assembly flake's `eval-config` has a platform. v1 emits a single file per target: a nested
/// side-file bucket is rejected (there is nowhere to import it from the module).
pub fn generate_image_targets(
    targets: &[project::ImageTarget],
    registry: &Registry,
    formatter: &Formatter,
    tool: &Version,
    secrets_backend: knixl_modules::SecretsBackend,
) -> Result<Vec<GeneratedFile>, GenerateError> {
    let mut generated = Vec::new();
    for target in targets {
        let mut diags: Vec<knixl_modules::Diagnostic> = Vec::new();
        let mut body: Vec<Assignment> = vec![Assignment {
            path: knixl_ir::AttrPath(vec![
                knixl_ir::AttrKey::Ident("nixpkgs".into()),
                knixl_ir::AttrKey::Ident("hostPlatform".into()),
            ]),
            value: NixExpr::Str(target.system.clone()),
            priority: None,
            condition: None,
            doc: None,
        }];
        let mut raw: Vec<RawNix> = Vec::new();
        let mut modules: BTreeSet<String> = BTreeSet::new();
        // The emitter brackets a raw binary expression in list position, so the base import
        // stays as written (#81).
        let mut imports = vec![NixExpr::Raw(RawNix {
            src: format!("modulesPath + \"/{}\"", target.kind.base_import()),
            span: None,
        })];

        let mut ctx = LowerCtx::new(
            Scope {
                host: target.name.clone(),
            },
            &mut diags,
            vec![],
        )
        .with_secrets_backend(secrets_backend);
        // The target node's children are modules; `system` is a prop, not a child.
        for out in Lowerer::new(registry).lower_children(&target.node, &["system"], &mut ctx)? {
            for unit in out.units {
                if !matches!(unit.bucket, Bucket::Default) {
                    return Err(GenerateError::Validation(vec![format!(
                        "{} `{}`: a side-file module cannot be part of an image target",
                        target.kind.output_dir(),
                        target.name
                    )]));
                }
                modules.insert(unit.module);
                body.push(unit.assignment);
            }
            for r in out.raw {
                modules.insert(r.module);
                raw.push(r.raw);
            }
            // An image target is declared in knixl.kdl at the project root, and its module is
            // written to generated/<dir>/<name>.nix, two levels down.
            for i in out.imports {
                modules.insert(i.module);
                let parts = project_relative(std::path::Path::new(""), &i.path).map_err(|why| {
                    GenerateError::Validation(vec![format!(
                        "{} `{}`: import \"{}\": {why}",
                        target.kind.output_dir(),
                        target.name,
                        i.path
                    )])
                })?;
                imports.push(NixExpr::Path(PathBuf::from(format!(
                    "../../{}",
                    parts.join("/")
                ))));
            }
        }

        // Same refusal as a host's (#85). This is the `hostname` case from that issue: valid on
        // `host`, claimed by nothing inside an image target, and silently dropped before.
        let input_errors: Vec<String> = diags
            .iter()
            .filter(|d| d.severity == knixl_modules::Severity::Error)
            .map(|d| {
                format!(
                    "knixl.kdl: {} `{}`: {}",
                    target.kind.node_name(),
                    target.name,
                    d.message
                )
            })
            .collect();
        if !input_errors.is_empty() {
            return Err(GenerateError::Validation(input_errors));
        }

        let warnings: Vec<String> = diags
            .iter()
            .filter(|d| d.severity == knixl_modules::Severity::Warning)
            .map(|d| d.message.clone())
            .collect();
        merge_list_assignments(&mut body);
        let inputs = flake_inputs_read(&body);
        let allows_unfree = sets_allow_unfree(&body);
        let lets = knixl_ir::hoist::hoist(&mut body);

        let module_names: Vec<String> = modules.into_iter().filter(|n| !n.is_empty()).collect();
        let module_refs: Vec<ModuleRef> = module_names
            .iter()
            .map(|n| ModuleRef {
                name: n.clone(),
                version: registry
                    .module_versions()
                    .get(n)
                    .cloned()
                    .unwrap_or_else(|| Version::new(0, 0, 0)),
            })
            .collect();

        let module = NixModule {
            header: with_inputs(image_target_header(), &inputs),
            imports,
            lets,
            body,
            raw,
            provenance: Provenance {
                tool_version: tool.clone(),
                modules: module_refs,
                sources: vec![PathBuf::from("knixl.kdl")],
            },
        };

        let mut w = Writer::new();
        module.emit(&mut w);
        let text = formatter.format(&w.into_string())?;

        generated.push(GeneratedFile {
            path: PathBuf::from(format!(
                "generated/{}/{}.nix",
                target.kind.output_dir(),
                target.name
            )),
            text,
            from: PathBuf::from("knixl.kdl"),
            modules: module_names,
            warnings,
            secrets: Vec::new(),
            inputs: inputs.into_iter().collect(),
            allows_unfree,
        });
    }
    Ok(generated)
}

/// An image-target module additionally needs `modulesPath` (to import its base module).
fn image_target_header() -> Formals {
    Formals {
        args: vec![
            "config".into(),
            "lib".into(),
            "pkgs".into(),
            "modulesPath".into(),
        ],
        ellipsis: true,
    }
}

/// Merge same-path list-valued assignments into one (NixOS list-option semantics), so
/// repeated contributors like `package` nodes become a single `environment.systemPackages`
/// rather than a duplicate attribute. Only plain list values are merged: an assignment with
/// a priority or a runtime condition is left alone, and a mix with non-list values is left
/// for the conflict lint. Items concatenate in source order; the merged assignment keeps the
/// position of the first occurrence.
fn merge_list_assignments(body: &mut Vec<Assignment>) {
    use std::collections::BTreeMap;
    // Which paths are mergeable: every occurrence is a bare list (no priority/condition)
    // and there is more than one.
    let mut seen: BTreeMap<String, usize> = BTreeMap::new();
    let mut mergeable: BTreeMap<String, bool> = BTreeMap::new();
    for a in body.iter() {
        let key = exact_path_key(&a.path);
        *seen.entry(key.clone()).or_insert(0) += 1;
        let ok =
            matches!(a.value, NixExpr::List(_)) && a.priority.is_none() && a.condition.is_none();
        let e = mergeable.entry(key).or_insert(true);
        *e = *e && ok;
    }
    let targets: std::collections::BTreeSet<String> = seen
        .iter()
        .filter(|(k, n)| **n >= 2 && mergeable.get(*k).copied().unwrap_or(false))
        .map(|(k, _)| k.clone())
        .collect();
    if targets.is_empty() {
        return;
    }

    // First pass: gather all items per target path, in source order.
    let mut items: BTreeMap<String, Vec<NixExpr>> = BTreeMap::new();
    for a in body.iter() {
        let key = exact_path_key(&a.path);
        if targets.contains(&key) {
            if let NixExpr::List(list) = &a.value {
                items.entry(key).or_default().extend(list.iter().cloned());
            }
        }
    }

    // Second pass: keep the first occurrence of each target (with the merged list), drop
    // the rest; every other assignment passes through unchanged.
    let mut placed: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    let mut out = Vec::with_capacity(body.len());
    for a in body.drain(..) {
        let key = exact_path_key(&a.path);
        if targets.contains(&key) {
            if placed.insert(key.clone()) {
                let merged = items.remove(&key).unwrap_or_default();
                out.push(Assignment {
                    value: NixExpr::List(merged),
                    ..a
                });
            }
            // else: a later duplicate, dropped (its items are already merged in).
        } else {
            out.push(a);
        }
    }
    *body = out;
}

/// Plan-time lint (docs/02): two assignments to the same option path in one file, neither
/// disambiguated by a priority, is a value conflict Nix rejects at eval and the oracle
/// cannot see. Returns one warning per offending path.
fn detect_conflicts(assignments: &[Assignment]) -> Vec<String> {
    let mut groups: BTreeMap<String, Vec<&Assignment>> = BTreeMap::new();
    for a in assignments {
        groups.entry(exact_path_key(&a.path)).or_default().push(a);
    }
    let mut warnings = Vec::new();
    for (path, group) in groups {
        let unprioritised = group.iter().filter(|a| a.priority.is_none()).count();
        if unprioritised >= 2 {
            warnings.push(format!(
                "option `{path}` is assigned {} times without a disambiguating priority",
                group.len()
            ));
        }
    }
    warnings
}

/// A path inside a guest's nested config: `containers.<name>.config.*`. Exempt from oracle
/// validation because the container submodule's interior is not in the flat option set (ADR 0011).
fn is_guest_config_path(path: &knixl_ir::AttrPath) -> bool {
    use knixl_ir::AttrKey;
    matches!(
        path.0.as_slice(),
        [AttrKey::Ident(a), _, AttrKey::Ident(c), ..] if a == "containers" && c == "config"
    )
}

/// Exact path key (quoted segments kept distinct, unlike to_option_key's `<name>`), so a
/// conflict is only flagged for genuinely the same path.
fn exact_path_key(path: &knixl_ir::AttrPath) -> String {
    use knixl_ir::AttrKey;
    path.0
        .iter()
        .map(|k| match k {
            AttrKey::Ident(s) => s.clone(),
            AttrKey::Quoted(s) => format!("{s:?}"),
        })
        .collect::<Vec<_>>()
        .join(".")
}

/// The secret names in `(secret)` references under `expr`. A reference lowers to exactly
/// `config.sops.secrets."<escaped name>".path` (see the template interpreter), so this reads
/// that form back and undoes the escaping.
fn collect_sops_secrets(expr: &NixExpr, out: &mut BTreeSet<String>) {
    match expr {
        NixExpr::Raw(r) => {
            if let Some(name) = r
                .src
                .strip_prefix("config.sops.secrets.\"")
                .and_then(|rest| rest.strip_suffix("\".path"))
            {
                out.insert(
                    name.replace("\\${", "${")
                        .replace("\\\"", "\"")
                        .replace("\\\\", "\\"),
                );
            }
        }
        NixExpr::Select(e, _) => collect_sops_secrets(e, out),
        NixExpr::List(items) => items.iter().for_each(|e| collect_sops_secrets(e, out)),
        NixExpr::Interp(parts) => parts.iter().for_each(|p| {
            if let knixl_ir::InterpPart::Expr(e) = p {
                collect_sops_secrets(e, out)
            }
        }),
        NixExpr::AttrSet(m) => m.values().for_each(|e| collect_sops_secrets(e, out)),
        NixExpr::Apply(f, args) => {
            collect_sops_secrets(f, out);
            args.iter().for_each(|e| collect_sops_secrets(e, out));
        }
        NixExpr::Lambda { body, .. } => collect_sops_secrets(body, out),
        NixExpr::Let { bindings, body } => {
            bindings
                .iter()
                .for_each(|b| collect_sops_secrets(&b.value, out));
            collect_sops_secrets(body, out);
        }
        _ => {}
    }
}

/// Rewrite an `import` path, written relative to the host's KDL file, so it resolves from the
/// host's generated file (`generated/hosts/<h>.nix`). Resolution is lexical so the result is a
/// pure function of the KDL; a path that climbs out of the project root is refused because
/// the flake cannot see it.
fn import_from_generated(source: &std::path::Path, path: &str) -> Result<PathBuf, String> {
    let parts = project_relative(source.parent().unwrap_or(std::path::Path::new("")), path)?;
    Ok(PathBuf::from(format!("../../{}", parts.join("/"))))
}

/// `path`, written relative to `base` (itself relative to the project root), as root-relative
/// segments. Lexical only; refuses a path that leaves the root or names the root itself.
pub(crate) fn project_relative(base: &std::path::Path, path: &str) -> Result<Vec<String>, String> {
    let mut parts: Vec<String> = base
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    for seg in path.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                if parts.pop().is_none() {
                    return Err("the path leaves the project root".into());
                }
            }
            s => parts.push(s.to_string()),
        }
    }
    if parts.is_empty() {
        return Err("the path is the project root itself".into());
    }
    Ok(parts)
}

fn bucket_key(bucket: &Bucket, host_name: &str) -> String {
    match bucket {
        Bucket::Default => host_name.to_string(),
        // docs/03: a named side-file is `<host>-<name>.nix`, e.g. db-backup.nix.
        Bucket::Named(name) => format!("{host_name}-{name}"),
    }
}

/// Every generated module has the same head: `{ config, lib, pkgs, ... }:`.
fn module_header() -> Formals {
    Formals {
        args: vec!["config".into(), "lib".into(), "pkgs".into()],
        ellipsis: true,
    }
}

/// Add `inputs` to a module's formals when its body reads one. Only then, so a host with no
/// `package from=` keeps the header the input-free flake can evaluate (ADR 0015).
fn with_inputs(mut header: Formals, inputs: &BTreeSet<String>) -> Formals {
    if !inputs.is_empty() {
        header.args.insert(1, "inputs".into());
    }
    header
}

/// The flake input names `body` reads as `inputs."<name>"`.
fn sets_allow_unfree(body: &[Assignment]) -> bool {
    const PATH: [&str; 3] = ["nixpkgs", "config", "allowUnfree"];
    body.iter().filter(|a| a.condition.is_none()).any(|a| {
        let keys: Vec<&str> = a
            .path
            .0
            .iter()
            .map(|k| match k {
                AttrKey::Ident(s) | AttrKey::Quoted(s) => s.as_str(),
            })
            .collect();
        PATH.starts_with(&keys) && is_true_at(&a.value, &PATH[keys.len()..])
    })
}

/// Follows `rest` through nested attrsets and checks the value there is literally `true`.
fn is_true_at(expr: &NixExpr, rest: &[&str]) -> bool {
    match (rest.split_first(), expr) {
        (None, NixExpr::Bool(b)) => *b,
        (Some((head, tail)), NixExpr::AttrSet(m)) => m.iter().any(|(k, v)| {
            matches!(k, AttrKey::Ident(s) | AttrKey::Quoted(s) if s == head) && is_true_at(v, tail)
        }),
        _ => false,
    }
}

fn flake_inputs_read(body: &[Assignment]) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for a in body {
        collect_flake_inputs(&a.value, &mut out);
    }
    out
}

fn collect_flake_inputs(expr: &NixExpr, out: &mut BTreeSet<String>) {
    match expr {
        NixExpr::Select(e, path) => {
            if matches!(e.as_ref(), NixExpr::Ref(r) if r == "inputs") {
                if let Some(name) = path
                    .first()
                    .and_then(|s| s.strip_prefix('"'))
                    .and_then(|s| s.strip_suffix('"'))
                {
                    out.insert(
                        name.replace("\\${", "${")
                            .replace("\\\"", "\"")
                            .replace("\\\\", "\\"),
                    );
                }
            }
            collect_flake_inputs(e, out);
        }
        NixExpr::List(items) => items.iter().for_each(|e| collect_flake_inputs(e, out)),
        NixExpr::Interp(parts) => parts.iter().for_each(|p| {
            if let knixl_ir::InterpPart::Expr(e) = p {
                collect_flake_inputs(e, out)
            }
        }),
        NixExpr::AttrSet(m) => m.values().for_each(|e| collect_flake_inputs(e, out)),
        NixExpr::Apply(f, args) => {
            collect_flake_inputs(f, out);
            args.iter().for_each(|e| collect_flake_inputs(e, out));
        }
        NixExpr::Lambda { body, .. } => collect_flake_inputs(body, out),
        NixExpr::Let { bindings, body } => {
            bindings
                .iter()
                .for_each(|b| collect_flake_inputs(&b.value, out));
            collect_flake_inputs(body, out);
        }
        _ => {}
    }
}

/// First positional (unnamed) argument of a node, as a string.
fn first_arg_str(node: &KdlNode) -> Option<String> {
    node.entries()
        .iter()
        .find(|e| e.name().is_none())
        .and_then(|e| e.value().as_string())
        .map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;
    use knixl_ir::{AttrKey, AttrPath, Priority};

    fn assign(path: &[&str], priority: Option<Priority>) -> Assignment {
        Assignment {
            path: AttrPath(path.iter().map(|s| AttrKey::Ident((*s).into())).collect()),
            value: NixExpr::Bool(true),
            priority,
            condition: None,
            doc: None,
        }
    }

    #[test]
    fn conflict_flagged_when_two_unprioritised_assignments_share_a_path() {
        let a = [
            assign(&["services", "x"], None),
            assign(&["services", "x"], None),
        ];
        let w = detect_conflicts(&a);
        assert_eq!(w.len(), 1);
        assert!(w[0].contains("services.x"));
    }

    #[test]
    fn priority_disambiguates_a_shared_path() {
        let a = [
            assign(&["services", "x"], None),
            assign(&["services", "x"], Some(Priority::Force)),
        ];
        assert!(detect_conflicts(&a).is_empty());
    }

    #[test]
    fn distinct_paths_do_not_conflict() {
        let a = [
            assign(&["services", "x"], None),
            assign(&["services", "y"], None),
        ];
        assert!(detect_conflicts(&a).is_empty());
    }

    fn list_assign(path: &[&str], items: &[&str]) -> Assignment {
        Assignment {
            path: AttrPath(path.iter().map(|s| AttrKey::Ident((*s).into())).collect()),
            value: NixExpr::List(
                items
                    .iter()
                    .map(|i| {
                        NixExpr::Select(Box::new(NixExpr::Ref("pkgs".into())), vec![(*i).into()])
                    })
                    .collect(),
            ),
            priority: None,
            condition: None,
            doc: None,
        }
    }

    fn list_items(a: &Assignment) -> Vec<String> {
        match &a.value {
            NixExpr::List(items) => items
                .iter()
                .map(|it| match it {
                    NixExpr::Select(_, p) => p.join("."),
                    _ => "?".into(),
                })
                .collect(),
            _ => vec![],
        }
    }

    #[test]
    fn same_path_list_assignments_merge_in_source_order() {
        let mut body = vec![
            list_assign(&["environment", "systemPackages"], &["ripgrep"]),
            list_assign(&["environment", "systemPackages"], &["htop"]),
        ];
        merge_list_assignments(&mut body);
        assert_eq!(body.len(), 1, "merged into a single assignment");
        assert_eq!(list_items(&body[0]), vec!["ripgrep", "htop"]);
    }

    #[test]
    fn merge_preserves_position_and_other_assignments() {
        let mut body = vec![
            assign(&["services", "x"], None),
            list_assign(&["environment", "systemPackages"], &["a"]),
            assign(&["services", "y"], None),
            list_assign(&["environment", "systemPackages"], &["b"]),
        ];
        merge_list_assignments(&mut body);
        // x, merged-list (at first list position), y
        assert_eq!(body.len(), 3);
        assert_eq!(list_items(&body[1]), vec!["a", "b"]);
    }

    #[test]
    fn non_list_duplicates_are_not_merged() {
        let mut body = vec![
            assign(&["services", "x"], None),
            assign(&["services", "x"], None),
        ];
        merge_list_assignments(&mut body);
        assert_eq!(
            body.len(),
            2,
            "scalar duplicates are left for the conflict lint"
        );
    }

    #[test]
    fn prioritised_list_is_not_merged() {
        use knixl_ir::Priority;
        let mut a = list_assign(&["environment", "systemPackages"], &["a"]);
        a.priority = Some(Priority::Force);
        let mut body = vec![a, list_assign(&["environment", "systemPackages"], &["b"])];
        merge_list_assignments(&mut body);
        assert_eq!(body.len(), 2, "a priority opts out of merging");
    }

    fn attrs(entries: Vec<(&str, NixExpr)>) -> NixExpr {
        NixExpr::AttrSet(
            entries
                .into_iter()
                .map(|(k, v)| (AttrKey::Ident(k.into()), v))
                .collect(),
        )
    }

    #[test]
    fn allow_unfree_is_seen_at_the_full_path_even_under_a_priority() {
        assert!(sets_allow_unfree(&[assign(
            &["nixpkgs", "config", "allowUnfree"],
            None
        )]));
        assert!(sets_allow_unfree(&[assign(
            &["nixpkgs", "config", "allowUnfree"],
            Some(Priority::Default)
        )]));
    }

    #[test]
    fn allow_unfree_is_seen_inside_nested_attrsets() {
        let mut a = assign(&["nixpkgs", "config"], None);
        a.value = attrs(vec![("allowUnfree", NixExpr::Bool(true))]);
        assert!(sets_allow_unfree(&[a]));
        let mut b = assign(&["nixpkgs"], None);
        b.value = attrs(vec![(
            "config",
            attrs(vec![("allowUnfree", NixExpr::Bool(true))]),
        )]);
        assert!(sets_allow_unfree(&[b]));
    }

    #[test]
    fn allow_unfree_ignores_false_conditional_and_unrelated_assignments() {
        let mut off = assign(&["nixpkgs", "config", "allowUnfree"], None);
        off.value = NixExpr::Bool(false);
        let mut conditional = assign(&["nixpkgs", "config", "allowUnfree"], None);
        conditional.condition = Some(NixExpr::Ref("x".into()));
        let unrelated = assign(&["nixpkgs", "config", "allowBroken"], None);
        let too_deep = assign(&["nixpkgs", "config", "allowUnfree", "x"], None);
        assert!(!sets_allow_unfree(&[off, conditional, unrelated, too_deep]));
    }
}
