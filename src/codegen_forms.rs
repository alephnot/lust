use super::*;

impl Emitter {
    pub(super) fn emit_pattern_with_renames(
        &mut self,
        pattern: &TypedPattern,
        renames: &mut HashMap<String, String>,
    ) {
        match pattern {
            TypedPattern::Variant {
                enum_name,
                variant,
                fields,
                named_fields,
                rest,
                ..
            } => {
                self.write(&format!(
                    "{}::{}",
                    rust_type_path(enum_name),
                    rust_type_ident(variant)
                ));
                if !named_fields.is_empty() || *rest {
                    self.write(" { ");
                    for (index, (field_name, field)) in
                        named_fields.iter().zip(fields.iter()).enumerate()
                    {
                        if index > 0 {
                            self.write(", ");
                        }
                        self.write(&format!("{}: ", rust_value_ident(field_name)));
                        self.emit_pattern_with_renames(field, renames);
                    }
                    if *rest {
                        if !named_fields.is_empty() {
                            self.write(", ");
                        }
                        self.write("..");
                    }
                    self.write(" }");
                } else if !fields.is_empty() {
                    self.write("(");
                    for (index, field) in fields.iter().enumerate() {
                        if index > 0 {
                            self.write(", ");
                        }
                        self.emit_pattern_with_renames(field, renames);
                    }
                    self.write(")");
                }
            }
            TypedPattern::Struct {
                struct_name,
                fields,
                rest,
                ..
            } => {
                self.write(&format!("{} {{ ", rust_type_path(struct_name)));
                for (index, (name, pat)) in fields.iter().enumerate() {
                    if index > 0 {
                        self.write(", ");
                    }
                    self.write(&format!("{}: ", rust_value_ident(name)));
                    self.emit_pattern_with_renames(pat, renames);
                }
                if *rest {
                    if !fields.is_empty() {
                        self.write(", ");
                    }
                    self.write("..");
                }
                self.write(" }");
            }
            TypedPattern::Tuple { elements, .. } => {
                self.write("(");
                for (index, elem) in elements.iter().enumerate() {
                    if index > 0 {
                        self.write(", ");
                    }
                    self.emit_pattern_with_renames(elem, renames);
                }
                self.write(")");
            }
            TypedPattern::Array { elements, .. } => {
                self.write("[");
                for (index, elem) in elements.iter().enumerate() {
                    if index > 0 {
                        self.write(", ");
                    }
                    self.emit_pattern_with_renames(elem, renames);
                }
                self.write("]");
            }
            TypedPattern::Range {
                start,
                end,
                inclusive,
                ..
            } => {
                let emit_lit = |this: &mut Self, v: &crate::typed::LiteralPatternValue| match v {
                    crate::typed::LiteralPatternValue::Integer(raw) => this.write(raw),
                    crate::typed::LiteralPatternValue::Char(ch) => {
                        this.write(&crate::codegen::emit_char_literal(*ch))
                    }
                    crate::typed::LiteralPatternValue::Bool(flag) => this.write(&flag.to_string()),
                    crate::typed::LiteralPatternValue::String(text) => {
                        this.write(&crate::ast::escape_string(text))
                    }
                };
                emit_lit(self, start);
                self.write(if *inclusive { "..=" } else { ".." });
                emit_lit(self, end);
            }
            TypedPattern::Binding(binding) => {
                let ident = if let Some(existing) = renames.get(&binding.name) {
                    self.var_rust_names.insert(binding.var_id, existing.clone());
                    existing.clone()
                } else {
                    let chosen = self.alloc_binding_ident(binding.var_id, &binding.name);
                    renames.insert(binding.name.clone(), chosen.clone());
                    chosen
                };
                self.write_spanned(&ident, binding.span);
            }
            TypedPattern::Wildcard { .. } => self.write("_"),
            TypedPattern::Literal { value, .. } => match value {
                crate::typed::LiteralPatternValue::Integer(literal) => self.write(literal),
                crate::typed::LiteralPatternValue::String(literal) => {
                    self.write(&crate::ast::escape_string(literal))
                }
                crate::typed::LiteralPatternValue::Bool(value) => self.write(&value.to_string()),
                crate::typed::LiteralPatternValue::Char(value) => {
                    self.write(&crate::codegen::emit_char_literal(*value))
                }
            },
            TypedPattern::Or { patterns, .. } => {
                for (index, alternative) in patterns.iter().enumerate() {
                    if index > 0 {
                        self.write(" | ");
                    }
                    self.emit_pattern_with_renames(alternative, renames);
                }
            }
        }
    }

    pub(super) fn emit_do(&mut self, items: &[TypedExpr]) {
        if items.is_empty() {
            self.write("()");
            return;
        }
        self.write("{\n");
        self.indent += 1;
        for (index, item) in items.iter().enumerate() {
            self.write_indent();
            self.emit_expr(item);
            if index + 1 != items.len() {
                self.write(";");
            }
            self.write("\n");
        }
        self.indent -= 1;
        self.write_indent();
        self.write("}");
    }

    pub(super) fn emit_let(&mut self, bindings: &[TypedBinding], body: &TypedExpr) {
        self.write("{\n");
        self.indent += 1;
        self.local_renames.push(HashMap::new());
        for binding in bindings {
            let binding_ident = self.alloc_binding_ident(binding.var_id, &binding.name);
            self.write_indent();
            self.write("let ");
            if binding.mutable {
                self.write("mut ");
            }
            self.write_spanned(&binding_ident, binding.name_span);
            // `impl Trait` is invalid in let bindings: closure-typed
            // annotations are checking-only and rustc infers the concrete
            // closure type, which is always self-sufficient because closure
            // literals carry fully annotated parameters and return types.
            if !matches!(
                binding.ty,
                Type::Fn { .. } | Type::Iter(_) | Type::Future(_)
            ) {
                self.write(": ");
                self.write_spanned(&binding.ty.rust_name(), binding.type_span);
            }
            self.write(" = ");
            self.emit_expr(&binding.value);
            self.write(";\n");
            if let Some(scope) = self.local_renames.last_mut() {
                scope.insert(binding.name.clone(), binding_ident);
            }
        }
        self.write_indent();
        self.emit_expr(body);
        self.write("\n");
        self.local_renames.pop();
        self.indent -= 1;
        self.write_indent();
        self.write("}");
    }

    pub(super) fn alloc_binding_ident(&mut self, var_id: usize, name: &str) -> String {
        if self.protected_var_names.contains_key(name) {
            let fresh = format!(
                "__lust_sh_{}_{}",
                self.shadow_counter,
                rust_value_ident(name)
            );
            self.shadow_counter += 1;
            self.var_rust_names.insert(var_id, fresh.clone());
            fresh
        } else {
            rust_value_ident(name)
        }
    }

    pub(super) fn emit_prop(&mut self, op: crate::typed::PropOp, args: &[TypedExpr]) {
        use crate::typed::PropOp as P;
        self.prop_helper_used = true;
        let emit_str_ref = |this: &mut Self, expr: &TypedExpr| {
            let s = expr.ty.strip_lifetimes();
            if matches!(s, crate::types::Type::Str) {
                this.emit_expr(expr);
            } else if let crate::types::Type::Ref { inner, .. } = &s
                && matches!(inner.as_ref(), crate::types::Type::Str)
            {
                this.write("(*");
                this.emit_expr(expr);
                this.write(")");
            } else if matches!(s, crate::types::Type::Ref { .. }) {
                this.emit_expr(expr);
                this.write(".as_str()");
            } else {
                this.write("&");
                this.emit_expr(expr);
            }
        };
        match op {
            P::Check => {
                self.write("crate::__lust_prop_check(");
                emit_str_ref(self, &args[0]);
                self.write(", (");
                self.emit_expr(&args[1]);
                self.write(") as u64, ");
                self.emit_expr(&args[2]);
                self.write(")");
            }
            P::Int => {
                self.write("crate::__lust_prop_int(");
                self.emit_expr(&args[0]);
                self.write(", (");
                self.emit_expr(&args[1]);
                self.write(") as i64, (");
                self.emit_expr(&args[2]);
                self.write(") as i64)");
            }
            P::Bool => {
                self.write("crate::__lust_prop_bool(");
                self.emit_expr(&args[0]);
                self.write(")");
            }
            P::String => {
                self.write("crate::__lust_prop_string(");
                self.emit_expr(&args[0]);
                self.write(", (");
                self.emit_expr(&args[1]);
                self.write(") as usize)");
            }
        }
    }

    pub(super) fn emit_persistent(&mut self, op: crate::typed::PersistentOp, args: &[TypedExpr]) {
        use crate::typed::PersistentOp as P;
        let emit_ref = |this: &mut Self, expr: &TypedExpr| {
            if matches!(expr.ty.strip_lifetimes(), crate::types::Type::Ref { .. }) {
                this.emit_expr(expr);
            } else {
                this.write("&");
                this.emit_expr(expr);
            }
        };
        let emit_key_ref = |this: &mut Self, expr: &TypedExpr| {
            let s = expr.ty.strip_lifetimes();
            if matches!(s, crate::types::Type::Ref { .. }) {
                this.emit_expr(expr);
            } else {
                this.write("&");
                this.emit_expr(expr);
            }
        };
        match op {
            P::PListNew => {
                if args.is_empty() {
                    self.write("crate::LustPList::empty()");
                } else {
                    self.write("crate::LustPList::from_vec(vec![");
                    for (i, a) in args.iter().enumerate() {
                        if i > 0 {
                            self.write(", ");
                        }
                        self.emit_expr(a);
                    }
                    self.write("])");
                }
            }
            P::PListCons => {
                self.write("crate::LustPList::cons(");
                self.emit_expr(&args[0]);
                self.write(", ");
                emit_ref(self, &args[1]);
                self.write(")");
            }
            P::PListHead => {
                self.write("crate::LustPList::head(");
                emit_ref(self, &args[0]);
                self.write(")");
            }
            P::PListTail => {
                self.write("crate::LustPList::tail(");
                emit_ref(self, &args[0]);
                self.write(")");
            }
            P::PListEmpty => {
                self.write("crate::LustPList::is_empty(");
                emit_ref(self, &args[0]);
                self.write(")");
            }
            P::PListLen => {
                self.write("crate::LustPList::len(");
                emit_ref(self, &args[0]);
                self.write(")");
            }
            P::PListToVec => {
                self.write("crate::LustPList::to_vec(");
                emit_ref(self, &args[0]);
                self.write(")");
            }
            P::PVecNew => {
                if args.is_empty() {
                    self.write("crate::LustPVec::empty()");
                } else {
                    self.write("crate::LustPVec::from_vec(vec![");
                    for (i, a) in args.iter().enumerate() {
                        if i > 0 {
                            self.write(", ");
                        }
                        self.emit_expr(a);
                    }
                    self.write("])");
                }
            }
            P::PVecPush => {
                self.write("crate::LustPVec::push(");
                emit_ref(self, &args[0]);
                self.write(", ");
                self.emit_expr(&args[1]);
                self.write(")");
            }
            P::PVecPop => {
                self.write("crate::LustPVec::pop(");
                emit_ref(self, &args[0]);
                self.write(")");
            }
            P::PVecGet => {
                self.write("crate::LustPVec::get(");
                emit_ref(self, &args[0]);
                self.write(", (");
                self.emit_expr(&args[1]);
                self.write(") as usize)");
            }
            P::PVecSet => {
                self.write("crate::LustPVec::set(");
                emit_ref(self, &args[0]);
                self.write(", (");
                self.emit_expr(&args[1]);
                self.write(") as usize, ");
                self.emit_expr(&args[2]);
                self.write(")");
            }
            P::PVecLen => {
                self.write("crate::LustPVec::len(");
                emit_ref(self, &args[0]);
                self.write(")");
            }
            P::PVecEmpty => {
                self.write("crate::LustPVec::is_empty(");
                emit_ref(self, &args[0]);
                self.write(")");
            }
            P::PVecToVec => {
                self.write("crate::LustPVec::to_vec(");
                emit_ref(self, &args[0]);
                self.write(")");
            }
            P::PMapNew => self.write("crate::LustPMap::empty()"),
            P::PMapInsert => {
                self.write("crate::LustPMap::insert(");
                emit_ref(self, &args[0]);
                self.write(", ");
                self.emit_expr(&args[1]);
                self.write(", ");
                self.emit_expr(&args[2]);
                self.write(")");
            }
            P::PMapRemove => {
                self.write("crate::LustPMap::remove(");
                emit_ref(self, &args[0]);
                self.write(", ");
                emit_key_ref(self, &args[1]);
                self.write(")");
            }
            P::PMapGet => {
                self.write("crate::LustPMap::get(");
                emit_ref(self, &args[0]);
                self.write(", ");
                emit_key_ref(self, &args[1]);
                self.write(")");
            }
            P::PMapContains => {
                self.write("crate::LustPMap::contains_key(");
                emit_ref(self, &args[0]);
                self.write(", ");
                emit_key_ref(self, &args[1]);
                self.write(")");
            }
            P::PMapLen => {
                self.write("crate::LustPMap::len(");
                emit_ref(self, &args[0]);
                self.write(")");
            }
            P::PMapKeys => {
                self.write("crate::LustPMap::keys(");
                emit_ref(self, &args[0]);
                self.write(")");
            }
            P::PMapEntries => {
                self.write("crate::LustPMap::entries(");
                emit_ref(self, &args[0]);
                self.write(")");
            }
            P::PSetNew => self.write("crate::LustPSet::empty()"),
            P::PSetInsert => {
                self.write("crate::LustPSet::insert(");
                emit_ref(self, &args[0]);
                self.write(", ");
                self.emit_expr(&args[1]);
                self.write(")");
            }
            P::PSetRemove => {
                self.write("crate::LustPSet::remove(");
                emit_ref(self, &args[0]);
                self.write(", ");
                emit_key_ref(self, &args[1]);
                self.write(")");
            }
            P::PSetContains => {
                self.write("crate::LustPSet::contains(");
                emit_ref(self, &args[0]);
                self.write(", ");
                emit_key_ref(self, &args[1]);
                self.write(")");
            }
            P::PSetLen => {
                self.write("crate::LustPSet::len(");
                emit_ref(self, &args[0]);
                self.write(")");
            }
            P::PSetToVec => {
                self.write("crate::LustPSet::to_vec(");
                emit_ref(self, &args[0]);
                self.write(")");
            }
        }
    }

    pub(super) fn emit_sexpr_template(&mut self, tmpl: &crate::typed::SExprTemplate) {
        use crate::typed::{SExprTemplate as T, SExprTemplateItem as I};
        match tmpl {
            T::Sym(s) => {
                self.write("crate::LustSExpr::Sym(");
                self.write(&escape_string(s));
                self.write(".to_owned())");
            }
            T::Int(n) => self.write(&format!("crate::LustSExpr::Int({}i64)", n)),
            T::Float(v) => {
                let mut lit = format!("{}", v);
                if !lit.contains(['.', 'e', 'E']) {
                    lit.push_str(".0");
                }
                self.write(&format!("crate::LustSExpr::Float({}f64)", lit));
            }
            T::Str(s) => {
                self.write("crate::LustSExpr::Str(");
                self.write(&escape_string(s));
                self.write(".to_owned())");
            }
            T::Bool(b) => self.write(&format!("crate::LustSExpr::Bool({})", b)),
            T::Char(c) => {
                self.write("crate::LustSExpr::Char(");
                self.write(&emit_char_literal(*c));
                self.write(")");
            }
            T::List(items) => {
                if items.is_empty() {
                    self.write("crate::LustSExpr::List(Vec::new())");
                    return;
                }
                let has_splice = items.iter().any(|i| matches!(i, I::Splice(_)));
                if !has_splice {
                    self.write("crate::LustSExpr::List(vec![");
                    for (idx, item) in items.iter().enumerate() {
                        if idx > 0 {
                            self.write(", ");
                        }
                        match item {
                            I::Item(sub) => self.emit_sexpr_template(sub),
                            I::Unquote(expr) => {
                                if matches!(
                                    expr.ty.strip_lifetimes(),
                                    crate::types::Type::Ref { .. }
                                ) {
                                    self.write("(");
                                    self.emit_expr(expr);
                                    self.write(").clone()");
                                } else {
                                    self.emit_expr(expr);
                                }
                            }
                            I::Splice(_) => unreachable!(),
                        }
                    }
                    self.write("])");
                } else {
                    self.write("{ let mut __lust_sx: Vec<crate::LustSExpr> = Vec::new(); ");
                    for item in items {
                        match item {
                            I::Item(sub) => {
                                self.write("__lust_sx.push(");
                                self.emit_sexpr_template(sub);
                                self.write("); ");
                            }
                            I::Unquote(expr) => {
                                self.write("__lust_sx.push(");
                                if matches!(
                                    expr.ty.strip_lifetimes(),
                                    crate::types::Type::Ref { .. }
                                ) {
                                    self.write("(");
                                    self.emit_expr(expr);
                                    self.write(").clone()");
                                } else {
                                    self.emit_expr(expr);
                                }
                                self.write("); ");
                            }
                            I::Splice(expr) => {
                                if matches!(
                                    expr.ty.strip_lifetimes(),
                                    crate::types::Type::Ref { .. }
                                ) {
                                    self.write("__lust_sx.extend((");
                                    self.emit_expr(expr);
                                    self.write(").iter().cloned()); ");
                                } else {
                                    self.write("__lust_sx.extend(");
                                    self.emit_expr(expr);
                                    self.write("); ");
                                }
                            }
                        }
                    }
                    self.write("crate::LustSExpr::List(__lust_sx) }");
                }
            }
        }
    }

    pub(super) fn emit_sexpr_op(&mut self, op: crate::typed::SExprOp, args: &[TypedExpr]) {
        use crate::typed::SExprOp as S;
        let emit_str_owned = |this: &mut Self, expr: &TypedExpr| {
            let s = expr.ty.strip_lifetimes();
            if matches!(s, crate::types::Type::String) {
                this.emit_expr(expr);
            } else if matches!(s, crate::types::Type::Str) {
                this.write("(");
                this.emit_expr(expr);
                this.write(").to_owned()");
            } else if let crate::types::Type::Ref { inner, .. } = &s
                && matches!(inner.as_ref(), crate::types::Type::Str)
            {
                this.write("(*");
                this.emit_expr(expr);
                this.write(").to_owned()");
            } else {
                this.write("(");
                this.emit_expr(expr);
                this.write(").to_owned()");
            }
        };
        let emit_sx_ref = |this: &mut Self, expr: &TypedExpr| {
            if matches!(expr.ty.strip_lifetimes(), crate::types::Type::Ref { .. }) {
                this.emit_expr(expr);
            } else {
                this.write("&");
                this.emit_expr(expr);
            }
        };
        match op {
            S::Sym => {
                self.write("crate::LustSExpr::Sym(");
                emit_str_owned(self, &args[0]);
                self.write(")");
            }
            S::Str => {
                self.write("crate::LustSExpr::Str(");
                emit_str_owned(self, &args[0]);
                self.write(")");
            }
            S::Int => {
                self.write("crate::LustSExpr::Int(");
                self.emit_expr(&args[0]);
                self.write(")");
            }
            S::Float => {
                self.write("crate::LustSExpr::Float(");
                self.emit_expr(&args[0]);
                self.write(")");
            }
            S::Bool => {
                self.write("crate::LustSExpr::Bool(");
                self.emit_expr(&args[0]);
                self.write(")");
            }
            S::Char => {
                self.write("crate::LustSExpr::Char(");
                self.emit_expr(&args[0]);
                self.write(")");
            }
            S::List => {
                self.write("crate::LustSExpr::List(");
                self.emit_expr(&args[0]);
                self.write(")");
            }
            S::ToString => {
                self.write("crate::LustSExpr::to_string(");
                emit_sx_ref(self, &args[0]);
                self.write(")");
            }
            S::Tag => {
                self.write("crate::LustSExpr::tag(");
                emit_sx_ref(self, &args[0]);
                self.write(")");
            }
            S::Items => {
                self.write("crate::LustSExpr::items(");
                emit_sx_ref(self, &args[0]);
                self.write(")");
            }
        }
    }

    pub(super) fn emit_numeric_tower(
        &mut self,
        op: crate::typed::NumericTowerOp,
        args: &[TypedExpr],
    ) {
        use crate::typed::NumericTowerOp as N;
        let emit_borrowed = |this: &mut Self, expr: &TypedExpr| {
            if matches!(expr.ty.strip_lifetimes(), crate::types::Type::Ref { .. }) {
                this.emit_expr(expr);
            } else {
                this.write("&");
                this.emit_expr(expr);
            }
        };
        let emit_str_ref = |this: &mut Self, expr: &TypedExpr| {
            let s = expr.ty.strip_lifetimes();
            if matches!(s, crate::types::Type::Str) {
                this.emit_expr(expr);
            } else if let crate::types::Type::Ref { inner, .. } = &s
                && matches!(inner.as_ref(), crate::types::Type::Str)
            {
                this.write("(*");
                this.emit_expr(expr);
                this.write(")");
            } else if matches!(s, crate::types::Type::Ref { .. }) {
                this.emit_expr(expr);
                this.write(".as_str()");
            } else {
                this.write("&");
                this.emit_expr(expr);
            }
        };
        match op {
            N::BigIntFromInt => {
                self.bigint_helper_used = true;
                self.write("crate::LustBigInt::from_i128((");
                self.emit_expr(&args[0]);
                self.write(") as i128)");
            }
            N::ParseBigInt => {
                self.bigint_helper_used = true;
                self.write("crate::LustBigInt::parse(");
                emit_str_ref(self, &args[0]);
                self.write(")");
            }
            N::BigAdd | N::BigSub | N::BigMul | N::BigDiv | N::BigRem | N::BigGcd => {
                self.bigint_helper_used = true;
                let method = match op {
                    N::BigAdd => "add",
                    N::BigSub => "sub",
                    N::BigMul => "mul",
                    N::BigDiv => "div",
                    N::BigRem => "rem",
                    _ => "gcd",
                };
                self.write(&format!("crate::LustBigInt::{}(", method));
                emit_borrowed(self, &args[0]);
                self.write(", ");
                emit_borrowed(self, &args[1]);
                self.write(")");
            }
            N::BigNeg | N::BigAbs => {
                self.bigint_helper_used = true;
                let method = if matches!(op, N::BigNeg) {
                    "neg"
                } else {
                    "abs"
                };
                self.write(&format!("crate::LustBigInt::{}(", method));
                emit_borrowed(self, &args[0]);
                self.write(")");
            }
            N::BigPow => {
                self.bigint_helper_used = true;
                self.write("crate::LustBigInt::pow(");
                emit_borrowed(self, &args[0]);
                self.write(", (");
                self.emit_expr(&args[1]);
                self.write(") as u64)");
            }
            N::BigToI64 => {
                self.bigint_helper_used = true;
                self.write("crate::LustBigInt::to_i64(");
                emit_borrowed(self, &args[0]);
                self.write(")");
            }
            N::BigToString => {
                self.bigint_helper_used = true;
                self.write("crate::LustBigInt::to_string(");
                emit_borrowed(self, &args[0]);
                self.write(")");
            }
            N::RationalFromInts => {
                self.bigint_helper_used = true;
                self.rational_helper_used = true;
                self.write("crate::LustRational::new(crate::LustBigInt::from_i128((");
                self.emit_expr(&args[0]);
                self.write(") as i128), crate::LustBigInt::from_i128((");
                self.emit_expr(&args[1]);
                self.write(") as i128))");
            }
            N::RationalFromBigInts => {
                self.bigint_helper_used = true;
                self.rational_helper_used = true;
                self.write("crate::LustRational::new((");
                emit_borrowed(self, &args[0]);
                self.write(").clone(), (");
                emit_borrowed(self, &args[1]);
                self.write(").clone())");
            }
            N::RatNum | N::RatDen => {
                self.bigint_helper_used = true;
                self.rational_helper_used = true;
                let field = if matches!(op, N::RatNum) {
                    "num"
                } else {
                    "den"
                };
                self.write("(");
                emit_borrowed(self, &args[0]);
                self.write(&format!(").{}.clone()", field));
            }
            N::RatAdd | N::RatSub | N::RatMul | N::RatDiv => {
                self.bigint_helper_used = true;
                self.rational_helper_used = true;
                let method = match op {
                    N::RatAdd => "add",
                    N::RatSub => "sub",
                    N::RatMul => "mul",
                    _ => "div",
                };
                self.write(&format!("crate::LustRational::{}(", method));
                emit_borrowed(self, &args[0]);
                self.write(", ");
                emit_borrowed(self, &args[1]);
                self.write(")");
            }
            N::RatNeg | N::RatAbs => {
                self.bigint_helper_used = true;
                self.rational_helper_used = true;
                let method = if matches!(op, N::RatNeg) {
                    "neg"
                } else {
                    "abs"
                };
                self.write(&format!("crate::LustRational::{}(", method));
                emit_borrowed(self, &args[0]);
                self.write(")");
            }
            N::RatToF64 => {
                self.bigint_helper_used = true;
                self.rational_helper_used = true;
                self.write("crate::LustRational::to_f64(");
                emit_borrowed(self, &args[0]);
                self.write(")");
            }
            N::RatToString => {
                self.bigint_helper_used = true;
                self.rational_helper_used = true;
                self.write("crate::LustRational::to_string(");
                emit_borrowed(self, &args[0]);
                self.write(")");
            }
            N::ComplexNew => {
                self.complex_helper_used = true;
                self.write("crate::LustComplex { re: ");
                self.emit_expr(&args[0]);
                self.write(", im: ");
                self.emit_expr(&args[1]);
                self.write(" }");
            }
            N::CxRe | N::CxIm => {
                self.complex_helper_used = true;
                let field = if matches!(op, N::CxRe) { "re" } else { "im" };
                self.write("(");
                self.emit_expr(&args[0]);
                self.write(&format!(").{}", field));
            }
            N::CxAdd | N::CxSub | N::CxMul | N::CxDiv => {
                self.complex_helper_used = true;
                let method = match op {
                    N::CxAdd => "add",
                    N::CxSub => "sub",
                    N::CxMul => "mul",
                    _ => "div",
                };
                self.write(&format!("crate::LustComplex::{}(", method));
                self.emit_expr(&args[0]);
                self.write(", ");
                self.emit_expr(&args[1]);
                self.write(")");
            }
            N::CxNeg | N::CxConj | N::CxAbs | N::CxNorm => {
                self.complex_helper_used = true;
                let method = match op {
                    N::CxNeg => "neg",
                    N::CxConj => "conj",
                    N::CxAbs => "abs",
                    _ => "norm",
                };
                self.write(&format!("crate::LustComplex::{}(", method));
                self.emit_expr(&args[0]);
                self.write(")");
            }
            N::CxToString => {
                self.complex_helper_used = true;
                self.write("crate::LustComplex::to_string(");
                self.emit_expr(&args[0]);
                self.write(")");
            }
        }
    }

    pub(super) fn emit_variable(&mut self, name: &str) {
        if let Some(expr_text) = self.gen_slots.get(name) {
            let cloned = expr_text.clone();
            self.write(&cloned);
            return;
        }
        if let Some(renamed) = self
            .local_renames
            .iter()
            .rev()
            .find_map(|scope| scope.get(name))
        {
            let renamed = renamed.clone();
            self.write(&renamed);
            return;
        }
        if let Some((mode, ident)) = self
            .active_captures_by_name
            .get(name)
            .map(|(mode, ident)| (*mode, ident.clone()))
        {
            match mode {
                CaptureMode::ByValue | CaptureMode::ReborrowMut | CaptureMode::FnRef => {
                    self.write(&ident);
                }
                CaptureMode::SharedRef | CaptureMode::MutRef => {
                    self.write(&format!("(*{})", ident));
                }
            }
            return;
        }
        self.write(&rust_value_ident(name));
    }

    pub(super) fn emit_capture_arg(&self, cap: &LetrecCapture) -> String {
        if let Some((outer_mode, param_ident)) = self.active_captures_by_id.get(&cap.var_id) {
            return match (outer_mode, cap.mode) {
                (CaptureMode::MutRef, CaptureMode::MutRef)
                | (CaptureMode::ReborrowMut, CaptureMode::ReborrowMut) => {
                    format!("(&mut *{})", param_ident)
                }
                (CaptureMode::MutRef, CaptureMode::SharedRef)
                | (CaptureMode::MutRef, CaptureMode::FnRef) => format!("(&*{})", param_ident),
                (CaptureMode::MutRef, CaptureMode::ByValue)
                | (CaptureMode::SharedRef, CaptureMode::ByValue) => format!("(*{})", param_ident),
                (CaptureMode::SharedRef, CaptureMode::SharedRef)
                | (CaptureMode::FnRef, CaptureMode::FnRef)
                | (CaptureMode::ByValue, CaptureMode::ByValue) => param_ident.clone(),
                (CaptureMode::ByValue, CaptureMode::SharedRef)
                | (CaptureMode::ByValue, CaptureMode::FnRef) => format!("(&{})", param_ident),
                (CaptureMode::ByValue, CaptureMode::MutRef) => format!("(&mut {})", param_ident),
                (CaptureMode::ReborrowMut, CaptureMode::SharedRef) => format!("(&{})", param_ident),
                (CaptureMode::ReborrowMut, CaptureMode::MutRef) => {
                    format!("(&mut {})", param_ident)
                }
                _ => param_ident.clone(),
            };
        }
        let local_ident = self
            .var_rust_names
            .get(&cap.var_id)
            .cloned()
            .or_else(|| {
                self.local_renames.iter().rev().find_map(|scope| {
                    scope
                        .get(&cap.name)
                        .filter(|r| r.as_str() == "self")
                        .cloned()
                })
            })
            .unwrap_or_else(|| rust_value_ident(&cap.name));
        match cap.mode {
            CaptureMode::ByValue => local_ident,
            CaptureMode::SharedRef | CaptureMode::FnRef => format!("(&{})", local_ident),
            CaptureMode::MutRef => format!("(&mut {})", local_ident),
            CaptureMode::ReborrowMut => format!("(&mut *{})", local_ident),
        }
    }

    pub(super) fn emit_letrec(
        &mut self,
        letrec_id: usize,
        bindings: &[TypedLetrecBinding],
        body: &TypedExpr,
    ) {
        self.letrec_bindings.insert(letrec_id, bindings.to_vec());
        self.write("{\n");
        self.indent += 1;
        let protected = self.emit_letrec_defs(letrec_id, bindings);
        self.write_indent();
        self.emit_expr(body);
        self.write("\n");
        self.unprotect_names(protected);
        self.indent -= 1;
        self.write_indent();
        self.write("}");
    }

    pub(super) fn emit_letrec_defs(
        &mut self,
        letrec_id: usize,
        bindings: &[TypedLetrecBinding],
    ) -> Vec<String> {
        let saved_gen_done = self.gen_done_state.take();
        let out = self.emit_letrec_defs_inner(letrec_id, bindings);
        self.gen_done_state = saved_gen_done;
        out
    }

    pub(super) fn emit_letrec_defs_inner(
        &mut self,
        letrec_id: usize,
        bindings: &[TypedLetrecBinding],
    ) -> Vec<String> {
        let mut tail_adj: Vec<Vec<usize>> = vec![Vec::new(); bindings.len()];
        for (idx, binding) in bindings.iter().enumerate() {
            collect_tail_edges(
                &binding.body,
                &mut tail_adj[idx],
                &|expr| match &expr.kind {
                    TypedExprKind::LetrecCall {
                        letrec_id: target_lr,
                        binding_index,
                        ..
                    } if *target_lr == letrec_id => Some(*binding_index),
                    _ => None,
                },
            );
        }
        let sccs = find_tco_sccs(&tail_adj);
        let mut handled = vec![false; bindings.len()];
        for scc in sccs {
            if scc.len() < 2 {
                continue;
            }
            let members: Vec<(usize, &TypedLetrecBinding)> =
                scc.iter().map(|&idx| (idx, &bindings[idx])).collect();
            let member_map: HashMap<usize, (usize, &[CheckedParam])> = scc
                .iter()
                .enumerate()
                .map(|(variant_idx, &bind_idx)| {
                    (
                        bind_idx,
                        (variant_idx, bindings[bind_idx].params.as_slice()),
                    )
                })
                .collect();
            if mutual_letrec_eligible(letrec_id, &members, &member_map) {
                self.emit_mutual_letrec_group(letrec_id, &members, &member_map);
                for &idx in &scc {
                    handled[idx] = true;
                }
            }
        }
        for (idx, binding) in bindings.iter().enumerate() {
            if !handled[idx] {
                self.emit_letrec_fn(letrec_id, idx, binding);
            }
        }
        let mut protected = Vec::new();
        for binding in bindings {
            for cap in &binding.captures {
                *self
                    .protected_var_names
                    .entry(cap.name.clone())
                    .or_insert(0) += 1;
                protected.push(cap.name.clone());
            }
        }
        protected
    }

    pub(super) fn unprotect_names(&mut self, names: Vec<String>) {
        for name in names {
            if let Some(count) = self.protected_var_names.get_mut(&name) {
                *count -= 1;
                if *count == 0 {
                    self.protected_var_names.remove(&name);
                }
            }
        }
    }

    pub(super) fn emit_mutual_letrec_group(
        &mut self,
        letrec_id: usize,
        members: &[(usize, &TypedLetrecBinding)],
        member_map: &HashMap<usize, (usize, &[CheckedParam])>,
    ) {
        let id = self.tco_counter;
        self.tco_counter += 1;
        let state_enum = format!("LustTcoState{}", id);
        let dispatch_fn = format!("__lust_tco_dispatch_{}", id);
        let first = members[0].1;
        let has_explicit_lt = !first.outer_lifetimes.is_empty();
        let any_borrow = first.return_type.contains_borrow()
            || members
                .iter()
                .any(|(_, m)| m.params.iter().any(|p| p.ty.contains_borrow()))
            || first.captures.iter().any(|cap| {
                !matches!(cap.mode, CaptureMode::FnRef)
                    && (matches!(cap.mode, CaptureMode::SharedRef | CaptureMode::MutRef)
                        || cap.ty.contains_borrow())
            });
        let (lifetime, input_mode, unified_lt) = if has_explicit_lt {
            (RustLifetimeMode::Elided, RustLifetimeMode::Elided, false)
        } else if any_borrow {
            let mode = RustLifetimeMode::Unified("'__lust".to_owned());
            (mode.clone(), mode, true)
        } else {
            (RustLifetimeMode::Elided, RustLifetimeMode::Elided, false)
        };
        let param_slices: Vec<&[CheckedParam]> =
            members.iter().map(|(_, m)| m.params.as_slice()).collect();
        let (enum_generics, enum_type_args, enum_input_mode) = mutual_state_enum_signature(
            &first.outer_lifetimes,
            &first.outer_type_params,
            &param_slices,
            has_explicit_lt,
        );

        let mut dispatch_generics = generic_parts_with_lifetimes(
            &first.outer_lifetimes,
            &first.outer_type_params,
            unified_lt,
        );
        for cap in &first.captures {
            if let Some(fn_idx) = cap.fn_type_param {
                dispatch_generics.push(format!(
                    "LustLrFn{}: {}",
                    fn_idx,
                    cap.ty.rust_fn_trait_name()
                ));
            }
        }

        self.write_indent();
        self.writeln("#[allow(dead_code)]");
        self.write_indent();
        self.writeln(&format!("enum {}{} {{", state_enum, enum_generics));
        self.indent += 1;
        for (variant_idx, (_, member)) in members.iter().enumerate() {
            self.write_indent();
            self.write(&format!("S{}", variant_idx));
            if !member.params.is_empty() {
                self.write("(");
                for (p_idx, param) in member.params.iter().enumerate() {
                    if p_idx > 0 {
                        self.write(", ");
                    }
                    self.write(&param.ty.rust_name_with_lifetime(enum_input_mode.clone()));
                }
                self.write(")");
            }
            self.writeln(",");
        }
        self.indent -= 1;
        self.write_indent();
        self.writeln("}");

        self.write_indent();
        self.writeln("#[allow(dead_code)]");
        self.write_indent();
        self.write(&format!("fn {}", dispatch_fn));
        if !dispatch_generics.is_empty() {
            self.write(&format!("<{}>", dispatch_generics.join(", ")));
        }
        self.write(&format!(
            "(mut __lust_tco_state: {}{}",
            state_enum, enum_type_args
        ));
        let mut next_active_by_id = HashMap::new();
        for cap in &first.captures {
            self.write(", ");
            let param_ident = format!("__lust_lr_{}", cap.var_id);
            let rendered_ty = render_capture_param_type(cap, input_mode.clone());
            self.write(&format!("{}: {}", param_ident, rendered_ty));
            next_active_by_id.insert(cap.var_id, (cap.mode, param_ident));
        }
        self.write(") -> ");
        self.write(&first.return_type.rust_name_with_lifetime(lifetime));
        self.writeln(" {");
        self.indent += 1;
        self.write_indent();
        self.writeln("loop {");
        self.indent += 1;
        self.write_indent();
        self.writeln("match __lust_tco_state {");
        self.indent += 1;
        let saved_by_id = std::mem::replace(&mut self.active_captures_by_id, next_active_by_id);
        let saved_renames = std::mem::take(&mut self.local_renames);
        let saved_protected = std::mem::take(&mut self.protected_var_names);
        let target = TcoTarget::MutualLetrec {
            letrec_id,
            state_enum: &state_enum,
            members: member_map,
        };
        for (variant_idx, (_, member)) in members.iter().enumerate() {
            let mut arm_by_name = HashMap::new();
            for cap in &member.captures {
                if let Some(entry) = self.active_captures_by_id.get(&cap.var_id) {
                    arm_by_name.insert(cap.name.clone(), entry.clone());
                }
            }
            for param in &member.params {
                arm_by_name.remove(&param.name);
            }
            let saved_by_name = std::mem::replace(&mut self.active_captures_by_name, arm_by_name);
            self.write_indent();
            self.write(&format!("{}::S{}", state_enum, variant_idx));
            if !member.params.is_empty() {
                self.write("(");
                for (p_idx, param) in member.params.iter().enumerate() {
                    if p_idx > 0 {
                        self.write(", ");
                    }
                    self.write_spanned(&rust_value_ident(&param.name), param.name_span);
                }
                self.write(")");
            }
            self.writeln(" => {");
            self.indent += 1;
            self.emit_tco_body(&member.body, &target);
            self.indent -= 1;
            self.write_indent();
            self.writeln("}");
            self.active_captures_by_name = saved_by_name;
        }
        self.active_captures_by_id = saved_by_id;
        self.local_renames = saved_renames;
        self.protected_var_names = saved_protected;
        self.indent -= 1;
        self.write_indent();
        self.writeln("}");
        self.indent -= 1;
        self.write_indent();
        self.writeln("}");
        self.indent -= 1;
        self.write_indent();
        self.writeln("}");

        for (variant_idx, (_, member)) in members.iter().enumerate() {
            let (wrap_lt, wrap_in, wrap_unified) = letrec_lifetime_mode(member);
            let mut wrap_generics = generic_parts_with_lifetimes(
                &member.outer_lifetimes,
                &member.outer_type_params,
                wrap_unified,
            );
            for cap in &member.captures {
                if let Some(fn_idx) = cap.fn_type_param {
                    wrap_generics.push(format!(
                        "LustLrFn{}: {}",
                        fn_idx,
                        cap.ty.rust_fn_trait_name()
                    ));
                }
            }
            self.write_indent();
            self.writeln("#[allow(dead_code)]");
            self.write_indent();
            self.write("fn ");
            self.write_spanned(&rust_value_ident(&member.name), member.name_span);
            if !wrap_generics.is_empty() {
                self.write(&format!("<{}>", wrap_generics.join(", ")));
            }
            self.write("(");
            let mut first_arg = true;
            for param in &member.params {
                if !first_arg {
                    self.write(", ");
                }
                first_arg = false;
                self.write_spanned(&rust_value_ident(&param.name), param.name_span);
                self.write(": ");
                self.write_spanned(
                    &param.ty.rust_impl_fn_name_with_lifetime(wrap_in.clone()),
                    param.type_span,
                );
            }
            for cap in &member.captures {
                if !first_arg {
                    self.write(", ");
                }
                first_arg = false;
                let param_ident = format!("__lust_lr_{}", cap.var_id);
                let rendered_ty = render_capture_param_type(cap, wrap_in.clone());
                self.write(&format!("{}: {}", param_ident, rendered_ty));
            }
            self.write(") -> ");
            self.write_spanned(
                &member.return_type.rust_impl_fn_name_with_lifetime(wrap_lt),
                member.return_type_span,
            );
            self.writeln(" {");
            self.indent += 1;
            self.write_indent();
            self.write(&dispatch_fn);
            if !first.outer_type_params.is_empty() {
                let mut turbo: Vec<String> = first
                    .outer_type_params
                    .iter()
                    .map(|p| rust_type_ident(&p.name))
                    .collect();
                for cap in &first.captures {
                    if cap.fn_type_param.is_some() {
                        turbo.push("_".to_owned());
                    }
                }
                self.write(&format!("::<{}>", turbo.join(", ")));
            }
            self.write(&format!("({}::S{}", state_enum, variant_idx));
            if !member.params.is_empty() {
                self.write("(");
                for (p_idx, param) in member.params.iter().enumerate() {
                    if p_idx > 0 {
                        self.write(", ");
                    }
                    self.write(&rust_value_ident(&param.name));
                }
                self.write(")");
            }
            for cap in &first.captures {
                self.write(&format!(", __lust_lr_{}", cap.var_id));
            }
            self.writeln(")");
            self.indent -= 1;
            self.write_indent();
            self.writeln("}");
        }
    }

    pub(super) fn emit_letrec_fn(
        &mut self,
        letrec_id: usize,
        binding_index: usize,
        binding: &TypedLetrecBinding,
    ) {
        let (lifetime, input_mode, unified_lifetime) = letrec_lifetime_mode(binding);
        let self_tco = analyze_self_tco(&binding.body, &binding.params, &|expr| match &expr.kind {
            TypedExprKind::LetrecCall {
                letrec_id: target_lr,
                binding_index: target_idx,
                args,
                ..
            } if *target_lr == letrec_id && *target_idx == binding_index => Some(args.as_slice()),
            _ => None,
        });

        let mut generic_parts = generic_parts_with_lifetimes(
            &binding.outer_lifetimes,
            &binding.outer_type_params,
            unified_lifetime,
        );
        for cap in &binding.captures {
            if let Some(fn_idx) = cap.fn_type_param {
                generic_parts.push(format!(
                    "LustLrFn{}: {}",
                    fn_idx,
                    cap.ty.rust_fn_trait_name()
                ));
            }
        }

        self.write_indent();
        self.write("fn ");
        self.write_spanned(&rust_value_ident(&binding.name), binding.name_span);
        if !generic_parts.is_empty() {
            self.write(&format!("<{}>", generic_parts.join(", ")));
        }
        self.write("(");
        let mut first = true;
        for (index, param) in binding.params.iter().enumerate() {
            if !first {
                self.write(", ");
            }
            first = false;
            if self_tco.as_ref().is_some_and(|changed| changed[index]) {
                self.write("mut ");
            }
            self.write_spanned(&rust_value_ident(&param.name), param.name_span);
            self.write(": ");
            self.write_spanned(
                &param.ty.rust_impl_fn_name_with_lifetime(input_mode.clone()),
                param.type_span,
            );
        }
        let mut next_active_by_id = HashMap::new();
        let mut next_active_by_name = HashMap::new();
        for cap in &binding.captures {
            if !first {
                self.write(", ");
            }
            first = false;
            let param_ident = format!("__lust_lr_{}", cap.var_id);
            let rendered_ty = render_capture_param_type(cap, input_mode.clone());
            self.write(&format!("{}: {}", param_ident, rendered_ty));
            next_active_by_id.insert(cap.var_id, (cap.mode, param_ident.clone()));
            next_active_by_name.insert(cap.name.clone(), (cap.mode, param_ident));
        }
        // Own parameters always shadow outer captures in bare variable lookups,
        // while `next_active_by_id` keeps outer captures reachable for calls.
        for param in &binding.params {
            next_active_by_name.remove(&param.name);
        }
        self.write(") -> ");
        self.write_spanned(
            &binding
                .return_type
                .rust_impl_fn_name_with_lifetime(lifetime),
            binding.return_type_span,
        );
        self.writeln(" {");
        self.indent += 1;
        let saved_by_id = std::mem::replace(&mut self.active_captures_by_id, next_active_by_id);
        let saved_by_name =
            std::mem::replace(&mut self.active_captures_by_name, next_active_by_name);
        let saved_renames = std::mem::take(&mut self.local_renames);
        let saved_protected = std::mem::take(&mut self.protected_var_names);
        if let Some(changed) = self_tco {
            self.emit_self_tco_loop(
                &binding.body,
                &binding.params,
                &changed,
                TcoTarget::SelfLetrec {
                    letrec_id,
                    binding_index,
                    params: &binding.params,
                    changed: &changed,
                },
            );
        } else {
            self.emit_function_body(&binding.body);
        }
        self.active_captures_by_id = saved_by_id;
        self.active_captures_by_name = saved_by_name;
        self.local_renames = saved_renames;
        self.protected_var_names = saved_protected;
        self.indent -= 1;
        self.write_indent();
        self.writeln("}");
    }

    pub(super) fn emit_self_tco_loop(
        &mut self,
        body: &TypedExpr,
        params: &[CheckedParam],
        changed: &[bool],
        target: TcoTarget<'_>,
    ) {
        let mut protected = Vec::new();
        for (idx, param) in params.iter().enumerate() {
            if changed[idx] {
                *self
                    .protected_var_names
                    .entry(param.name.clone())
                    .or_insert(0) += 1;
                protected.push(param.name.clone());
            }
        }
        self.write_indent();
        self.writeln("loop {");
        self.indent += 1;
        self.emit_tco_body(body, &target);
        self.indent -= 1;
        self.write_indent();
        self.writeln("}");
        self.unprotect_names(protected);
    }

    pub(super) fn emit_tco_body(&mut self, expr: &TypedExpr, target: &TcoTarget<'_>) {
        let start = self.position();
        match &expr.kind {
            TypedExprKind::Do(items) => {
                if items.is_empty() {
                    self.write_indent();
                    self.writeln("return ();");
                } else {
                    for item in &items[..items.len() - 1] {
                        self.write_indent();
                        self.emit_expr(item);
                        self.writeln(";");
                    }
                    self.emit_tco_body(&items[items.len() - 1], target);
                }
            }
            TypedExprKind::Let { bindings, body } => {
                self.write_indent();
                self.writeln("{");
                self.indent += 1;
                self.local_renames.push(HashMap::new());
                for binding in bindings {
                    let binding_ident = self.alloc_binding_ident(binding.var_id, &binding.name);
                    self.write_indent();
                    self.write("let ");
                    if binding.mutable {
                        self.write("mut ");
                    }
                    self.write_spanned(&binding_ident, binding.name_span);
                    if !matches!(
                        binding.ty,
                        Type::Fn { .. } | Type::Iter(_) | Type::Future(_)
                    ) {
                        self.write(": ");
                        self.write_spanned(&binding.ty.rust_name(), binding.type_span);
                    }
                    self.write(" = ");
                    self.emit_expr(&binding.value);
                    self.writeln(";");
                    if let Some(scope) = self.local_renames.last_mut() {
                        scope.insert(binding.name.clone(), binding_ident);
                    }
                }
                self.emit_tco_body(body, target);
                self.local_renames.pop();
                self.indent -= 1;
                self.write_indent();
                self.writeln("}");
            }
            TypedExprKind::Letrec {
                letrec_id,
                bindings,
                body,
            } => {
                self.letrec_bindings.insert(*letrec_id, bindings.to_vec());
                self.write_indent();
                self.writeln("{");
                self.indent += 1;
                let protected = self.emit_letrec_defs(*letrec_id, bindings);
                self.emit_tco_body(body, target);
                self.unprotect_names(protected);
                self.indent -= 1;
                self.write_indent();
                self.writeln("}");
            }
            TypedExprKind::If {
                condition,
                then_branch,
                else_branch,
            } => {
                self.write_indent();
                self.write("if ");
                self.emit_expr(condition);
                self.writeln(" {");
                self.indent += 1;
                self.emit_tco_body(then_branch, target);
                self.indent -= 1;
                self.write_indent();
                self.writeln("} else {");
                self.indent += 1;
                self.emit_tco_body(else_branch, target);
                self.indent -= 1;
                self.write_indent();
                self.writeln("}");
            }
            TypedExprKind::Match { scrutinee, arms } => {
                self.write_indent();
                self.write("match ");
                {
                    let mut cur = scrutinee.ty.strip_lifetimes();
                    let mut has_rc = false;
                    let mut derefs = 0usize;
                    loop {
                        match cur {
                            Type::Ref { inner, .. } => {
                                derefs += 1;
                                cur = *inner;
                            }
                            Type::Rc(inner) => {
                                has_rc = true;
                                derefs += 1;
                                cur = *inner;
                            }
                            _ => break,
                        }
                    }
                    if has_rc {
                        self.write(&format!("(&{}", "*".repeat(derefs)));
                        self.emit_expr(scrutinee);
                        self.write(")");
                    } else {
                        self.emit_expr(scrutinee);
                    }
                }
                self.writeln(" {");
                self.indent += 1;
                for arm in arms {
                    self.write_indent();
                    let mut pat_renames = HashMap::new();
                    self.emit_pattern_with_renames(&arm.pattern, &mut pat_renames);
                    self.local_renames.push(pat_renames);
                    if let Some(guard) = &arm.guard {
                        self.write(" if ");
                        self.emit_expr(guard);
                    }
                    self.writeln(" => {");
                    self.indent += 1;
                    self.emit_tco_body(&arm.body, target);
                    self.indent -= 1;
                    self.write_indent();
                    self.writeln("},");
                    self.local_renames.pop();
                }
                self.indent -= 1;
                self.write_indent();
                self.writeln("}");
            }
            TypedExprKind::Return(Some(inner)) => {
                self.emit_tco_body(inner, target);
            }
            TypedExprKind::Return(None) => {
                self.write_indent();
                self.writeln("return;");
            }
            _ => {
                if self.try_emit_tco_jump(expr, target) {
                    self.record(start, expr.span);
                    return;
                }
                self.write_indent();
                if matches!(expr.ty, Type::Never) {
                    self.emit_expr(expr);
                    self.writeln(";");
                } else {
                    self.write("return ");
                    self.emit_expr(expr);
                    self.writeln(";");
                }
            }
        }
        self.record(start, expr.span);
    }

    pub(super) fn try_emit_tco_jump(&mut self, expr: &TypedExpr, target: &TcoTarget<'_>) -> bool {
        match (target, &expr.kind) {
            (
                TcoTarget::SelfTopLevel {
                    fn_key,
                    params,
                    changed,
                },
                TypedExprKind::Call {
                    function,
                    args,
                    through_trait: None,
                    ..
                },
            ) if function == fn_key => {
                self.emit_self_tco_jump(params, changed, args);
                true
            }
            (
                TcoTarget::SelfLetrec {
                    letrec_id,
                    binding_index,
                    params,
                    changed,
                },
                TypedExprKind::LetrecCall {
                    letrec_id: call_lr,
                    binding_index: call_idx,
                    args,
                    ..
                },
            ) if call_lr == letrec_id && call_idx == binding_index => {
                self.emit_self_tco_jump(params, changed, args);
                true
            }
            (
                TcoTarget::MutualTopLevel {
                    state_enum,
                    members,
                },
                TypedExprKind::Call {
                    function,
                    args,
                    through_trait: None,
                    ..
                },
            ) => {
                if let Some(&(variant_idx, _)) = members.get(function) {
                    self.emit_mutual_tco_jump(state_enum, variant_idx, args);
                    true
                } else {
                    false
                }
            }
            (
                TcoTarget::MutualLetrec {
                    letrec_id,
                    state_enum,
                    members,
                },
                TypedExprKind::LetrecCall {
                    letrec_id: call_lr,
                    binding_index: call_idx,
                    args,
                    ..
                },
            ) if call_lr == letrec_id => {
                if let Some(&(variant_idx, _)) = members.get(call_idx) {
                    self.emit_mutual_tco_jump(state_enum, variant_idx, args);
                    true
                } else {
                    false
                }
            }
            _ => false,
        }
    }

    pub(super) fn emit_self_tco_jump(
        &mut self,
        params: &[CheckedParam],
        changed: &[bool],
        args: &[TypedExpr],
    ) {
        let updates: Vec<(usize, &TypedExpr)> = params
            .iter()
            .zip(args.iter())
            .enumerate()
            .filter(|(idx, (param, arg))| {
                let shadowed = self
                    .local_renames
                    .iter()
                    .any(|scope| scope.contains_key(&param.name));
                changed[*idx]
                    && (shadowed
                        || !matches!(&arg.kind, TypedExprKind::Variable(name) if name == &param.name))
            })
            .map(|(idx, (_, arg))| (idx, arg))
            .collect();
        if updates.is_empty() {
            self.write_indent();
            self.writeln("continue;");
            return;
        }
        self.write_indent();
        if updates.len() == 1 {
            self.write("let __lust_tco_0 = ");
            self.emit_expr(updates[0].1);
            self.writeln(";");
            self.write_indent();
            self.writeln(&format!(
                "{} = __lust_tco_0;",
                rust_value_ident(&params[updates[0].0].name)
            ));
        } else {
            let names: Vec<String> = (0..updates.len())
                .map(|i| format!("__lust_tco_{}", i))
                .collect();
            self.write(&format!("let ({}) = (", names.join(", ")));
            for (i, (_, arg)) in updates.iter().enumerate() {
                if i > 0 {
                    self.write(", ");
                }
                self.emit_expr(arg);
            }
            self.writeln(");");
            for (i, (param_idx, _)) in updates.iter().enumerate() {
                self.write_indent();
                self.writeln(&format!(
                    "{} = {};",
                    rust_value_ident(&params[*param_idx].name),
                    names[i]
                ));
            }
        }
        self.write_indent();
        self.writeln("continue;");
    }

    pub(super) fn emit_mutual_tco_jump(
        &mut self,
        state_enum: &str,
        variant_idx: usize,
        args: &[TypedExpr],
    ) {
        self.write_indent();
        self.write(&format!(
            "__lust_tco_state = {}::S{}",
            state_enum, variant_idx
        ));
        if !args.is_empty() {
            self.write("(");
            for (i, arg) in args.iter().enumerate() {
                if i > 0 {
                    self.write(", ");
                }
                self.emit_expr(arg);
            }
            self.write(")");
        }
        self.writeln(";");
        self.write_indent();
        self.writeln("continue;");
    }

    pub(super) fn emit_letrec_call(
        &mut self,
        letrec_id: usize,
        binding_index: usize,
        name: &str,
        name_span: Span,
        args: &[TypedExpr],
    ) {
        self.write_spanned(&rust_value_ident(name), name_span);
        let target = self
            .letrec_bindings
            .get(&letrec_id)
            .and_then(|bindings| bindings.get(binding_index))
            .cloned();
        if let Some(target) = &target
            && !target.outer_type_params.is_empty()
        {
            let mut turbo: Vec<String> = target
                .outer_type_params
                .iter()
                .map(|param| rust_type_ident(&param.name))
                .collect();
            for cap in &target.captures {
                if cap.fn_type_param.is_some() {
                    turbo.push("_".to_owned());
                }
            }
            self.write(&format!("::<{}>", turbo.join(", ")));
        }
        self.write("(");
        let mut first = true;
        for arg in args {
            if !first {
                self.write(", ");
            }
            first = false;
            self.emit_expr(arg);
        }
        if let Some(target) = &target {
            for cap in &target.captures {
                if !first {
                    self.write(", ");
                }
                first = false;
                let rendered = self.emit_capture_arg(cap);
                self.write(&rendered);
            }
        }
        self.write(")");
    }

    pub(super) fn emit_expression_block(&mut self, expression: &TypedExpr) {
        self.write("{\n");
        self.indent += 1;
        self.write_indent();
        self.emit_expr(expression);
        self.write("\n");
        self.indent -= 1;
        self.write_indent();
        self.write("}");
    }
}
