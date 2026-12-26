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
    let mut inspection = Inspection {
        definitions: Vec::new(),
        references: Vec::new(),
    };
    let root = &program.root_module;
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
        }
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
        let (function_id, def_name, signature) =
            if let Some((base_name, _)) = &function.overload_group {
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
                kind: "function",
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
        let impl_id = format!("impl/{}/{}", impl_def.trait_name, impl_def.type_name);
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
    let top_level: Vec<(String, Span)> = program
        .structs
        .iter()
        .map(|struct_def| {
            (
                format!(
                    "struct/{}",
                    qualified(root, &struct_def.module, &struct_def.name)
                ),
                struct_def.span,
            )
        })
        .chain(
            program
                .enums
                .iter()
                .filter(|enum_def| !is_prelude_type(&enum_def.name))
                .map(|enum_def| {
                    (
                        format!("enum/{}", qualified(root, &enum_def.module, &enum_def.name)),
                        enum_def.span,
                    )
                }),
        )
        .chain(program.functions.iter().map(|function| {
            (
                format!(
                    "function/{}",
                    qualified(root, &function.module, &function.name)
                ),
                function.span,
            )
        }))
        .collect();
    let owner_of = |span: Span| {
        top_level
            .iter()
            .find(|(_, definition_span)| {
                definition_span.start <= span.start && span.end <= definition_span.end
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
    for reference in &program.type_references {
        let target = if struct_names.contains(&reference.name) {
            format!("struct/{}", reference.name)
        } else if enum_names.contains(&reference.name) {
            format!("enum/{}", reference.name)
        } else {
            // A type parameter occurrence, compiler prelude type, or a name
            // that failed validation; none is a renameable graph target.
            continue;
        };
        inspection.references.push(ReferenceInfo {
            kind: "type",
            name: reference.name.clone(),
            target: Some(target),
            owner: owner_of(reference.span),
            ty: reference.name.clone(),
            span: reference.span,
            file: file_of(&reference.module),
        });
    }
    for reference in &program.member_references {
        if is_prelude_type(&reference.owner_type) {
            continue;
        }
        let (kind, target) = match reference.kind {
            MemberReferenceKind::Field => (
                "field",
                format!("struct/{}/field/{}", reference.owner_type, reference.name),
            ),
            MemberReferenceKind::Variant => (
                "variant",
                format!("enum/{}/variant/{}", reference.owner_type, reference.name),
            ),
        };
        inspection.references.push(ReferenceInfo {
            kind,
            name: reference.name.clone(),
            target: Some(target),
            owner: owner_of(reference.span),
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
        TypedExprKind::FnValue { function, .. } => inspection.references.push(ReferenceInfo {
            kind: "fn-value",
            name: function.rsplit('/').next().unwrap_or(function).to_owned(),
            target: Some(format!("function/{}", function)),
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
        TypedExprKind::Try { operand, .. } => {
            inspect_expr(operand, owner, file, scopes, inspection);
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
        TypedExprKind::ThreadJoin(handle) => {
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
        TypedExprKind::Make { fields, .. } => {
            for (_, value) in fields {
                inspect_expr(value, owner, file, scopes, inspection);
            }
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
    let source_of = |file: &str| files.get(file).unwrap_or(source);
    json!({
        "definitions": inspection.definitions.iter().map(|definition| {
            let item_source = source_of(&definition.file);
            json!({
                "id": definition.id,
                "kind": definition.kind,
                "name": definition.name,
                "owner": definition.owner,
                "signature": definition.signature,
                "span": span_json(item_source, definition.span),
                "nameSpan": definition.name_span.map(|span| span_json(item_source, span)),
            })
        }).collect::<Vec<_>>(),
        "references": inspection.references.iter().map(|reference| {
            json!({
                "kind": reference.kind,
                "name": reference.name,
                "target": reference.target,
                "owner": reference.owner,
                "type": reference.ty,
                "span": span_json(source_of(&reference.file), reference.span),
            })
        }).collect::<Vec<_>>(),
    })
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
