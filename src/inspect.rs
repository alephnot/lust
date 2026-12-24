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
}

#[derive(Clone, Debug)]
pub struct ReferenceInfo {
    pub kind: &'static str,
    pub name: String,
    pub target: Option<String>,
    pub owner: String,
    pub ty: String,
    pub span: Span,
}

pub struct Inspection {
    pub definitions: Vec<DefinitionInfo>,
    pub references: Vec<ReferenceInfo>,
}

pub fn inspect_program(program: &CheckedProgram) -> Inspection {
    let mut inspection = Inspection {
        definitions: Vec::new(),
        references: Vec::new(),
    };
    for struct_def in &program.structs {
        let struct_id = format!("struct/{}", struct_def.name);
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
            });
        }
    }
    for enum_def in &program.enums {
        let enum_id = format!("enum/{}", enum_def.name);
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
            });
        }
    }
    for function in &program.functions {
        let function_id = format!("function/{}", function.name);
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
        inspection.definitions.push(DefinitionInfo {
            id: function_id.clone(),
            kind: "function",
            name: function.name.clone(),
            owner: None,
            signature: Some(signature),
            span: function.span,
            name_span: Some(function.name_span),
        });
        let mut scopes = ScopeStack::default();
        scopes.push();
        for param in &function.params {
            let id = format!("{}/param/{}", function_id, param.name);
            inspection.definitions.push(DefinitionInfo {
                id: id.clone(),
                kind: "parameter",
                name: param.name.clone(),
                owner: Some(function_id.clone()),
                signature: Some(param.ty.to_string()),
                span: param.span,
                name_span: Some(param.name_span),
            });
            scopes.insert(param.name.clone(), id);
        }
        inspect_expr(&function.body, &function_id, &mut scopes, &mut inspection);
        scopes.pop();
    }

    // Type-level references. The checker records raw name occurrences with
    // exact token spans; classification against the struct/enum registries
    // happens here, and owners are derived by span containment because type
    // syntax also appears inside type definitions themselves.
    let top_level: Vec<(String, Span)> = program
        .structs
        .iter()
        .map(|struct_def| (format!("struct/{}", struct_def.name), struct_def.span))
        .chain(
            program
                .enums
                .iter()
                .map(|enum_def| (format!("enum/{}", enum_def.name), enum_def.span)),
        )
        .chain(
            program
                .functions
                .iter()
                .map(|function| (format!("function/{}", function.name), function.span)),
        )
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
    let struct_names: std::collections::HashSet<&str> = program
        .structs
        .iter()
        .map(|struct_def| struct_def.name.as_str())
        .collect();
    let enum_names: std::collections::HashSet<&str> = program
        .enums
        .iter()
        .map(|enum_def| enum_def.name.as_str())
        .collect();
    for reference in &program.type_references {
        let target = if struct_names.contains(reference.name.as_str()) {
            format!("struct/{}", reference.name)
        } else if enum_names.contains(reference.name.as_str()) {
            format!("enum/{}", reference.name)
        } else {
            // A type parameter occurrence, or a name that failed validation;
            // neither is a renameable graph target.
            continue;
        };
        inspection.references.push(ReferenceInfo {
            kind: "type",
            name: reference.name.clone(),
            target: Some(target),
            owner: owner_of(reference.span),
            ty: reference.name.clone(),
            span: reference.span,
        });
    }
    for reference in &program.member_references {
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
        });
    }
    // Macro expansion duplicates annotations and expressions at identical
    // spans; exact duplicate references carry no additional information.
    inspection.references.sort_by_key(|reference| {
        (
            reference.span.start,
            reference.span.end,
            reference.target.clone(),
        )
    });
    inspection.references.dedup_by(|a, b| {
        a.span == b.span && a.target == b.target && a.kind == b.kind && a.owner == b.owner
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
        }),
        TypedExprKind::Do(items) => {
            for item in items {
                inspect_expr(item, owner, scopes, inspection);
            }
        }
        TypedExprKind::Let { bindings, body } => {
            scopes.push();
            for binding in bindings {
                inspect_binding(binding, owner, scopes, inspection);
            }
            inspect_expr(body, owner, scopes, inspection);
            scopes.pop();
        }
        TypedExprKind::Assign { target, value } => {
            inspect_assignment_target(target, owner, scopes, inspection);
            inspect_expr(value, owner, scopes, inspection);
        }
        TypedExprKind::If {
            condition,
            then_branch,
            else_branch,
        } => {
            inspect_expr(condition, owner, scopes, inspection);
            inspect_expr(then_branch, owner, scopes, inspection);
            inspect_expr(else_branch, owner, scopes, inspection);
        }
        TypedExprKind::While { condition, body } => {
            inspect_expr(condition, owner, scopes, inspection);
            scopes.push();
            inspect_expr(body, owner, scopes, inspection);
            scopes.pop();
        }
        TypedExprKind::For {
            binding,
            mutable,
            binding_type,
            binding_span,
            iterable,
            body,
        } => {
            inspect_expr(iterable, owner, scopes, inspection);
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
            });
            scopes.insert(binding.clone(), id);
            inspect_expr(body, owner, scopes, inspection);
            scopes.pop();
        }
        TypedExprKind::Return(value) => {
            if let Some(value) = value {
                inspect_expr(value, owner, scopes, inspection);
            }
        }
        TypedExprKind::Call {
            function,
            name_span,
            args,
        } => {
            inspection.references.push(ReferenceInfo {
                kind: "call",
                name: function.clone(),
                target: Some(format!("function/{}", function)),
                owner: owner.to_owned(),
                ty: expression.ty.to_string(),
                span: *name_span,
            });
            for argument in args {
                inspect_expr(argument, owner, scopes, inspection);
            }
        }
        TypedExprKind::Binary { left, right, .. } => {
            inspect_expr(left, owner, scopes, inspection);
            inspect_expr(right, owner, scopes, inspection);
        }
        TypedExprKind::UnaryMinus(inner)
        | TypedExprKind::Not(inner)
        | TypedExprKind::Len(inner)
        | TypedExprKind::Deref(inner)
        | TypedExprKind::Clone(inner)
        | TypedExprKind::ToString(inner)
        | TypedExprKind::Assert(inner)
        | TypedExprKind::Panic(inner)
        | TypedExprKind::Sqrt(inner) => inspect_expr(inner, owner, scopes, inspection),
        TypedExprKind::Vector { elements, .. } => {
            for element in elements {
                inspect_expr(element, owner, scopes, inspection);
            }
        }
        TypedExprKind::Index { vector, index } | TypedExprKind::IndexRef { vector, index } => {
            inspect_expr(vector, owner, scopes, inspection);
            inspect_expr(index, owner, scopes, inspection);
        }
        TypedExprKind::Push { vector, value } => {
            inspect_assignment_target(vector, owner, scopes, inspection);
            inspect_expr(value, owner, scopes, inspection);
        }
        TypedExprKind::Make { fields, .. } => {
            for (_, value) in fields {
                inspect_expr(value, owner, scopes, inspection);
            }
        }
        TypedExprKind::MakeEnum { args, .. } => {
            for argument in args {
                inspect_expr(argument, owner, scopes, inspection);
            }
        }
        TypedExprKind::Match { scrutinee, arms } => {
            inspect_expr(scrutinee, owner, scopes, inspection);
            for arm in arms {
                scopes.push();
                inspect_pattern(&arm.pattern, owner, scopes, inspection);
                inspect_expr(&arm.body, owner, scopes, inspection);
                scopes.pop();
            }
        }
        TypedExprKind::Field { base, .. } => inspect_expr(base, owner, scopes, inspection),
        TypedExprKind::Ref { base, .. } => inspect_expr(base, owner, scopes, inspection),
        TypedExprKind::Cast { base, .. } => inspect_expr(base, owner, scopes, inspection),
        TypedExprKind::Format { args, .. } => {
            for argument in args {
                inspect_expr(argument, owner, scopes, inspection);
            }
        }
        TypedExprKind::Print { expr, .. } => inspect_expr(expr, owner, scopes, inspection),
        TypedExprKind::Integer(_)
        | TypedExprKind::Float(_)
        | TypedExprKind::Bool(_)
        | TypedExprKind::String(_)
        | TypedExprKind::Pass
        | TypedExprKind::Break
        | TypedExprKind::Continue => {}
    }
}

fn inspect_pattern(
    pattern: &TypedPattern,
    owner: &str,
    scopes: &mut ScopeStack,
    inspection: &mut Inspection,
) {
    match pattern {
        TypedPattern::Variant { fields, .. } => {
            for field in fields {
                inspect_pattern(field, owner, scopes, inspection);
            }
        }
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
            });
            scopes.insert(binding.name.clone(), id);
        }
        TypedPattern::Wildcard { .. } => {}
    }
}

fn inspect_binding(
    binding: &TypedBinding,
    owner: &str,
    scopes: &mut ScopeStack,
    inspection: &mut Inspection,
) {
    inspect_expr(&binding.value, owner, scopes, inspection);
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
    });
    scopes.insert(binding.name.clone(), id);
}

fn inspect_assignment_target(
    target: &TypedExpr,
    owner: &str,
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
        }),
        TypedExprKind::Deref(inner) => inspect_expr(inner, owner, scopes, inspection),
        TypedExprKind::Field { base, .. } => {
            inspect_assignment_target(base, owner, scopes, inspection)
        }
        TypedExprKind::Index { vector, index } => {
            inspect_assignment_target(vector, owner, scopes, inspection);
            inspect_expr(index, owner, scopes, inspection);
        }
        _ => inspect_expr(target, owner, scopes, inspection),
    }
}

pub fn inspection_json(source: &SourceFile, inspection: &Inspection) -> Value {
    json!({
        "definitions": inspection.definitions.iter().map(|definition| {
            json!({
                "id": definition.id,
                "kind": definition.kind,
                "name": definition.name,
                "owner": definition.owner,
                "signature": definition.signature,
                "span": span_json(source, definition.span),
                "nameSpan": definition.name_span.map(|span| span_json(source, span)),
            })
        }).collect::<Vec<_>>(),
        "references": inspection.references.iter().map(|reference| {
            json!({
                "kind": reference.kind,
                "name": reference.name,
                "target": reference.target,
                "owner": reference.owner,
                "type": reference.ty,
                "span": span_json(source, reference.span),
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
