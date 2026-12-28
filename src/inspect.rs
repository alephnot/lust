use crate::source::{SourceFile, Span};
use crate::typed::{
    CheckedProgram, CheckedTypeParam, MemberReferenceKind, TypedBinding, TypedExpr, TypedExprKind,
    TypedPattern,
};
use serde_json::{Value, json};
use std::collections::HashMap;

#[derive(Clone, Debug)]
pub struct DefinitionInfo {
    pub id: String,
    pub kind: &'static str,
    pub name: String,
    pub owner: Option<String>,
    pub signature: Option<String>,
    pub span: Span,
    /// Exact span of the identifier token when it is known precisely.
    pub name_span: Option<Span>,
    /// Path of the file containing this definition.
    pub file: String,
}

#[derive(Clone, Debug)]
pub struct ReferenceInfo {
    pub kind: &'static str,
    pub name: String,
    pub target: Option<String>,
    pub owner: String,
    pub ty: String,
    pub span: Span,
    /// Path of the file containing this reference.
    pub file: String,
}

pub struct Inspection {
    pub definitions: Vec<DefinitionInfo>,
    pub references: Vec<ReferenceInfo>,
    pub effects: HashMap<String, Vec<&'static str>>,
    pub ownership_hints: Vec<crate::ownership::OwnershipHint>,
}

impl Inspection {
    /// Build a borrowed `id -> index` map for O(1) definition lookups across
    /// LSP navigation, call hierarchy, and patch refactoring loops.
    pub fn def_index(&self) -> HashMap<&str, usize> {
        self.definitions
            .iter()
            .enumerate()
            .map(|(idx, def)| (def.id.as_str(), idx))
            .collect()
    }
}

fn qualified(root: &str, module: &str, name: &str) -> String {
    if module == root {
        name.to_owned()
    } else {
        format!("{}/{}", module, name)
    }
}

/// Compiler-injected prelude types have synthetic spans. They are part of
/// the type environment, not user-source definitions, so the inspection and
/// rename graph treats them like primitives rather than rewriteable items.
fn is_prelude_type(name: &str) -> bool {
    crate::check::PRELUDE_TYPE_NAMES.contains(&name)
}

pub fn inspect_program(program: &CheckedProgram) -> Inspection {
    let (ownership_hints, _) = crate::ownership::analyze_ownership(program);
    let mut inspection = Inspection {
        definitions: Vec::new(),
        references: Vec::new(),
        effects: HashMap::new(),
        ownership_hints,
    };
    let root = &program.root_module;
    let fn_effects = crate::effects::infer_program_effects(program);
    for (key, bits) in fn_effects {
        inspection.effects.insert(
            format!("function/{}", key),
            crate::effects::effect_labels(bits),
        );
        if key.starts_with("test/") {
            inspection
                .effects
                .insert(key, crate::effects::effect_labels(bits));
        }
    }
    let module_paths: HashMap<&str, &str> = program
        .modules
        .iter()
        .map(|module| (module.name.as_str(), module.path.as_str()))
        .collect();
    let file_of =
        |module: &str| -> String { module_paths.get(module).copied().unwrap_or("").to_owned() };
    for struct_def in &program.structs {
        let struct_id = format!(
            "struct/{}",
            qualified(root, &struct_def.module, &struct_def.name)
        );
        inspection.definitions.push(DefinitionInfo {
            id: struct_id.clone(),
            kind: "struct",
            name: struct_def.name.clone(),
            owner: None,
            signature: Some(format!(
                "{}({})",
                type_params_text(&struct_def.type_params),
                struct_def
                    .fields
                    .iter()
                    .map(|field| format!("({} {})", field.name, field.ty))
                    .collect::<Vec<_>>()
                    .join(" ")
            )),
            span: struct_def.span,
            name_span: Some(struct_def.name_span),
            file: file_of(&struct_def.module),
        });
        for field in &struct_def.fields {
            inspection.definitions.push(DefinitionInfo {
                id: format!("{}/field/{}", struct_id, field.name),
                kind: "field",
                name: field.name.clone(),
                owner: Some(struct_id.clone()),
                signature: Some(field.ty.to_string()),
                span: field.span,
                name_span: Some(field.name_span),
                file: file_of(&struct_def.module),
            });
        }
    }
    for enum_def in &program.enums {
        if is_prelude_type(&enum_def.name) {
            continue;
        }
        let enum_id = format!("enum/{}", qualified(root, &enum_def.module, &enum_def.name));
        inspection.definitions.push(DefinitionInfo {
            id: enum_id.clone(),
            kind: "enum",
            name: enum_def.name.clone(),
            owner: None,
            signature: Some(format!(
                "{}{}",
                type_params_text(&enum_def.type_params),
                enum_def
                    .variants
                    .iter()
                    .map(|variant| variant.name.clone())
                    .collect::<Vec<_>>()
                    .join(" | ")
            )),
            span: enum_def.span,
            name_span: Some(enum_def.name_span),
            file: file_of(&enum_def.module),
        });
        for variant in &enum_def.variants {
            inspection.definitions.push(DefinitionInfo {
                id: format!("{}/variant/{}", enum_id, variant.name),
                kind: "enum-variant",
                name: variant.name.clone(),
                owner: Some(enum_id.clone()),
                signature: Some(
                    variant
                        .fields
                        .iter()
                        .map(|field| field.ty.to_string())
                        .collect::<Vec<_>>()
                        .join(" "),
                ),
                span: variant.span,
                name_span: Some(variant.name_span),
                file: file_of(&enum_def.module),
            });
            for field in &variant.fields {
                if let Some(field_name) = &field.name {
                    inspection.definitions.push(DefinitionInfo {
                        id: format!("{}/variant/{}/field/{}", enum_id, variant.name, field_name),
                        kind: "variant-field",
                        name: field_name.clone(),
                        owner: Some(format!("{}/variant/{}", enum_id, variant.name)),
                        signature: Some(field.ty.to_string()),
                        span: field.span,
                        name_span: field.name_span,
                        file: file_of(&enum_def.module),
                    });
                }
            }
        }
    }
    for alias_def in &program.type_aliases {
        let params_text = if alias_def.type_params.is_empty() {
            String::new()
        } else {
            format!("({}) ", alias_def.type_params.join(" "))
        };
        inspection.definitions.push(DefinitionInfo {
            id: format!(
                "type-alias/{}",
                qualified(root, &alias_def.module, &alias_def.name)
            ),
            kind: "type-alias",
            name: alias_def.name.clone(),
            owner: None,
            signature: Some(format!("{}{}", params_text, alias_def.target)),
            span: alias_def.span,
            name_span: Some(alias_def.name_span),
            file: file_of(&alias_def.module),
        });
    }
    for macro_def in &program.macro_defs {
        let mod_name = if macro_def.module.is_empty() {
            root.as_str()
        } else {
            macro_def.module.as_str()
        };
        inspection.definitions.push(DefinitionInfo {
            id: format!("macro/{}", qualified(root, mod_name, &macro_def.name)),
            kind: "macro",
            name: macro_def.name.clone(),
            owner: None,
            signature: Some(macro_def.form.to_owned()),
            span: macro_def.span,
            name_span: Some(macro_def.name_span),
            file: file_of(mod_name),
        });
    }
    let mut overload_base_map: HashMap<String, String> = HashMap::new();
    let mut overload_signatures: HashMap<String, Vec<String>> = HashMap::new();
    let mut emitted_overload_defs: std::collections::HashSet<String> =
        std::collections::HashSet::new();
    for function in &program.functions {
        if let Some((base_name, _)) = &function.overload_group {
            let clause_key = qualified(root, &function.module, &function.name);
            let base_key = qualified(root, &function.module, base_name);
            overload_base_map.insert(clause_key, base_key.clone());
            if function.overload_wrapper {
                continue;
            }
            let joined_params = function
                .params
                .iter()
                .map(|param| format!("({} {})", param.name, param.ty))
                .collect::<Vec<_>>()
                .join(" ");
            let params_text = if joined_params.is_empty() {
                "()".to_owned()
            } else {
                format!("({})", joined_params)
            };
            overload_signatures
                .entry(base_key)
                .or_default()
                .push(format!("{} {}", params_text, function.return_type));
        }
    }
    for function in &program.functions {
        if function.overload_wrapper {
            continue;
        }
        let (function_id, def_name, signature) = if function.is_test {
            let test_id = format!("test/{}", qualified(root, &function.module, &function.name));
            (test_id, function.name.clone(), "() unit".to_owned())
        } else if let Some((base_name, _)) = &function.overload_group {
            let base_key = qualified(root, &function.module, base_name);
            let base_id = format!("function/{}", base_key);
            let sig = overload_signatures
                .get(&base_key)
                .map(|parts| parts.join(" | "))
                .unwrap_or_default();
            (base_id, base_name.clone(), sig)
        } else {
            let function_id = format!(
                "function/{}",
                qualified(root, &function.module, &function.name)
            );
            let joined_params = function
                .params
                .iter()
                .map(|param| format!("({} {})", param.name, param.ty))
                .collect::<Vec<_>>()
                .join(" ");
            let params_text = if joined_params.is_empty() {
                "()".to_owned()
            } else {
                format!("({})", joined_params)
            };
            let signature = format!(
                "{}{} {}",
                type_params_text(&function.type_params),
                params_text,
                function.return_type
            );
            (function_id, function.name.clone(), signature)
        };
        if function.overload_group.is_none() || emitted_overload_defs.insert(function_id.clone()) {
            inspection.definitions.push(DefinitionInfo {
                id: function_id.clone(),
                kind: if function.is_test { "test" } else { "function" },
                name: def_name,
                owner: None,
                signature: Some(signature),
                span: function.span,
                name_span: Some(function.name_span),
                file: file_of(&function.module),
            });
        }
        let mut scopes = ScopeStack::default();
        scopes.push();
        for param in &function.params {
            let id = match &function.overload_group {
                Some((_, arity)) => format!("{}/arity/{}/param/{}", function_id, arity, param.name),
                None => format!("{}/param/{}", function_id, param.name),
            };
            inspection.definitions.push(DefinitionInfo {
                id: id.clone(),
                kind: "parameter",
                name: param.name.clone(),
                owner: Some(function_id.clone()),
                signature: Some(param.ty.to_string()),
                span: param.span,
                name_span: Some(param.name_span),
                file: file_of(&function.module),
            });
            scopes.insert(param.name.clone(), id);
        }
        inspect_expr(
            &function.body,
            &function_id,
            &file_of(&function.module),
            &mut scopes,
            &mut inspection,
        );
        scopes.pop();
    }

    for const_def in &program.consts {
        let const_id = format!(
            "const/{}",
            qualified(root, &const_def.module, &const_def.name)
        );
        inspection.definitions.push(DefinitionInfo {
            id: const_id.clone(),
            kind: "const",
            name: const_def.name.clone(),
            owner: None,
            signature: Some(const_def.ty.to_string()),
            span: const_def.span,
            name_span: Some(const_def.name_span),
            file: file_of(&const_def.module),
        });
        let mut const_scopes = ScopeStack::default();
        inspect_expr(
            &const_def.value,
            &const_id,
            &file_of(&const_def.module),
            &mut const_scopes,
            &mut inspection,
        );
    }

    for trait_def in &program.traits {
        let trait_id = format!(
            "trait/{}",
            qualified(root, &trait_def.module, &trait_def.name)
        );
        inspection.definitions.push(DefinitionInfo {
            id: trait_id.clone(),
            kind: "trait",
            name: trait_def.name.clone(),
            owner: None,
            signature: Some(
                trait_def
                    .methods
                    .iter()
                    .map(|method| {
                        format!(
                            "({} ({}) {})",
                            method.name,
                            method
                                .params
                                .iter()
                                .map(|param| format!("({} {})", param.name, param.ty))
                                .collect::<Vec<_>>()
                                .join(" "),
                            method.return_type
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(" "),
            ),
            span: trait_def.span,
            name_span: Some(trait_def.name_span),
            file: file_of(&trait_def.module),
        });
        for assoc in &trait_def.assoc_types {
            let file = file_of(&trait_def.module);
            inspection.definitions.push(DefinitionInfo {
                id: format!("{}/type/{}", trait_id, assoc.name),
                kind: "trait-assoc-type",
                name: assoc.name.clone(),
                owner: Some(trait_id.clone()),
                signature: None,
                span: assoc.span,
                name_span: Some(assoc.name_span),
                file,
            });
        }
        for method in &trait_def.methods {
            let method_id = format!("{}/method/{}", trait_id, method.name);
            let file = file_of(&trait_def.module);
            inspection.definitions.push(DefinitionInfo {
                id: method_id.clone(),
                kind: "trait-method",
                name: method.name.clone(),
                owner: Some(trait_id.clone()),
                signature: Some(method.return_type.to_string()),
                span: method.span,
                name_span: Some(method.name_span),
                file: file.clone(),
            });
            if let Some(body) = &method.default_body {
                let mut scopes = ScopeStack::default();
                scopes.push();
                for param in &method.params {
                    let param_id = format!("{}/param/{}", method_id, param.name);
                    inspection.definitions.push(DefinitionInfo {
                        id: param_id.clone(),
                        kind: "parameter",
                        name: param.name.clone(),
                        owner: Some(method_id.clone()),
                        signature: Some(param.ty.to_string()),
                        span: param.span,
                        name_span: Some(param.name_span),
                        file: file.clone(),
                    });
                    scopes.insert(param.name.clone(), param_id);
                }
                inspect_expr(body, &method_id, &file, &mut scopes, &mut inspection);
            }
        }
    }

    for impl_def in &program.impls {
        let impl_id = if impl_def.trait_name.is_empty() {
            format!("impl/{}", impl_def.type_name)
        } else {
            format!("impl/{}/{}", impl_def.trait_name, impl_def.type_name)
        };
        for assoc in &impl_def.assoc_types {
            inspection.references.push(ReferenceInfo {
                kind: "impl-assoc-type",
                name: assoc.name.clone(),
                target: Some(format!("trait/{}/type/{}", impl_def.trait_name, assoc.name)),
                owner: impl_id.clone(),
                ty: assoc.ty.to_string(),
                span: assoc.name_span,
                file: file_of(&impl_def.module),
            });
        }
        for method in &impl_def.methods {
            let method_id = format!("{}/{}", impl_id, method.name);
            inspection.definitions.push(DefinitionInfo {
                id: method_id.clone(),
                kind: "impl-method",
                name: method.name.clone(),
                owner: None,
                signature: Some(method.return_type.to_string()),
                span: method.span,
                name_span: Some(method.name_span),
                file: file_of(&impl_def.module),
            });
            // An impl method is a reference to the trait method it
            // implements: renaming the trait method must rewrite every impl.
            inspection.references.push(ReferenceInfo {
                kind: "impl-method",
                name: method.name.clone(),
                target: Some(format!(
                    "trait/{}/method/{}",
                    impl_def.trait_name, method.name
                )),
                owner: method_id.clone(),
                ty: String::new(),
                span: method.name_span,
                file: file_of(&impl_def.module),
            });
            let mut scopes = ScopeStack::default();
            scopes.push();
            for param in &method.params {
                let id = format!("{}/param/{}", method_id, param.name);
                inspection.definitions.push(DefinitionInfo {
                    id: id.clone(),
                    kind: "parameter",
                    name: param.name.clone(),
                    owner: Some(method_id.clone()),
                    signature: Some(param.ty.to_string()),
                    span: param.span,
                    name_span: Some(param.name_span),
                    file: file_of(&impl_def.module),
                });
                scopes.insert(param.name.clone(), id);
            }
            inspect_expr(
                &method.body,
                &method_id,
                &file_of(&impl_def.module),
                &mut scopes,
                &mut inspection,
            );
            scopes.pop();
        }
    }

    // Type-level references. The checker records raw name occurrences with
    // exact token spans; classification against the struct/enum registries
    // happens here, and owners are derived by span containment because type
    // syntax also appears inside type definitions themselves.
    let mut top_level_by_module: HashMap<&str, Vec<(String, Span)>> = HashMap::new();
    for struct_def in &program.structs {
        if !is_prelude_type(&struct_def.name) {
            top_level_by_module
                .entry(struct_def.module.as_str())
                .or_default()
                .push((
                    format!(
                        "struct/{}",
                        qualified(root, &struct_def.module, &struct_def.name)
                    ),
                    struct_def.span,
                ));
        }
    }
    for enum_def in &program.enums {
        if !is_prelude_type(&enum_def.name) {
            top_level_by_module
                .entry(enum_def.module.as_str())
                .or_default()
                .push((
                    format!("enum/{}", qualified(root, &enum_def.module, &enum_def.name)),
                    enum_def.span,
                ));
        }
    }
    for alias_def in &program.type_aliases {
        top_level_by_module
            .entry(alias_def.module.as_str())
            .or_default()
            .push((
                format!(
                    "type-alias/{}",
                    qualified(root, &alias_def.module, &alias_def.name)
                ),
                alias_def.span,
            ));
    }
    for macro_def in &program.macro_defs {
        let mod_name = if macro_def.module.is_empty() {
            root.as_str()
        } else {
            macro_def.module.as_str()
        };
        top_level_by_module.entry(mod_name).or_default().push((
            format!("macro/{}", qualified(root, mod_name, &macro_def.name)),
            macro_def.span,
        ));
    }
    for function in &program.functions {
        top_level_by_module
            .entry(function.module.as_str())
            .or_default()
            .push((
                format!(
                    "function/{}",
                    qualified(root, &function.module, &function.name)
                ),
                function.span,
            ));
    }
    for trait_def in &program.traits {
        top_level_by_module
            .entry(trait_def.module.as_str())
            .or_default()
            .push((
                format!(
                    "trait/{}",
                    qualified(root, &trait_def.module, &trait_def.name)
                ),
                trait_def.span,
            ));
    }
    for impl_def in &program.impls {
        let id = if impl_def.trait_name.is_empty() {
            format!("impl/{}", impl_def.type_name)
        } else {
            format!("impl/{}/for/{}", impl_def.trait_name, impl_def.type_name)
        };
        top_level_by_module
            .entry(impl_def.module.as_str())
            .or_default()
            .push((id, impl_def.span));
    }
    let owner_of = |module: &str, span: Span| {
        top_level_by_module
            .get(module)
            .and_then(|defs| {
                defs.iter().find(|(_, definition_span)| {
                    definition_span.start <= span.start && span.end <= definition_span.end
                })
            })
            .map(|(id, _)| id.clone())
            .unwrap_or_else(|| "<toplevel>".to_owned())
    };
    let struct_names: std::collections::HashSet<String> = program
        .structs
        .iter()
        .map(|struct_def| qualified(root, &struct_def.module, &struct_def.name))
        .collect();
    let enum_names: std::collections::HashSet<String> = program
        .enums
        .iter()
        .filter(|enum_def| !is_prelude_type(&enum_def.name))
        .map(|enum_def| qualified(root, &enum_def.module, &enum_def.name))
        .collect();
    let type_alias_names: std::collections::HashSet<String> = program
        .type_aliases
        .iter()
        .map(|alias_def| qualified(root, &alias_def.module, &alias_def.name))
        .collect();
    let trait_assoc_names: HashMap<String, Vec<String>> = program
        .traits
        .iter()
        .map(|t| {
            (
                qualified(root, &t.module, &t.name),
                t.assoc_types.iter().map(|a| a.name.clone()).collect(),
            )
        })
        .collect();
    let resolve_assoc_proj_trait = |assoc_name: &str,
                                    proj: &crate::types::AssocProjHint,
                                    owner: &str,
                                    module: &str,
                                    span: Span|
     -> Option<String> {
        if let Some(trait_name) = &proj.trait_name {
            if trait_assoc_names
                .get(trait_name)
                .is_some_and(|names| names.iter().any(|n| n == assoc_name))
            {
                return Some(trait_name.clone());
            }
            let simple = trait_name.rsplit('/').next().unwrap_or(trait_name);
            let matches: Vec<&String> = trait_assoc_names
                .iter()
                .filter(|(tk, names)| {
                    tk.rsplit('/').next() == Some(simple) && names.iter().any(|n| n == assoc_name)
                })
                .map(|(tk, _)| tk)
                .collect();
            if matches.len() == 1 {
                return Some(matches[0].clone());
            }
            return None;
        }
        if proj.base_name.as_deref() == Some("Self") {
            if let Some(trait_def) = program.traits.iter().find(|t| {
                t.module == module
                    && t.span.start <= span.start
                    && span.end <= t.span.end
                    && t.assoc_types.iter().any(|a| a.name == assoc_name)
            }) {
                return Some(qualified(root, &trait_def.module, &trait_def.name));
            }
            if let Some(impl_def) = program.impls.iter().find(|i| {
                i.module == module && i.span.start <= span.start && span.end <= i.span.end
            }) && trait_assoc_names
                .get(&impl_def.trait_name)
                .is_some_and(|names| names.iter().any(|n| n == assoc_name))
            {
                return Some(impl_def.trait_name.clone());
            }
            return None;
        }
        if let Some(base_name) = &proj.base_name {
            let simple_base = base_name.rsplit('/').next().unwrap_or(base_name);
            if let Some(fn_key) = owner.strip_prefix("function/")
                && let Some(function) = program
                    .functions
                    .iter()
                    .find(|f| qualified(root, &f.module, &f.name) == fn_key)
                && let Some(tp) = function
                    .type_params
                    .iter()
                    .find(|tp| tp.name == simple_base || tp.name == *base_name)
            {
                let cands: Vec<String> = tp
                    .bounds
                    .iter()
                    .filter_map(|bound| {
                        if trait_assoc_names
                            .get(&bound.name)
                            .is_some_and(|names| names.iter().any(|n| n == assoc_name))
                        {
                            return Some(bound.name.clone());
                        }
                        let b_simple = bound.name.rsplit('/').next().unwrap_or(&bound.name);
                        trait_assoc_names
                            .iter()
                            .find(|(tk, names)| {
                                tk.rsplit('/').next() == Some(b_simple)
                                    && names.iter().any(|n| n == assoc_name)
                            })
                            .map(|(tk, _)| tk.clone())
                    })
                    .collect();
                if cands.len() == 1 {
                    return Some(cands[0].clone());
                }
            }
            let cands: Vec<String> = program
                .impls
                .iter()
                .filter(|i| {
                    (i.type_name == *base_name
                        || i.type_name.rsplit('/').next() == Some(simple_base))
                        && i.assoc_types.iter().any(|a| a.name == assoc_name)
                })
                .map(|i| i.trait_name.clone())
                .collect();
            if cands.len() == 1 {
                return Some(cands[0].clone());
            }
        }
        None
    };
    for reference in &program.type_references {
        let owner = owner_of(&reference.module, reference.span);
        if let Some(proj) = &reference.assoc_proj {
            let Some(trait_key) = resolve_assoc_proj_trait(
                &reference.name,
                proj,
                &owner,
                &reference.module,
                reference.span,
            ) else {
                continue;
            };
            inspection.references.push(ReferenceInfo {
                kind: "assoc-type-projection",
                name: reference.name.clone(),
                target: Some(format!("trait/{}/type/{}", trait_key, reference.name)),
                owner,
                ty: reference.name.clone(),
                span: reference.span,
                file: file_of(&reference.module),
            });
            continue;
        }
        let target = if struct_names.contains(&reference.name) {
            format!("struct/{}", reference.name)
        } else if enum_names.contains(&reference.name) {
            format!("enum/{}", reference.name)
        } else if type_alias_names.contains(&reference.name) {
            format!("type-alias/{}", reference.name)
        } else {
            // A type parameter occurrence, compiler prelude type, or a name
            // that failed validation; none is a renameable graph target.
            continue;
        };
        inspection.references.push(ReferenceInfo {
            kind: "type",
            name: reference.name.clone(),
            target: Some(target),
            owner,
            ty: reference.name.clone(),
            span: reference.span,
            file: file_of(&reference.module),
        });
    }
    for macro_ref in &program.macro_references {
        let ref_mod = if macro_ref.module.is_empty() {
            root.as_str()
        } else {
            macro_ref.module.as_str()
        };
        let target_mod = if macro_ref.target_module.is_empty() {
            root.as_str()
        } else {
            macro_ref.target_module.as_str()
        };
        let target = format!(
            "macro/{}",
            qualified(root, target_mod, &macro_ref.target_name)
        );
        inspection.references.push(ReferenceInfo {
            kind: "macro",
            name: macro_ref.target_name.clone(),
            target: Some(target),
            owner: owner_of(ref_mod, macro_ref.span),
            ty: "macro".to_owned(),
            span: macro_ref.span,
            file: file_of(ref_mod),
        });
    }
    for lt_def in &program.lifetime_defs {
        let id = format!(
            "{}/lifetime/{}",
            lt_def.owner_id,
            lt_def.name.trim_start_matches('\'')
        );
        inspection.definitions.push(DefinitionInfo {
            id,
            kind: "lifetime",
            name: lt_def.name.clone(),
            owner: Some(lt_def.owner_id.clone()),
            signature: None,
            span: lt_def.decl_span,
            name_span: Some(lt_def.decl_span),
            file: file_of(&lt_def.module),
        });
    }
    for lt_ref in &program.lifetime_references {
        let target = format!(
            "{}/lifetime/{}",
            lt_ref.owner_id,
            lt_ref.name.trim_start_matches('\'')
        );
        inspection.references.push(ReferenceInfo {
            kind: "lifetime",
            name: lt_ref.name.clone(),
            target: Some(target),
            owner: lt_ref.owner_id.clone(),
            ty: lt_ref.name.clone(),
            span: lt_ref.span,
            file: file_of(&lt_ref.module),
        });
    }
    for reference in &program.member_references {
        if is_prelude_type(&reference.owner_type) {
            continue;
        }
        let (kind, target) = match reference.kind {
            MemberReferenceKind::Field => {
                if let Some((enum_name, variant_name)) = reference.owner_type.split_once("::") {
                    (
                        "variant-field",
                        format!(
                            "enum/{}/variant/{}/field/{}",
                            enum_name, variant_name, reference.name
                        ),
                    )
                } else {
                    (
                        "field",
                        format!("struct/{}/field/{}", reference.owner_type, reference.name),
                    )
                }
            }
            MemberReferenceKind::Variant => (
                "variant",
                format!("enum/{}/variant/{}", reference.owner_type, reference.name),
            ),
        };
        inspection.references.push(ReferenceInfo {
            kind,
            name: reference.name.clone(),
            target: Some(target),
            owner: owner_of(&reference.module, reference.span),
            ty: reference.owner_type.clone(),
            span: reference.span,
            file: file_of(&reference.module),
        });
    }
    // Normalize multi-arity clause keys back to their base function id/name so
    // graph rename rewrites the base definition and every arity call site.
    for reference in &mut inspection.references {
        if matches!(reference.kind, "call" | "fn-value")
            && let Some(target) = &reference.target
            && let Some(clause_key) = target.strip_prefix("function/")
            && let Some(base_key) = overload_base_map.get(clause_key)
        {
            reference.target = Some(format!("function/{}", base_key));
            reference.name = base_key.clone();
        }
    }
    // Macro expansion duplicates annotations and expressions at identical
    // spans; exact duplicate references carry no additional information.
    inspection.references.sort_by_key(|reference| {
        (
            reference.file.clone(),
            reference.span.start,
            reference.span.end,
            reference.target.clone(),
        )
    });
    inspection.references.dedup_by(|a, b| {
        a.file == b.file
            && a.span == b.span
            && a.target == b.target
            && a.kind == b.kind
            && a.owner == b.owner
    });
    inspection
}

fn type_params_text(type_params: &[CheckedTypeParam]) -> String {
    if type_params.is_empty() {
        String::new()
    } else {
        format!(
            "({}) ",
            type_params
                .iter()
                .map(|param| param.name.clone())
                .collect::<Vec<_>>()
                .join(" ")
        )
    }
}

#[derive(Default)]
struct ScopeStack {
    scopes: Vec<HashMap<String, String>>,
}

impl ScopeStack {
    fn push(&mut self) {
        self.scopes.push(HashMap::new());
    }

    fn pop(&mut self) {
        self.scopes.pop();
    }

    fn insert(&mut self, name: String, id: String) {
        if self.scopes.is_empty() {
            self.push();
        }
        self.scopes
            .last_mut()
            .expect("scope exists")
            .insert(name, id);
    }

    fn resolve(&self, name: &str) -> Option<String> {
        self.scopes
            .iter()
            .rev()
            .find_map(|scope| scope.get(name).cloned())
    }
}

fn inspect_expr(
    expression: &TypedExpr,
    owner: &str,
    file: &str,
    scopes: &mut ScopeStack,
    inspection: &mut Inspection,
) {
    match &expression.kind {
        TypedExprKind::Variable(name) => inspection.references.push(ReferenceInfo {
            kind: "read",
            name: name.clone(),
            target: scopes.resolve(name),
            owner: owner.to_owned(),
            ty: expression.ty.to_string(),
            span: expression.span,
            file: file.to_owned(),
        }),
        TypedExprKind::Yield(inner)
        | TypedExprKind::GenNext(inner)
        | TypedExprKind::Await(inner)
        | TypedExprKind::SpawnLocal(inner)
        | TypedExprKind::BlockOn(inner) => {
            inspect_expr(inner, owner, file, scopes, inspection);
        }
        TypedExprKind::ThreadScope(thunks) => {
            for thunk in thunks {
                inspect_expr(thunk, owner, file, scopes, inspection);
            }
        }
        TypedExprKind::AsyncSelect { first, second } => {
            inspect_expr(first, owner, file, scopes, inspection);
            inspect_expr(second, owner, file, scopes, inspection);
        }
        TypedExprKind::AsyncTimeout { future, timeout_ms } => {
            inspect_expr(future, owner, file, scopes, inspection);
            inspect_expr(timeout_ms, owner, file, scopes, inspection);
        }
        TypedExprKind::Math { args, .. } => {
            for arg in args {
                inspect_expr(arg, owner, file, scopes, inspection);
            }
        }
        TypedExprKind::CollOp { op, args, .. } => {
            if op.mutates_first_arg() && !args.is_empty() {
                inspect_assignment_target(&args[0], owner, file, scopes, inspection);
                for arg in &args[1..] {
                    inspect_expr(arg, owner, file, scopes, inspection);
                }
            } else {
                for arg in args {
                    inspect_expr(arg, owner, file, scopes, inspection);
                }
            }
        }
        TypedExprKind::IncludeStr(_)
        | TypedExprKind::IncludeBytes(_)
        | TypedExprKind::SizeOf(_)
        | TypedExprKind::AlignOf(_) => {}
        TypedExprKind::ArrayLiteral { elements, .. } => {
            for elem in elements {
                inspect_expr(elem, owner, file, scopes, inspection);
            }
        }
        TypedExprKind::ArrayRepeat { value, .. } => {
            inspect_expr(value, owner, file, scopes, inspection);
        }
        TypedExprKind::ArrayLen(arr)
        | TypedExprKind::ArrayToVec(arr)
        | TypedExprKind::ToLeBytes(arr) => {
            inspect_expr(arr, owner, file, scopes, inspection);
        }
        TypedExprKind::ArrayGet { array, index } => {
            inspect_expr(array, owner, file, scopes, inspection);
            inspect_expr(index, owner, file, scopes, inspection);
        }
        TypedExprKind::ArraySet {
            array,
            index,
            value,
        } => {
            inspect_expr(array, owner, file, scopes, inspection);
            inspect_expr(index, owner, file, scopes, inspection);
            inspect_expr(value, owner, file, scopes, inspection);
        }
        TypedExprKind::WithRestarts {
            max_retries,
            action,
            handler,
        } => {
            inspect_expr(max_retries, owner, file, scopes, inspection);
            inspect_expr(action, owner, file, scopes, inspection);
            inspect_expr(handler, owner, file, scopes, inspection);
        }
        TypedExprKind::OrRecover { result, handler } => {
            inspect_expr(result, owner, file, scopes, inspection);
            inspect_expr(handler, owner, file, scopes, inspection);
        }
        TypedExprKind::CondErr { kind, message } => {
            inspect_expr(kind, owner, file, scopes, inspection);
            inspect_expr(message, owner, file, scopes, inspection);
        }
        TypedExprKind::NumericTower { args, .. }
        | TypedExprKind::SExprOp { args, .. }
        | TypedExprKind::Persistent { args, .. }
        | TypedExprKind::Prop { args, .. } => {
            for arg in args {
                inspect_expr(arg, owner, file, scopes, inspection);
            }
        }
        TypedExprKind::SExprQuote(tmpl) => {
            fn walk_tmpl(
                tmpl: &crate::typed::SExprTemplate,
                owner: &str,
                file: &str,
                scopes: &mut ScopeStack,
                inspection: &mut Inspection,
            ) {
                if let crate::typed::SExprTemplate::List(items) = tmpl {
                    for item in items {
                        match item {
                            crate::typed::SExprTemplateItem::Item(sub) => {
                                walk_tmpl(sub, owner, file, scopes, inspection)
                            }
                            crate::typed::SExprTemplateItem::Unquote(e)
                            | crate::typed::SExprTemplateItem::Splice(e) => {
                                inspect_expr(e, owner, file, scopes, inspection)
                            }
                        }
                    }
                }
            }
            walk_tmpl(tmpl, owner, file, scopes, inspection);
        }
        TypedExprKind::DynamicWind {
            before,
            thunk,
            after,
        } => {
            inspect_expr(before, owner, file, scopes, inspection);
            inspect_expr(thunk, owner, file, scopes, inspection);
            inspect_expr(after, owner, file, scopes, inspection);
        }
        TypedExprKind::UnwindProtect { body, cleanup } => {
            inspect_expr(body, owner, file, scopes, inspection);
            inspect_expr(cleanup, owner, file, scopes, inspection);
        }
        TypedExprKind::FnValue { function, .. } => inspection.references.push(ReferenceInfo {
            kind: "fn-value",
            name: function.rsplit('/').next().unwrap_or(function).to_owned(),
            target: Some(format!("function/{}", function)),
            owner: owner.to_owned(),
            ty: expression.ty.to_string(),
            span: expression.span,
            file: file.to_owned(),
        }),
        TypedExprKind::Const(key) => inspection.references.push(ReferenceInfo {
            kind: "const",
            name: key.rsplit('/').next().unwrap_or(key).to_owned(),
            target: Some(format!("const/{}", key)),
            owner: owner.to_owned(),
            ty: expression.ty.to_string(),
            span: expression.span,
            file: file.to_owned(),
        }),
        TypedExprKind::Do(items) => {
            for item in items {
                inspect_expr(item, owner, file, scopes, inspection);
            }
        }
        TypedExprKind::Let { bindings, body } => {
            scopes.push();
            for binding in bindings {
                inspect_binding(binding, owner, file, scopes, inspection);
            }
            inspect_expr(body, owner, file, scopes, inspection);
            scopes.pop();
        }
        TypedExprKind::Letrec { bindings, body, .. } => {
            scopes.push();
            for binding in bindings {
                let id = format!(
                    "{}/letrec/{}@{}",
                    owner, binding.name, binding.name_span.start
                );
                let signature = format!(
                    "({}) -> {}",
                    binding
                        .params
                        .iter()
                        .map(|param| param.ty.to_string())
                        .collect::<Vec<_>>()
                        .join(" "),
                    binding.return_type
                );
                inspection.definitions.push(DefinitionInfo {
                    id: id.clone(),
                    kind: "letrec-function",
                    name: binding.name.clone(),
                    owner: Some(owner.to_owned()),
                    signature: Some(signature),
                    span: binding.span,
                    name_span: Some(binding.name_span),
                    file: file.to_owned(),
                });
                scopes.insert(binding.name.clone(), id);
            }
            for binding in bindings {
                scopes.push();
                for param in &binding.params {
                    let id = format!("{}/param/{}@{}", owner, param.name, param.name_span.start);
                    inspection.definitions.push(DefinitionInfo {
                        id: id.clone(),
                        kind: "parameter",
                        name: param.name.clone(),
                        owner: Some(owner.to_owned()),
                        signature: Some(param.ty.to_string()),
                        span: param.span,
                        name_span: Some(param.name_span),
                        file: file.to_owned(),
                    });
                    scopes.insert(param.name.clone(), id);
                }
                inspect_expr(&binding.body, owner, file, scopes, inspection);
                scopes.pop();
            }
            inspect_expr(body, owner, file, scopes, inspection);
            scopes.pop();
        }
        TypedExprKind::LetrecCall {
            name,
            name_span,
            args,
            ..
        } => {
            inspection.references.push(ReferenceInfo {
                kind: "call",
                name: name.clone(),
                target: scopes.resolve(name),
                owner: owner.to_owned(),
                ty: expression.ty.to_string(),
                span: *name_span,
                file: file.to_owned(),
            });
            for argument in args {
                inspect_expr(argument, owner, file, scopes, inspection);
            }
        }
        TypedExprKind::Assign { target, value } => {
            inspect_assignment_target(target, owner, file, scopes, inspection);
            inspect_expr(value, owner, file, scopes, inspection);
        }
        TypedExprKind::If {
            condition,
            then_branch,
            else_branch,
        } => {
            inspect_expr(condition, owner, file, scopes, inspection);
            inspect_expr(then_branch, owner, file, scopes, inspection);
            inspect_expr(else_branch, owner, file, scopes, inspection);
        }
        TypedExprKind::While { condition, body } => {
            inspect_expr(condition, owner, file, scopes, inspection);
            scopes.push();
            inspect_expr(body, owner, file, scopes, inspection);
            scopes.pop();
        }
        TypedExprKind::For {
            binding,
            mutable,
            binding_type,
            binding_span,
            iterable,
            body,
            ..
        } => {
            inspect_expr(iterable, owner, file, scopes, inspection);
            scopes.push();
            let id = format!("{}/for-local/{}@{}", owner, binding, binding_span.start);
            inspection.definitions.push(DefinitionInfo {
                id: id.clone(),
                kind: if *mutable {
                    "mutable-for-binding"
                } else {
                    "for-binding"
                },
                name: binding.clone(),
                owner: Some(owner.to_owned()),
                signature: Some(binding_type.to_string()),
                span: *binding_span,
                name_span: Some(*binding_span),
                file: file.to_owned(),
            });
            scopes.insert(binding.clone(), id);
            inspect_expr(body, owner, file, scopes, inspection);
            scopes.pop();
        }
        TypedExprKind::Closure { params, body, .. } => {
            scopes.push();
            for param in params {
                let id = format!("{}/param/{}@{}", owner, param.name, param.name_span.start);
                inspection.definitions.push(DefinitionInfo {
                    id: id.clone(),
                    kind: "parameter",
                    name: param.name.clone(),
                    owner: Some(owner.to_owned()),
                    signature: Some(param.ty.to_string()),
                    span: param.span,
                    name_span: Some(param.name_span),
                    file: file.to_owned(),
                });
                scopes.insert(param.name.clone(), id);
            }
            inspect_expr(body, owner, file, scopes, inspection);
            scopes.pop();
        }
        TypedExprKind::BoxClosure(inner) => {
            inspect_expr(inner, owner, file, scopes, inspection);
        }
        TypedExprKind::ClosureCall { callee, args } => {
            inspect_expr(callee, owner, file, scopes, inspection);
            for argument in args {
                inspect_expr(argument, owner, file, scopes, inspection);
            }
        }
        TypedExprKind::Return(value) => {
            if let Some(value) = value {
                inspect_expr(value, owner, file, scopes, inspection);
            }
        }
        TypedExprKind::Try {
            operand, map_err, ..
        } => {
            inspect_expr(operand, owner, file, scopes, inspection);
            if let Some(mapper) = map_err {
                inspect_expr(mapper, owner, file, scopes, inspection);
            }
        }
        TypedExprKind::ResultCombinator {
            result, operand, ..
        } => {
            inspect_expr(result, owner, file, scopes, inspection);
            if let Some(operand) = operand {
                inspect_expr(operand, owner, file, scopes, inspection);
            }
        }
        TypedExprKind::Call {
            function,
            name_span,
            args,
            through_trait,
        } => {
            let target = if let Some(trait_key) = through_trait {
                let simple = function.rsplit('/').next().unwrap_or(function);
                format!("trait/{}/method/{}", trait_key, simple)
            } else {
                format!("function/{}", function)
            };
            inspection.references.push(ReferenceInfo {
                kind: "call",
                name: function.clone(),
                target: Some(target),
                owner: owner.to_owned(),
                ty: expression.ty.to_string(),
                span: *name_span,
                file: file.to_owned(),
            });
            for argument in args {
                inspect_expr(argument, owner, file, scopes, inspection);
            }
        }
        TypedExprKind::Binary { left, right, .. } => {
            inspect_expr(left, owner, file, scopes, inspection);
            inspect_expr(right, owner, file, scopes, inspection);
        }
        TypedExprKind::Builtin { args, .. } => {
            for argument in args {
                inspect_expr(argument, owner, file, scopes, inspection);
            }
        }
        TypedExprKind::Swap {
            vector,
            first,
            second,
        } => {
            inspect_expr(vector, owner, file, scopes, inspection);
            inspect_expr(first, owner, file, scopes, inspection);
            inspect_expr(second, owner, file, scopes, inspection);
        }
        TypedExprKind::Cmp { left, right } => {
            inspect_expr(left, owner, file, scopes, inspection);
            inspect_expr(right, owner, file, scopes, inspection);
        }
        TypedExprKind::Sort { vector } => {
            inspect_expr(vector, owner, file, scopes, inspection);
        }
        TypedExprKind::SortBy { vector, comparator } => {
            inspect_expr(vector, owner, file, scopes, inspection);
            inspect_expr(comparator, owner, file, scopes, inspection);
        }
        TypedExprKind::ArcNew(inner) | TypedExprKind::ArcMutNew(inner) => {
            inspect_expr(inner, owner, file, scopes, inspection);
        }
        TypedExprKind::ArcMutSet { cell, value } => {
            inspect_expr(cell, owner, file, scopes, inspection);
            inspect_expr(value, owner, file, scopes, inspection);
        }
        TypedExprKind::ArcMutWith { cell, callback } => {
            inspect_expr(cell, owner, file, scopes, inspection);
            inspect_expr(callback, owner, file, scopes, inspection);
        }
        TypedExprKind::ThreadSpawn(closure) => {
            inspect_expr(closure, owner, file, scopes, inspection);
        }
        TypedExprKind::ThreadJoin(handle) | TypedExprKind::ThreadFinished(handle) => {
            inspect_expr(handle, owner, file, scopes, inspection);
        }
        TypedExprKind::Stream {
            handle, operand, ..
        } => {
            inspect_expr(handle, owner, file, scopes, inspection);
            if let Some(operand) = operand {
                inspect_expr(operand, owner, file, scopes, inspection);
            }
        }
        TypedExprKind::Range { lo, hi } => {
            inspect_expr(lo, owner, file, scopes, inspection);
            inspect_expr(hi, owner, file, scopes, inspection);
        }
        TypedExprKind::UnaryMinus(inner)
        | TypedExprKind::Not(inner)
        | TypedExprKind::Len(inner)
        | TypedExprKind::Deref(inner)
        | TypedExprKind::Clone(inner)
        | TypedExprKind::RcNew(inner)
        | TypedExprKind::RcMutNew(inner)
        | TypedExprKind::ToString(inner)
        | TypedExprKind::Assert(inner)
        | TypedExprKind::Panic(inner)
        | TypedExprKind::Sqrt(inner) => inspect_expr(inner, owner, file, scopes, inspection),
        TypedExprKind::Vector { elements, .. } => {
            for element in elements {
                inspect_expr(element, owner, file, scopes, inspection);
            }
        }
        TypedExprKind::RcMutSet { cell, value } => {
            inspect_expr(cell, owner, file, scopes, inspection);
            inspect_expr(value, owner, file, scopes, inspection);
        }
        TypedExprKind::RcMutWith { cell, callback, .. } => {
            inspect_expr(cell, owner, file, scopes, inspection);
            inspect_expr(callback, owner, file, scopes, inspection);
        }
        TypedExprKind::HashMapNew | TypedExprKind::HashSetNew => {}
        TypedExprKind::MapInsert { map, key, value } => {
            inspect_assignment_target(map, owner, file, scopes, inspection);
            inspect_expr(key, owner, file, scopes, inspection);
            inspect_expr(value, owner, file, scopes, inspection);
        }
        TypedExprKind::MapGet { map, key, .. } | TypedExprKind::MapContains { map, key } => {
            inspect_expr(map, owner, file, scopes, inspection);
            inspect_expr(key, owner, file, scopes, inspection);
        }
        TypedExprKind::MapRemove { map, key } => {
            inspect_assignment_target(map, owner, file, scopes, inspection);
            inspect_expr(key, owner, file, scopes, inspection);
        }
        TypedExprKind::SetInsert { set, element } => {
            inspect_assignment_target(set, owner, file, scopes, inspection);
            inspect_expr(element, owner, file, scopes, inspection);
        }
        TypedExprKind::SetRemove { set, element } => {
            inspect_assignment_target(set, owner, file, scopes, inspection);
            inspect_expr(element, owner, file, scopes, inspection);
        }
        TypedExprKind::Index { vector, index } | TypedExprKind::IndexRef { vector, index } => {
            inspect_expr(vector, owner, file, scopes, inspection);
            inspect_expr(index, owner, file, scopes, inspection);
        }
        TypedExprKind::IndexMut { vector, index } => {
            inspect_assignment_target(vector, owner, file, scopes, inspection);
            inspect_expr(index, owner, file, scopes, inspection);
        }
        TypedExprKind::Push { vector, value } => {
            inspect_assignment_target(vector, owner, file, scopes, inspection);
            inspect_expr(value, owner, file, scopes, inspection);
        }
        TypedExprKind::Pop { vector } => {
            inspect_assignment_target(vector, owner, file, scopes, inspection);
        }
        TypedExprKind::IndexCoerce { expr } => {
            inspect_expr(expr, owner, file, scopes, inspection);
        }
        TypedExprKind::StringCoerce { expr } | TypedExprKind::StrBorrowCoerce { expr } => {
            inspect_expr(expr, owner, file, scopes, inspection);
        }
        TypedExprKind::Make { fields, base, .. } => {
            for (_, value) in fields {
                inspect_expr(value, owner, file, scopes, inspection);
            }
            if let Some(base) = base {
                inspect_expr(base, owner, file, scopes, inspection);
            }
        }
        TypedExprKind::TupleLiteral(elements) => {
            for elem in elements {
                inspect_expr(elem, owner, file, scopes, inspection);
            }
        }
        TypedExprKind::TupleGet { tuple, .. } => {
            inspect_expr(tuple, owner, file, scopes, inspection);
        }
        TypedExprKind::MakeEnum { args, .. } => {
            for argument in args {
                inspect_expr(argument, owner, file, scopes, inspection);
            }
        }
        TypedExprKind::Match { scrutinee, arms } => {
            inspect_expr(scrutinee, owner, file, scopes, inspection);
            for arm in arms {
                scopes.push();
                inspect_pattern(&arm.pattern, owner, file, scopes, inspection);
                inspect_expr(&arm.body, owner, file, scopes, inspection);
                scopes.pop();
            }
        }
        TypedExprKind::Field { base, .. } => inspect_expr(base, owner, file, scopes, inspection),
        TypedExprKind::Ref { base, .. } => inspect_expr(base, owner, file, scopes, inspection),
        TypedExprKind::Cast { base, .. } => inspect_expr(base, owner, file, scopes, inspection),
        TypedExprKind::Format { args, .. } => {
            for argument in args {
                inspect_expr(argument, owner, file, scopes, inspection);
            }
        }
        TypedExprKind::Print { expr, .. } => inspect_expr(expr, owner, file, scopes, inspection),
        TypedExprKind::Integer(_)
        | TypedExprKind::Float(_)
        | TypedExprKind::Bool(_)
        | TypedExprKind::Char(_)
        | TypedExprKind::String(_)
        | TypedExprKind::Pass
        | TypedExprKind::Break
        | TypedExprKind::Continue => {}
    }
}

fn inspect_pattern(
    pattern: &TypedPattern,
    owner: &str,
    file: &str,
    scopes: &mut ScopeStack,
    inspection: &mut Inspection,
) {
    match pattern {
        TypedPattern::Variant { fields, .. } => {
            for field in fields {
                inspect_pattern(field, owner, file, scopes, inspection);
            }
        }
        TypedPattern::Struct { fields, .. } => {
            for (_, field) in fields {
                inspect_pattern(field, owner, file, scopes, inspection);
            }
        }
        TypedPattern::Tuple { elements, .. } | TypedPattern::Array { elements, .. } => {
            for elem in elements {
                inspect_pattern(elem, owner, file, scopes, inspection);
            }
        }
        TypedPattern::Range { .. } => {}
        TypedPattern::Or { patterns, .. } => {
            for alternative in patterns {
                inspect_pattern(alternative, owner, file, scopes, inspection);
            }
        }
        TypedPattern::Literal { .. } => {}
        TypedPattern::Binding(binding) => {
            let id = format!(
                "{}/match-local/{}@{}",
                owner, binding.name, binding.span.start
            );
            inspection.definitions.push(DefinitionInfo {
                id: id.clone(),
                kind: "match-binding",
                name: binding.name.clone(),
                owner: Some(owner.to_owned()),
                signature: Some(binding.ty.to_string()),
                span: binding.span,
                name_span: Some(binding.span),
                file: file.to_owned(),
            });
            scopes.insert(binding.name.clone(), id);
        }
        TypedPattern::Wildcard { .. } => {}
    }
}

fn inspect_binding(
    binding: &TypedBinding,
    owner: &str,
    file: &str,
    scopes: &mut ScopeStack,
    inspection: &mut Inspection,
) {
    inspect_expr(&binding.value, owner, file, scopes, inspection);
    if binding.name.starts_with("__lust_d_") {
        return;
    }
    let id = format!("{}/local/{}@{}", owner, binding.name, binding.span.start);
    inspection.definitions.push(DefinitionInfo {
        id: id.clone(),
        kind: if binding.mutable {
            "mutable-local"
        } else {
            "local"
        },
        name: binding.name.clone(),
        owner: Some(owner.to_owned()),
        signature: Some(binding.ty.to_string()),
        span: binding.span,
        name_span: Some(binding.name_span),
        file: file.to_owned(),
    });
    scopes.insert(binding.name.clone(), id);
}

fn inspect_assignment_target(
    target: &TypedExpr,
    owner: &str,
    file: &str,
    scopes: &mut ScopeStack,
    inspection: &mut Inspection,
) {
    match &target.kind {
        TypedExprKind::Variable(name) => inspection.references.push(ReferenceInfo {
            kind: "write",
            name: name.clone(),
            target: scopes.resolve(name),
            owner: owner.to_owned(),
            ty: target.ty.to_string(),
            span: target.span,
            file: file.to_owned(),
        }),
        TypedExprKind::Deref(inner) => inspect_expr(inner, owner, file, scopes, inspection),
        TypedExprKind::Field { base, .. } => {
            inspect_assignment_target(base, owner, file, scopes, inspection)
        }
        TypedExprKind::Index { vector, index } => {
            inspect_assignment_target(vector, owner, file, scopes, inspection);
            inspect_expr(index, owner, file, scopes, inspection);
        }
        _ => inspect_expr(target, owner, file, scopes, inspection),
    }
}

pub fn inspection_json(source: &SourceFile, inspection: &Inspection) -> Value {
    inspection_json_in(&HashMap::new(), source, inspection)
}

/// Serialize the inspection, resolving each item's line/column coordinates
/// against the file it actually lives in. Items whose file is unknown to the
/// project fall back to the primary source.
pub fn inspection_json_in(
    files: &HashMap<String, SourceFile>,
    source: &SourceFile,
    inspection: &Inspection,
) -> Value {
    inspection_json_in_filtered(files, source, inspection, &InspectFilter::default())
}

/// Serialize an inspection with optional early filtering so summary/slice
/// queries skip hashing excluded definitions and skip building omitted
/// reference arrays.
pub fn inspection_json_in_filtered(
    files: &HashMap<String, SourceFile>,
    source: &SourceFile,
    inspection: &Inspection,
    filter: &InspectFilter,
) -> Value {
    let source_of = |file: &str| files.get(file).unwrap_or(source);
    let total_defs = inspection.definitions.len();
    let total_refs = inspection.references.len();

    let hints_json_with_edits = || hints_json_with_edits_in(files, source, inspection);

    if filter.hints_only {
        let mut kept = hints_json_with_edits();
        let truncated = filter.max_items.is_some_and(|n| kept.len() > n);
        if let Some(n) = filter.max_items {
            kept.truncate(n);
        }
        return json!({
            "ownershipHints": kept,
            "totalDefinitions": total_defs,
            "totalReferences": total_refs,
            "truncated": truncated,
        });
    }

    let serialize_def = |definition: &DefinitionInfo| -> Value {
        serialize_def_item(files, source, &inspection.effects, definition)
    };

    if filter.summary
        && filter.symbol.is_none()
        && filter.callers.is_none()
        && filter.callees.is_none()
        && !filter.effects_only
    {
        let mut compact_defs = Vec::new();
        let mut truncated = false;
        for definition in &inspection.definitions {
            if definition.owner.is_some() {
                continue;
            }
            if let Some(k) = filter.kind.as_deref()
                && definition.kind != k
            {
                continue;
            }
            let item_source = source_of(&definition.file);
            if let Some(f) = filter.file.as_deref()
                && !item_source.path.contains(f)
            {
                continue;
            }
            if filter.max_items.is_some_and(|n| compact_defs.len() >= n) {
                truncated = true;
                break;
            }
            let slice = item_source
                .text
                .get(definition.span.start..definition.span.end)
                .unwrap_or(definition.name.as_str());
            let content_hash = crate::patch::sha256_hex(slice);
            let persistent_id = format!("{}:{}", definition.kind, &content_hash[..16]);
            let (line, _) = item_source.line_col(definition.span.start);
            let mut item = serde_json::Map::new();
            item.insert("id".to_owned(), json!(definition.id));
            item.insert("persistentId".to_owned(), json!(persistent_id));
            item.insert("kind".to_owned(), json!(definition.kind));
            if let Some(sig) = &definition.signature {
                item.insert("signature".to_owned(), json!(sig));
            }
            if let Some(eff) = inspection.effects.get(&definition.id) {
                item.insert("effects".to_owned(), json!(eff));
            }
            item.insert(
                "loc".to_owned(),
                json!(format!("{}:{}", item_source.path, line)),
            );
            compact_defs.push(Value::Object(item));
        }
        return json!({
            "definitions": compact_defs,
            "hintCount": inspection.ownership_hints.len(),
            "totalDefinitions": total_defs,
            "totalReferences": total_refs,
            "truncated": truncated,
        });
    }

    let omit_refs = filter.summary
        || filter.no_refs
        || filter.effects_only
        || filter.callers.is_some()
        || filter.callees.is_some();
    let skip_refs = filter.summary || filter.no_refs || filter.effects_only;
    let file_filter = filter.file.as_deref();
    let refs_val = if skip_refs {
        Vec::new()
    } else if filter.callers.is_some() || filter.callees.is_some() {
        inspection
            .references
            .iter()
            .map(|r| {
                json!({
                    "target": r.target,
                    "owner": r.owner,
                })
            })
            .collect::<Vec<_>>()
    } else {
        inspection
            .references
            .iter()
            .filter(|r| {
                let src = source_of(&r.file);
                file_filter.is_none_or(|f| src.path.contains(f))
            })
            .map(|reference| serialize_ref_item(files, source, reference))
            .collect::<Vec<_>>()
    };

    let raw = json!({
        "definitions": inspection.definitions.iter().map(serialize_def).collect::<Vec<_>>(),
        "references": refs_val,
        "ownershipHints": if filter.effects_only {
            Value::Array(Vec::new())
        } else {
            Value::Array(hints_json_with_edits())
        },
    });
    if filter.is_empty() {
        return raw;
    }
    let mut filtered = filter_inspection_json(raw, filter);
    if let Some(obj) = filtered.as_object_mut() {
        obj.insert("totalDefinitions".to_owned(), json!(total_defs));
        if !filter.effects_only {
            obj.insert("totalReferences".to_owned(), json!(total_refs));
        }
        if omit_refs {
            obj.remove("references");
        }
    }
    filtered
}

#[derive(Clone, Debug, Default)]
pub struct InspectFilter {
    pub summary: bool,
    pub no_refs: bool,
    pub kind: Option<String>,
    pub file: Option<String>,
    pub symbol: Option<String>,
    pub callers: Option<String>,
    pub callees: Option<String>,
    pub effects_only: bool,
    pub hints_only: bool,
    pub max_items: Option<usize>,
}

impl InspectFilter {
    pub fn is_empty(&self) -> bool {
        !self.summary
            && !self.no_refs
            && self.kind.is_none()
            && self.file.is_none()
            && self.symbol.is_none()
            && self.callers.is_none()
            && self.callees.is_none()
            && !self.effects_only
            && !self.hints_only
            && self.max_items.is_none()
    }
}

pub fn filter_inspection_json(mut raw: Value, filter: &InspectFilter) -> Value {
    if filter.is_empty() {
        return raw;
    }
    let take_array = |v: &mut Value, key: &str| -> Vec<Value> {
        v.as_object_mut()
            .and_then(|m| m.remove(key))
            .and_then(|val| match val {
                Value::Array(items) => Some(items),
                _ => None,
            })
            .unwrap_or_default()
    };
    let defs = take_array(&mut raw, "definitions");
    let refs = take_array(&mut raw, "references");
    let hints = take_array(&mut raw, "ownershipHints");
    let total_defs = defs.len();
    let total_refs = refs.len();

    if filter.hints_only {
        let mut kept = hints;
        let truncated = filter.max_items.is_some_and(|n| kept.len() > n);
        if let Some(n) = filter.max_items {
            kept.truncate(n);
        }
        return json!({
            "ownershipHints": kept,
            "totalDefinitions": total_defs,
            "totalReferences": total_refs,
            "truncated": truncated,
        });
    }

    if filter.effects_only {
        let mut items: Vec<Value> = defs
            .into_iter()
            .filter(|d| d.get("effects").is_some())
            .filter(|d| {
                filter
                    .file
                    .as_deref()
                    .is_none_or(|f| d["span"]["path"].as_str().is_some_and(|p| p.contains(f)))
            })
            .filter(|d| {
                filter
                    .symbol
                    .as_deref()
                    .is_none_or(|s| d["id"] == s || d["persistentId"] == s || d["name"] == s)
            })
            .map(|d| {
                json!({
                    "id": d["id"],
                    "persistentId": d["persistentId"],
                    "name": d["name"],
                    "effects": d["effects"],
                })
            })
            .collect();
        let truncated = filter.max_items.is_some_and(|n| items.len() > n);
        if let Some(n) = filter.max_items {
            items.truncate(n);
        }
        return json!({
            "effects": items,
            "totalDefinitions": total_defs,
            "truncated": truncated,
        });
    }

    let matches_symbol = |d: &Value, q: &str| {
        d["id"].as_str() == Some(q)
            || d["persistentId"].as_str() == Some(q)
            || d["name"].as_str() == Some(q)
    };

    let target_ids_for = |q: &str| -> std::collections::HashSet<String> {
        defs.iter()
            .filter(|d| matches_symbol(d, q))
            .filter_map(|d| d["id"].as_str().map(str::to_owned))
            .collect()
    };

    let mut out_defs: Vec<Value> = if let Some(q) = filter.callers.as_deref() {
        let targets = target_ids_for(q);
        let caller_ids: std::collections::HashSet<&str> = refs
            .iter()
            .filter(|r| r["target"].as_str().is_some_and(|t| targets.contains(t)))
            .filter_map(|r| r["owner"].as_str())
            .collect();
        defs.into_iter()
            .filter(|d| d["id"].as_str().is_some_and(|id| caller_ids.contains(id)))
            .collect()
    } else if let Some(q) = filter.callees.as_deref() {
        let owners = target_ids_for(q);
        let callee_ids: std::collections::HashSet<&str> = refs
            .iter()
            .filter(|r| r["owner"].as_str().is_some_and(|o| owners.contains(o)))
            .filter_map(|r| r["target"].as_str())
            .collect();
        defs.into_iter()
            .filter(|d| d["id"].as_str().is_some_and(|id| callee_ids.contains(id)))
            .collect()
    } else {
        defs.into_iter()
            .filter(|d| {
                if filter.summary && !d["owner"].is_null() {
                    return false;
                }
                if let Some(k) = filter.kind.as_deref()
                    && d["kind"].as_str() != Some(k)
                {
                    return false;
                }
                if let Some(f) = filter.file.as_deref()
                    && !d["span"]["path"].as_str().is_some_and(|p| p.contains(f))
                {
                    return false;
                }
                if let Some(s) = filter.symbol.as_deref()
                    && !matches_symbol(d, s)
                {
                    return false;
                }
                true
            })
            .collect()
    };

    let omit_refs =
        filter.summary || filter.no_refs || filter.callers.is_some() || filter.callees.is_some();
    let mut out_refs: Vec<Value> = if omit_refs {
        Vec::new()
    } else if filter.symbol.is_some() {
        let ids: std::collections::HashSet<&str> =
            out_defs.iter().filter_map(|d| d["id"].as_str()).collect();
        let file_filter = filter.file.as_deref();
        refs.into_iter()
            .filter(|r| {
                r["target"].as_str().is_some_and(|t| ids.contains(t))
                    && file_filter
                        .is_none_or(|f| r["span"]["path"].as_str().is_some_and(|p| p.contains(f)))
            })
            .collect()
    } else {
        let file_filter = filter.file.as_deref();
        refs.into_iter()
            .filter(|r| {
                file_filter
                    .is_none_or(|f| r["span"]["path"].as_str().is_some_and(|p| p.contains(f)))
            })
            .collect()
    };

    let mut truncated = false;
    if let Some(n) = filter.max_items {
        if out_defs.len() > n {
            out_defs.truncate(n);
            truncated = true;
        }
        if out_refs.len() > n {
            out_refs.truncate(n);
            truncated = true;
        }
    }

    let mut obj = serde_json::Map::new();
    if filter.summary {
        let compact_defs: Vec<Value> = out_defs
            .into_iter()
            .map(|mut d| {
                let mut item = serde_json::Map::new();
                if let Some(obj) = d.as_object_mut() {
                    for key in ["id", "persistentId", "kind"] {
                        if let Some(val) = obj.remove(key) {
                            item.insert(key.to_owned(), val);
                        }
                    }
                    if let Some(sig) = obj.remove("signature")
                        && !sig.is_null()
                    {
                        item.insert("signature".to_owned(), sig);
                    }
                    if let Some(eff) = obj.remove("effects") {
                        item.insert("effects".to_owned(), eff);
                    }
                    if let Some(span) = obj.get("span")
                        && let (Some(p), Some(l)) = (span["path"].as_str(), span["line"].as_u64())
                    {
                        item.insert("loc".to_owned(), json!(format!("{}:{}", p, l)));
                    }
                }
                Value::Object(item)
            })
            .collect();
        obj.insert("definitions".to_owned(), Value::Array(compact_defs));
        obj.insert("hintCount".to_owned(), json!(hints.len()));
    } else {
        obj.insert("definitions".to_owned(), Value::Array(out_defs));
        if !omit_refs {
            obj.insert("references".to_owned(), Value::Array(out_refs));
        }
        obj.insert("ownershipHints".to_owned(), Value::Array(hints));
    }
    obj.insert("totalDefinitions".to_owned(), json!(total_defs));
    obj.insert("totalReferences".to_owned(), json!(total_refs));
    obj.insert("truncated".to_owned(), json!(truncated));
    Value::Object(obj)
}

fn span_json(source: &SourceFile, span: Span) -> Value {
    let (line, column) = source.line_col(span.start);
    let (end_line, end_column) = source.line_col(span.end);
    json!({
        "path": source.path,
        "startByte": span.start,
        "endByte": span.end,
        "line": line,
        "column": column,
        "endLine": end_line,
        "endColumn": end_column,
    })
}

fn span_json_len(source: &SourceFile, span: Span) -> usize {
    use crate::schema::{string_json_len, uint_json_len};
    let (line, column) = source.line_col(span.start);
    let (end_line, end_column) = source.line_col(span.end);
    75 + string_json_len(&source.path)
        + uint_json_len(span.start as u64)
        + uint_json_len(span.end as u64)
        + uint_json_len(line as u64)
        + uint_json_len(column as u64)
        + uint_json_len(end_line as u64)
        + uint_json_len(end_column as u64)
}

fn option_string_json_len(value: Option<&str>) -> usize {
    value.map_or(4, crate::schema::string_json_len)
}

fn resolve_file<'a>(
    files: &'a HashMap<String, SourceFile>,
    default: &'a SourceFile,
    file: &str,
) -> &'a SourceFile {
    files.get(file).unwrap_or(default)
}

fn def_json_len(
    files: &HashMap<String, SourceFile>,
    default_source: &SourceFile,
    effects_map: &HashMap<String, Vec<&'static str>>,
    definition: &DefinitionInfo,
) -> usize {
    use crate::schema::string_json_len;
    let item_source = resolve_file(files, default_source, &definition.file);
    let name_span_len = definition
        .name_span
        .map_or(4, |span| span_json_len(item_source, span));
    // `contentHash` is always 64 lowercase hex digits (`"..."` = 66 bytes),
    // and `persistentId` is `<kind>:<16 hex>` (`string_json_len(kind) + 17`),
    // so sizing skips SHA-256 entirely for definitions that get trimmed away.
    let effects_len = effects_map.get(&definition.id).map_or(0, |effs| {
        let inner: usize = effs.iter().map(|e| string_json_len(e)).sum();
        13 + inner + effs.len().saturating_sub(1)
    });
    96 + 66
        + string_json_len(&definition.id)
        + string_json_len(definition.kind)
        + string_json_len(&definition.name)
        + name_span_len
        + option_string_json_len(definition.owner.as_deref())
        + (string_json_len(definition.kind) + 17)
        + option_string_json_len(definition.signature.as_deref())
        + span_json_len(item_source, definition.span)
        + effects_len
}

fn ref_json_len(
    files: &HashMap<String, SourceFile>,
    default_source: &SourceFile,
    reference: &ReferenceInfo,
) -> usize {
    use crate::schema::string_json_len;
    52 + string_json_len(reference.kind)
        + string_json_len(&reference.name)
        + string_json_len(&reference.owner)
        + span_json_len(
            resolve_file(files, default_source, &reference.file),
            reference.span,
        )
        + option_string_json_len(reference.target.as_deref())
        + string_json_len(&reference.ty)
}

fn serialize_def_item(
    files: &HashMap<String, SourceFile>,
    default_source: &SourceFile,
    effects_map: &HashMap<String, Vec<&'static str>>,
    definition: &DefinitionInfo,
) -> Value {
    let item_source = resolve_file(files, default_source, &definition.file);
    let slice = item_source
        .text
        .get(definition.span.start..definition.span.end)
        .unwrap_or(definition.name.as_str());
    let content_hash = crate::patch::sha256_hex(slice);
    let persistent_id = format!("{}:{}", definition.kind, &content_hash[..16]);
    let mut obj = json!({
        "id": definition.id,
        "persistentId": persistent_id,
        "contentHash": content_hash,
        "kind": definition.kind,
        "name": definition.name,
        "owner": definition.owner,
        "signature": definition.signature,
        "span": span_json(item_source, definition.span),
        "nameSpan": definition.name_span.map(|span| span_json(item_source, span)),
    });
    if let Some(effects) = effects_map.get(&definition.id) {
        obj["effects"] = json!(effects);
    }
    obj
}

fn serialize_ref_item(
    files: &HashMap<String, SourceFile>,
    default_source: &SourceFile,
    reference: &ReferenceInfo,
) -> Value {
    json!({
        "kind": reference.kind,
        "name": reference.name,
        "target": reference.target,
        "owner": reference.owner,
        "type": reference.ty,
        "span": span_json(
            resolve_file(files, default_source, &reference.file),
            reference.span,
        ),
    })
}

fn hints_json_with_edits_in(
    files: &HashMap<String, SourceFile>,
    default_source: &SourceFile,
    inspection: &Inspection,
) -> Vec<Value> {
    let mut items = match crate::ownership::hints_json(&inspection.ownership_hints) {
        Value::Array(items) => items,
        _ => Vec::new(),
    };
    for (hint, val) in inspection.ownership_hints.iter().zip(items.iter_mut()) {
        if hint.kind == "redundant-lifetime"
            && let Some(def) = inspection
                .definitions
                .iter()
                .find(|d| d.id == hint.function_id)
        {
            let item_source = resolve_file(files, default_source, &hint.file);
            let edits = crate::ownership::redundant_lifetime_edits(
                &item_source.text,
                def.span,
                &hint.target,
            );
            if !edits.is_empty() {
                val["edits"] = json!(
                    edits
                        .iter()
                        .map(|e| json!({
                            "startByte": e.start,
                            "endByte": e.end,
                            "replacement": e.replacement,
                        }))
                        .collect::<Vec<_>>()
                );
            }
        }
    }
    items
}

fn array_compact_len(item_lens: &[usize]) -> usize {
    2 + item_lens.iter().sum::<usize>() + item_lens.len().saturating_sub(1)
}

/// Populate an unfiltered `inspect` JSON envelope under a byte budget
/// without hashing or allocating JSON objects for trimmed definitions and
/// references. Output is byte-identical to building the full inspection and
/// passing it through `schema::apply_max_bytes`.
pub fn apply_inspection_budget(
    envelope: &mut serde_json::Map<String, Value>,
    files: &HashMap<String, SourceFile>,
    source: &SourceFile,
    inspection: &Inspection,
    max_bytes: usize,
    cursor: Option<usize>,
) {
    use crate::schema::{insert_delta, json_len, map_json_len};

    let start = cursor.unwrap_or(0);
    let budget = max_bytes.min(i64::MAX as usize) as i64;
    let hints = hints_json_with_edits_in(files, source, inspection);
    let hint_lens: Vec<usize> = hints.iter().map(json_len).collect();
    let def_lens: Vec<usize> = inspection
        .definitions
        .iter()
        .map(|d| def_json_len(files, source, &inspection.effects, d))
        .collect();
    let ref_lens: Vec<usize> = inspection
        .references
        .iter()
        .map(|r| ref_json_len(files, source, r))
        .collect();

    let defs_bytes = array_compact_len(&def_lens);
    let refs_bytes = array_compact_len(&ref_lens);
    let hints_bytes = array_compact_len(&hint_lens);

    let mut current = map_json_len(envelope) as i64
        + (("definitions".len() + 3 + defs_bytes + 1)
            + ("references".len() + 3 + refs_bytes + 1)
            + ("ownershipHints".len() + 3 + hints_bytes + 1)) as i64;

    if start == 0 && current <= budget {
        envelope.insert(
            "definitions".to_owned(),
            Value::Array(
                inspection
                    .definitions
                    .iter()
                    .map(|d| serialize_def_item(files, source, &inspection.effects, d))
                    .collect(),
            ),
        );
        envelope.insert(
            "references".to_owned(),
            Value::Array(
                inspection
                    .references
                    .iter()
                    .map(|r| serialize_ref_item(files, source, r))
                    .collect(),
            ),
        );
        envelope.insert("ownershipHints".to_owned(), Value::Array(hints));
        return;
    }

    // Order matches `schema::apply_max_bytes` `ARRAY_KEYS` tie-breaking.
    let mut order: Vec<(&'static str, usize)> = [
        ("definitions", defs_bytes, inspection.definitions.len()),
        ("references", refs_bytes, inspection.references.len()),
        ("ownershipHints", hints_bytes, hints.len()),
    ]
    .into_iter()
    .filter(|(_, _, len)| *len > 0 || start > 0)
    .map(|(k, bytes, _)| (k, bytes))
    .collect();
    order.sort_by_key(|(_, bytes)| std::cmp::Reverse(*bytes));

    let mut total_omitted = 0usize;
    let mut primary_next_cursor = Value::Null;
    let mut materialized = [false; 3];
    let slot = |k: &str| match k {
        "definitions" => 0,
        "references" => 1,
        _ => 2,
    };

    for (pass_idx, (key, arr_bytes)) in order.iter().enumerate() {
        let lens: &[usize] = match *key {
            "definitions" => &def_lens,
            "references" => &ref_lens,
            _ => &hint_lens,
        };
        let total = lens.len();
        let offset = if pass_idx == 0 { start.min(total) } else { 0 };
        let available = &lens[offset..];

        // Replace virtual full array with `[]`, then stage worst-case metadata.
        current -= *arr_bytes as i64;
        current += 2;
        envelope.insert((*key).to_owned(), Value::Array(Vec::new()));
        let worst_omitted = total_omitted + total;
        let worst_cursor = if pass_idx == 0 {
            Value::from(total)
        } else {
            primary_next_cursor.clone()
        };
        for (meta_key, meta_val) in [
            ("truncated", json!(true)),
            ("omittedCount", json!(worst_omitted)),
            ("nextCursor", worst_cursor),
            ("maxBytes", json!(max_bytes)),
        ] {
            let val_bytes = json_len(&meta_val);
            let delta = insert_delta(envelope, meta_key, val_bytes);
            envelope.insert(meta_key.to_owned(), meta_val);
            current += delta;
        }
        let base_bytes = current;

        let mut running = base_bytes;
        let mut best = 0usize;
        for (idx, &elem_bytes) in available.iter().enumerate() {
            let extra = elem_bytes + usize::from(idx > 0);
            if running + extra as i64 > budget {
                break;
            }
            running += extra as i64;
            best = idx + 1;
        }
        let this_omitted = offset + (available.len() - best);
        total_omitted += this_omitted;
        if pass_idx == 0 {
            primary_next_cursor = if offset + best < total {
                Value::from(offset + best)
            } else {
                Value::Null
            };
        }
        let kept = match *key {
            "definitions" => inspection.definitions[offset..offset + best]
                .iter()
                .map(|d| serialize_def_item(files, source, &inspection.effects, d))
                .collect(),
            "references" => inspection.references[offset..offset + best]
                .iter()
                .map(|r| serialize_ref_item(files, source, r))
                .collect(),
            _ => hints[offset..offset + best].to_vec(),
        };
        envelope.insert((*key).to_owned(), Value::Array(kept));
        materialized[slot(key)] = true;
        current += running - base_bytes;
        for (meta_key, meta_val) in [
            ("truncated", json!(total_omitted > 0)),
            ("omittedCount", json!(total_omitted)),
            ("nextCursor", primary_next_cursor.clone()),
            ("maxBytes", json!(max_bytes)),
        ] {
            let val_bytes = json_len(&meta_val);
            let delta = insert_delta(envelope, meta_key, val_bytes);
            envelope.insert(meta_key.to_owned(), meta_val);
            current += delta;
        }
        if current <= budget {
            break;
        }
    }

    if !materialized[0] {
        envelope.insert(
            "definitions".to_owned(),
            Value::Array(
                inspection
                    .definitions
                    .iter()
                    .map(|d| serialize_def_item(files, source, &inspection.effects, d))
                    .collect(),
            ),
        );
    }
    if !materialized[1] {
        envelope.insert(
            "references".to_owned(),
            Value::Array(
                inspection
                    .references
                    .iter()
                    .map(|r| serialize_ref_item(files, source, r))
                    .collect(),
            ),
        );
    }
    if !materialized[2] {
        envelope.insert("ownershipHints".to_owned(), Value::Array(hints));
    }
}

#[cfg(test)]
mod budget_tests {
    use super::*;

    #[test]
    fn apply_inspection_budget_matches_full_plus_apply_max_bytes() {
        let code = r#"
(defn add ((a i64) (b i64)) -> i64 (+ a b))
(defn caller ((x i64)) -> i64 (add (add x 1) (add x 2)))
(defn greet ((name string)) -> unit (println name))
(defstruct Point ((x f64) (y f64)))
(defn norm ((p Point)) -> f64 (+ (* p.x p.x) (* p.y p.y)))
"#;
        let compiled = crate::pipeline::compile_source("sample.lust", code);
        let checked = compiled.checked.as_ref().expect("sample compiles");
        let inspection = inspect_program(&checked.program);
        for budget in [64usize, 256, 512, 1024, 2048, 4096, 16384, 1_000_000] {
            for cursor in [None, Some(0), Some(1), Some(3), Some(999)] {
                let mut base = serde_json::Map::new();
                base.insert("schemaVersion".to_owned(), json!(1));
                base.insert("command".to_owned(), json!("inspect"));
                base.insert("input".to_owned(), json!("sample.lust"));
                base.insert("ok".to_owned(), json!(true));
                base.insert("diagnostics".to_owned(), json!([]));

                let mut fast = base.clone();
                apply_inspection_budget(
                    &mut fast,
                    &compiled.files,
                    &compiled.source,
                    &inspection,
                    budget,
                    cursor,
                );

                let mut slow = base;
                if let Value::Object(graph) =
                    inspection_json_in(&compiled.files, &compiled.source, &inspection)
                {
                    slow.extend(graph);
                }
                let mut slow_val = Value::Object(slow);
                crate::schema::apply_max_bytes(&mut slow_val, budget, cursor);

                assert_eq!(
                    serde_json::to_string(&Value::Object(fast)).unwrap(),
                    serde_json::to_string(&slow_val).unwrap(),
                    "mismatch for budget={budget} cursor={cursor:?}"
                );
            }
        }
    }
}
