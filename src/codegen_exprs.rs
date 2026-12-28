use super::*;

impl Emitter {
    /// Register a concrete higher-ranked closure boxing helper. rustc often
    /// cannot infer HRTB closure signatures through a direct Box::new + cast,
    /// while a generic function bound guides the same inference correctly.
    pub(super) fn box_helper_name(&mut self, ty: &Type) -> Option<String> {
        let needs_hrtb_guidance = match ty {
            Type::Fn { ret, .. } => ret.contains_borrow(),
            _ => false,
        };
        if !needs_hrtb_guidance {
            return None;
        }
        let mut type_params = Vec::new();
        crate::types::type_param_names(ty, &mut type_params);
        if type_params.iter().any(|param| param == "Self") {
            return None;
        }
        let index = match self.box_helpers.iter().position(|existing| existing == ty) {
            Some(index) => index,
            None => {
                self.box_helpers.push(ty.clone());
                self.box_helpers.len() - 1
            }
        };
        Some(format!("__lust_box_fn{}", index))
    }

    pub(super) fn position(&self) -> usize {
        self.output.len()
    }

    pub(super) fn write(&mut self, text: &str) {
        self.output.push_str(text);
    }

    pub(super) fn writeln(&mut self, text: &str) {
        self.output.push_str(text);
        self.output.push('\n');
    }

    pub(super) fn write_indent(&mut self) {
        for _ in 0..self.indent {
            self.output.push_str("    ");
        }
    }

    pub(super) fn record(&mut self, start: usize, span: Span) {
        let end = self.position();
        if end > start {
            let expansion_stack = self
                .expansion_indices
                .get(&self.current_file)
                .and_then(|index| index.get(&(span.start, span.end)))
                .cloned()
                .unwrap_or_default();
            self.segments.push(SourceSegment {
                rust_start: start,
                rust_end: end,
                source_span: span,
                file: self.current_file.clone(),
                expansion_stack,
            });
        }
    }

    pub(super) fn write_spanned(&mut self, text: &str, span: Span) {
        let start = self.position();
        self.write(text);
        self.record(start, span);
    }

    pub(super) fn emit_function_body(&mut self, body: &TypedExpr) {
        let items = match &body.kind {
            TypedExprKind::Do(items) => items.clone(),
            _ => vec![body.clone()],
        };
        for (index, item) in items.iter().enumerate() {
            self.write_indent();
            self.emit_expr(item);
            if index + 1 != items.len() {
                self.write(";");
            }
            self.write("\n");
        }
        if items.is_empty() {
            self.write_indent();
            self.write("()\n");
        }
    }

    /// Emit a non-receiver string operand. Owned strings need an explicit
    /// borrow at Pattern/AsRef/&str positions; str and reference operands
    /// are already borrowed, and std's forwarding impls accept `&&str`
    /// uniformly, so no other case needs adjustment.
    pub(super) fn emit_string_operand(&mut self, arg: &TypedExpr) {
        if matches!(arg.ty, crate::types::Type::String) {
            self.write("(&");
            self.emit_expr(arg);
            self.write(")");
        } else {
            self.emit_expr(arg);
        }
    }

    /// Emit a standard-library builtin. String receivers emit as method
    /// calls, which auto-borrow in Rust — operands are never consumed.
    /// Text-constructing results are owned; `slice` borrows without copying. I/O and parsing operations bind borrowed operands
    /// into temporaries so they evaluate once and can appear in error text.
    pub(super) fn emit_builtin(&mut self, op: crate::typed::BuiltinOp, args: &[TypedExpr]) {
        use crate::typed::BuiltinOp::*;
        match op {
            Lines | Split | SplitWhitespace => {
                self.write("(");
                self.emit_expr(&args[0]);
                self.write(").");
                if op == Split {
                    self.write("split(");
                    self.emit_string_operand(&args[1]);
                    self.write(")");
                } else if op == SplitWhitespace {
                    self.write("split_whitespace()");
                } else {
                    self.write("lines()");
                }
                self.write(".map(|piece| piece.to_string()).collect::<Vec<String>>()");
            }
            Join => {
                self.write("(");
                self.emit_expr(&args[0]);
                self.write(").join(");
                self.emit_string_operand(&args[1]);
                self.write(")");
            }
            Trim => {
                self.write("(");
                self.emit_expr(&args[0]);
                self.write(").trim().to_string()");
            }
            Replace => {
                self.write("(");
                self.emit_expr(&args[0]);
                self.write(").replace(");
                self.emit_string_operand(&args[1]);
                self.write(", ");
                self.emit_string_operand(&args[2]);
                self.write(")");
            }
            Contains | StartsWith | EndsWith => {
                self.write("(");
                self.emit_expr(&args[0]);
                self.write(").");
                self.write(match op {
                    Contains => "contains(",
                    StartsWith => "starts_with(",
                    _ => "ends_with(",
                });
                self.emit_string_operand(&args[1]);
                self.write(")");
            }
            Slice => {
                // Character-indexed slicing through the crate-root helper:
                // indices count Unicode scalar values, so a slice can never
                // split inside a multi-byte character. The operand passes
                // borrowed (never consumed, per the string-builtin
                // invariant) and the result borrows from it — the first
                // borrowing builtin result, rustc enforcing lifetimes.
                self.slice_helper_used = true;
                self.write("crate::__lust_slice(");
                self.emit_string_operand(&args[0]);
                self.write(", ");
                self.emit_expr(&args[1]);
                self.write(", ");
                if args.len() > 2 {
                    self.write("Some(");
                    self.emit_expr(&args[2]);
                    self.write(")");
                } else {
                    self.write("None");
                }
                self.write(")");
            }
            CharLen => {
                self.write("(");
                self.emit_expr(&args[0]);
                self.write(").chars().count()");
            }
            IndexOf => {
                let haystack_base = match &args[0].ty {
                    crate::types::Type::Ref { inner, .. } => inner.as_ref(),
                    other => other,
                };
                if matches!(haystack_base, crate::types::Type::Vec(_)) {
                    self.write("{ let __lust_needle = ");
                    if matches!(args[1].ty, crate::types::Type::Ref { .. }) {
                        self.emit_expr(&args[1]);
                    } else {
                        self.write("&(");
                        self.emit_expr(&args[1]);
                        self.write(")");
                    }
                    self.write("; match (");
                    self.emit_expr(&args[0]);
                    self.write(").iter().position(|__lust_item| __lust_item == __lust_needle) { Some(__lust_idx) => crate::Maybe::Some(__lust_idx), None => crate::Maybe::None } }");
                } else {
                    // find-then-slice coherence: the result counts characters,
                    // matching slice's units. The helper converts Rust's byte
                    // index by counting characters up to the hit — owned
                    // result, so no lifetime question arises, but the helper
                    // keeps the operand evaluation single and the generated
                    // code readable.
                    self.index_of_helper_used = true;
                    self.write("crate::__lust_index_of(");
                    self.emit_string_operand(&args[0]);
                    self.write(", ");
                    self.emit_string_operand(&args[1]);
                    self.write(")");
                }
            }
            Uppercase => {
                self.write("(");
                self.emit_expr(&args[0]);
                self.write(").to_uppercase()");
            }
            Lowercase => {
                self.write("(");
                self.emit_expr(&args[0]);
                self.write(").to_lowercase()");
            }
            Zip | Enumerate => {
                // Rust's own adapters do everything: into_iter consumes,
                // zip truncates at the shorter input, enumerate counts.
                // The Pair construction lets rustc infer both type
                // parameters from the elements — no ascription needed.
                self.write("(");
                self.emit_expr(&args[0]);
                if op == Zip {
                    self.write(").into_iter().zip((");
                    self.emit_expr(&args[1]);
                    self.write(").into_iter()).map(|(first, second)| crate::Pair { first, second }).collect::<Vec<_>>()");
                } else {
                    self.write(").into_iter().enumerate().map(|(first, second)| crate::Pair { first, second }).collect::<Vec<_>>()");
                }
            }
            RunProgram => {
                self.run_program_helper_used = true;
                self.write("crate::__lust_run_program(");
                self.emit_string_operand(&args[0]);
                self.write(", &(");
                self.emit_expr(&args[1]);
                self.write("), ");
                if args.len() == 3 {
                    self.write("Some(");
                    self.emit_string_operand(&args[2]);
                    self.write(")");
                } else {
                    self.write("None");
                }
                self.write(")");
            }
            RunProgramInherit => {
                self.run_program_inherit_helper_used = true;
                self.write("crate::__lust_run_program_inherit(");
                self.emit_string_operand(&args[0]);
                self.write(", &(");
                self.emit_expr(&args[1]);
                self.write("))");
            }
            ReadDir => {
                self.write("{ let __lust_path = ");
                self.emit_string_operand(&args[0]);
                self.write("; match std::fs::read_dir(__lust_path) { Ok(__lust_rd) => { let mut __lust_names = Vec::new(); let mut __lust_err: Option<std::io::Error> = None; for __lust_entry in __lust_rd { match __lust_entry { Ok(__lust_e) => __lust_names.push(__lust_e.file_name().to_string_lossy().into_owned()), Err(e) => { __lust_err = Some(e); break; } } } match __lust_err { Some(e) => crate::Result::Err(format!(\"read-dir '{}': {}\", __lust_path, e)), None => { __lust_names.sort(); crate::Result::Ok(__lust_names) } } }, Err(e) => crate::Result::Err(format!(\"read-dir '{}': {}\", __lust_path, e)) } }");
            }
            ReadFile | ReadBytes | WriteFile => {
                // Fallible I/O yields the shared lust Result rather than
                // panicking: the std error is stringified into the Err
                // payload and the caller decides — unwrap for scripts,
                // try/match for real programs.
                self.write("{ let __lust_path = ");
                self.emit_string_operand(&args[0]);
                self.write("; match ");
                match op {
                    ReadFile => self.write("std::fs::read_to_string(__lust_path)"),
                    ReadBytes => self.write("std::fs::read(__lust_path)"),
                    _ => {
                        self.write("std::fs::write(__lust_path, ");
                        self.emit_string_operand(&args[1]);
                        self.write(")");
                    }
                }
                let form = match op {
                    ReadFile => "read-file",
                    ReadBytes => "read-bytes",
                    _ => "write-file",
                };
                self.write(&format!(
                    " {{ Ok(v) => crate::Result::Ok(v), Err(e) => crate::Result::Err(format!(\"{} '{{}}': {{}}\", __lust_path, e)) }} }}",
                    form
                ));
            }
            FileExists => {
                self.write("std::path::Path::new(");
                self.emit_string_operand(&args[0]);
                self.write(").exists()");
            }
            Args => {
                self.write("std::env::args().collect::<Vec<String>>()");
            }
            Exit => {
                self.write("std::process::exit((");
                self.emit_expr(&args[0]);
                self.write(") as i32)");
            }
            ParseInt => {
                // Fallible like the I/O builtins: the Err payload names the
                // offending input, bound once so it is not re-evaluated.
                self.write("{ let __lust_input = ");
                self.emit_string_operand(&args[0]);
                self.write("; match __lust_input.trim().parse::<i64>() { Ok(v) => crate::Result::Ok(v), Err(_) => crate::Result::Err(format!(\"parse-int: invalid integer '{}'\", __lust_input)) } }");
            }
            Chars => {
                self.write("(");
                self.emit_expr(&args[0]);
                self.write(").chars().collect::<Vec<char>>()");
            }
            Digit | Alphabetic | Whitespace => {
                self.write("(");
                self.emit_expr(&args[0]);
                self.write(").");
                self.write(match op {
                    Digit => "is_ascii_digit()",
                    Alphabetic => "is_alphabetic()",
                    _ => "is_whitespace()",
                });
            }
            IntParses => {
                self.write("(");
                self.emit_expr(&args[0]);
                self.write(").trim().parse::<i64>().is_ok()");
            }
            EnvVar => {
                // Absence and non-Unicode both collapse to None — Lust
                // strings are UTF-8, so a non-Unicode value could not
                // round-trip through the language in any case. The lookup
                // allocates: process-global state cannot be borrowed.
                self.write("match std::env::var(");
                self.emit_string_operand(&args[0]);
                self.write(") { Ok(__lust_v) => crate::Maybe::Some(__lust_v), Err(_) => crate::Maybe::None }");
            }
            UnixTimeMs => {
                if self.browser_abi.is_browser() {
                    self.web_host_used = true;
                    self.write("crate::__lust_web::now(true) as i64");
                } else {
                    // Pre-epoch clocks panic rather than reporting silently
                    // wrong data; the branch is impossible on any configured
                    // system.
                    self.write("std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).expect(\"unix-time-ms: system clock is before the unix epoch\").as_millis() as i64");
                }
            }
            MonoTimeMs => {
                if self.browser_abi.is_browser() {
                    self.web_host_used = true;
                    self.write("crate::__lust_web::now(false) as i64");
                } else {
                    self.mono_time_helper_used = true;
                    self.write("crate::__lust_mono_ms()");
                }
            }
            MonoTimeNs => {
                if self.browser_abi.is_browser() {
                    self.web_host_used = true;
                    self.write("(crate::__lust_web::now(false) * 1_000_000.0) as i64");
                } else {
                    self.mono_time_ns_helper_used = true;
                    self.write("crate::__lust_mono_ns()");
                }
            }
            SleepMs => {
                // Negative durations clamp to zero: the dominant dynamic
                // input is remaining-time arithmetic where negative means
                // already-overdue — Go's time.Sleep semantics exactly.
                self.write("std::thread::sleep(std::time::Duration::from_millis((");
                self.emit_expr(&args[0]);
                self.write(").max(0) as u64))");
            }
            PathJoin => {
                // Joining two valid-UTF-8 components keeps the result
                // valid UTF-8, so the lossy conversion is theoretical-only.
                self.write("std::path::Path::new(");
                self.emit_string_operand(&args[0]);
                self.write(").join(");
                self.emit_string_operand(&args[1]);
                self.write(").to_string_lossy().into_owned()");
            }
            PathParent | PathFileName | PathStem | PathExtension => {
                // to_str() rather than to_string_lossy(): non-Unicode
                // components yield None honestly instead of corrupting
                // data that could never round-trip through UTF-8 strings.
                self.write("match std::path::Path::new(");
                self.emit_string_operand(&args[0]);
                self.write(").");
                self.write(match op {
                    PathParent => "parent()",
                    PathFileName => "file_name()",
                    PathStem => "file_stem()",
                    _ => "extension()",
                });
                self.write(".and_then(|__lust_x| __lust_x.to_str()) { Some(__lust_x) => crate::Maybe::Some(__lust_x.to_string()), None => crate::Maybe::None }");
            }
            IsDir | IsFile => {
                self.write("std::path::Path::new(");
                self.emit_string_operand(&args[0]);
                if op == IsDir {
                    self.write(").is_dir()");
                } else {
                    self.write(").is_file()");
                }
            }
            CreateDirAll | RemoveFile => {
                // Same Result shape as write-file: the Err payload carries
                // the operation, path, and OS error text.
                self.write("{ let __lust_path = ");
                self.emit_string_operand(&args[0]);
                self.write("; match ");
                if op == CreateDirAll {
                    self.write("std::fs::create_dir_all(__lust_path)");
                } else {
                    self.write("std::fs::remove_file(__lust_path)");
                }
                let form = if op == CreateDirAll {
                    "create-dir-all"
                } else {
                    "remove-file"
                };
                self.write(&format!(
                    " {{ Ok(()) => crate::Result::Ok(()), Err(e) => crate::Result::Err(format!(\"{} '{{}}': {{}}\", __lust_path, e)) }} }}",
                    form
                ));
            }
            OpenReader | OpenWriter | OpenAppender => {
                // Handle construction boxes the concrete buffered stream
                // into the trait object immediately — files and stdin share
                // one opaque type because both satisfy BufRead/Write + Send.
                self.write("{ let __lust_path = ");
                self.emit_string_operand(&args[0]);
                self.write("; match ");
                if op == OpenReader {
                    self.write("std::fs::File::open(__lust_path)");
                } else if op == OpenWriter {
                    self.write("std::fs::File::create(__lust_path)");
                } else {
                    self.write(
                        "std::fs::OpenOptions::new().append(true).create(true).open(__lust_path)",
                    );
                }
                let (form, trait_object) = if op == OpenReader {
                    ("open-reader", "std::io::BufRead")
                } else {
                    (
                        if op == OpenWriter {
                            "open-writer"
                        } else {
                            "open-appender"
                        },
                        "std::io::Write",
                    )
                };
                let wrapper = if op == OpenReader {
                    "std::io::BufReader::new"
                } else {
                    "std::io::BufWriter::new"
                };
                self.write(&format!(
                    " {{ Ok(v) => crate::Result::Ok(Box::new({}(v)) as Box<dyn {} + Send>), Err(e) => crate::Result::Err(format!(\"{} '{{}}': {{}}\", __lust_path, e)) }} }}",
                    wrapper, trait_object, form
                ));
            }
            StdinReader => {
                // Stdin exposes read_line as an inherent method but does
                // not implement BufRead (only the lifetime-bound StdinLock
                // does), so it wraps in a BufReader like every file. The
                // inner buffer rarely engages — reads fill the outer one.
                self.write("Box::new(std::io::BufReader::new(std::io::stdin())) as Box<dyn std::io::BufRead + Send>");
            }
        }
    }

    /// A borrowed lookup key. Owned operands are borrowed in place; `str`
    /// and reference operands already are references in the emitted Rust and
    /// pass straight through — which is exactly what makes `str` lookups
    /// against `string`-keyed tables zero-cost. References to `str` peel one
    /// layer: `&&str` is not a borrow of `str` as far as `Borrow` lookup is
    /// concerned.
    pub(super) fn emit_lookup_key(&mut self, key: &crate::typed::TypedExpr) {
        match &key.ty {
            crate::types::Type::Str => self.emit_expr(key),
            crate::types::Type::Ref { inner, .. }
                if matches!(inner.as_ref(), crate::types::Type::Str) =>
            {
                self.write("(*");
                self.emit_expr(key);
                self.write(")");
            }
            crate::types::Type::Ref { .. } => self.emit_expr(key),
            _ => {
                self.write("&(");
                self.emit_expr(key);
                self.write(")");
            }
        }
    }

    pub(super) fn emit_expr(&mut self, expression: &TypedExpr) {
        let start = self.position();
        match &expression.kind {
            TypedExprKind::Integer(value) => {
                let normalized = value.strip_prefix('+').unwrap_or(value);
                self.write("(");
                self.write(normalized);
                if expression.ty.is_integer() {
                    self.write(&expression.ty.rust_name());
                }
                self.write(")");
            }
            TypedExprKind::Float(value) => {
                let normalized = value.strip_prefix('+').unwrap_or(value);
                self.write("(");
                self.write(normalized);
                if expression.ty.is_float() {
                    self.write(&expression.ty.rust_name());
                }
                self.write(")");
            }
            TypedExprKind::Bool(value) => self.write(if *value { "true" } else { "false" }),
            TypedExprKind::Char(value) => {
                self.write(&crate::codegen::emit_char_literal(*value));
            }
            TypedExprKind::String(value) => self.write(&escape_string(value)),
            TypedExprKind::Pass => self.write("()"),
            TypedExprKind::Variable(name) => self.emit_variable(name),
            TypedExprKind::Const(key) => self.write(&crate::ident::rust_const_path(key)),
            TypedExprKind::NumericTower { op, args } => self.emit_numeric_tower(*op, args),
            TypedExprKind::SExprQuote(tmpl) => self.emit_sexpr_template(tmpl),
            TypedExprKind::SExprOp { op, args } => self.emit_sexpr_op(*op, args),
            TypedExprKind::Persistent { op, args } => self.emit_persistent(*op, args),
            TypedExprKind::Yield(inner) => {
                self.write("{ let __lust_y = ");
                self.emit_expr(inner);
                self.write("; __lust_y }");
            }
            TypedExprKind::WithRestarts {
                max_retries,
                action,
                handler,
            } => {
                self.write("{ let __lust_max = (");
                self.emit_expr(max_retries);
                self.write(") as i64; let __lust_act = ");
                self.emit_expr(action);
                self.write("; let __lust_hdl = ");
                self.emit_expr(handler);
                self.write("; let mut __lust_att: i64 = 0; loop { match __lust_act(__lust_att) { crate::Result::Ok(__lust_v) => break crate::Result::Ok(__lust_v), crate::Result::Err(__lust_e) => match __lust_hdl(&__lust_e, __lust_att) { crate::Restart::UseValue(__lust_v) => break crate::Result::Ok(__lust_v), crate::Restart::Propagate(__lust_e2) => break crate::Result::Err(__lust_e2), crate::Restart::Retry => { if __lust_att < __lust_max { __lust_att += 1; } else { break crate::Result::Err(__lust_e); } } } } } }");
            }
            TypedExprKind::OrRecover { result, handler } => {
                self.write("match ");
                self.emit_expr(result);
                self.write(" { crate::Result::Ok(__lust_v) => crate::Result::Ok(__lust_v), crate::Result::Err(__lust_e) => (");
                self.emit_expr(handler);
                self.write(")(__lust_e) }");
            }
            TypedExprKind::CondErr { kind, message } => {
                let emit_owned = |this: &mut Self, expr: &TypedExpr| {
                    let s = expr.ty.strip_lifetimes();
                    if matches!(s, crate::types::Type::String) {
                        this.emit_expr(expr);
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
                self.write("crate::Condition { kind: ");
                emit_owned(self, kind);
                self.write(", message: ");
                emit_owned(self, message);
                self.write(" }");
            }
            TypedExprKind::GenNext(inner) => {
                self.write("match (");
                self.emit_expr(inner);
                self.write(").next() { Some(__lust_nv) => crate::Maybe::Some(__lust_nv), None => crate::Maybe::None }");
            }
            TypedExprKind::Await(inner) => {
                self.write("(");
                self.emit_expr(inner);
                self.write(").await");
            }
            TypedExprKind::SpawnLocal(inner) => {
                self.write("wasm_bindgen_futures::spawn_local(");
                self.emit_expr(inner);
                self.write(")");
            }
            TypedExprKind::BlockOn(inner) => {
                self.block_on_helper_used = true;
                self.write("crate::__lust_block_on(");
                self.emit_expr(inner);
                self.write(")");
            }
            TypedExprKind::AsyncSelect { first, second } => {
                self.write("{ fn __lust_select<T>(f1: impl std::future::Future<Output = T>, f2: impl std::future::Future<Output = T>) -> impl std::future::Future<Output = T> { let mut p1 = Box::pin(f1); let mut p2 = Box::pin(f2); std::future::poll_fn(move |cx| { if let std::task::Poll::Ready(v) = p1.as_mut().poll(cx) { return std::task::Poll::Ready(v); } p2.as_mut().poll(cx) }) } __lust_select(");
                self.emit_expr(first);
                self.write(", ");
                self.emit_expr(second);
                self.write(") }");
            }
            TypedExprKind::AsyncTimeout { future, timeout_ms } => {
                if self.browser_abi.is_browser() {
                    self.web_host_used = true;
                    self.write("{ fn __lust_timeout<T>(fut: impl std::future::Future<Output = T>, ms: i64) -> impl std::future::Future<Output = crate::Result<T, String>> { let mut pinned = Box::pin(fut); let start = crate::__lust_web::now(false); let limit = ms.max(0) as f64; std::future::poll_fn(move |cx| { if let std::task::Poll::Ready(v) = pinned.as_mut().poll(cx) { return std::task::Poll::Ready(crate::Result::Ok(v)); } if crate::__lust_web::now(false) - start >= limit { return std::task::Poll::Ready(crate::Result::Err(\"timeout\".to_string())); } cx.waker().wake_by_ref(); std::task::Poll::Pending }) } __lust_timeout(");
                } else {
                    self.write("{ fn __lust_timeout<T>(fut: impl std::future::Future<Output = T>, ms: i64) -> impl std::future::Future<Output = crate::Result<T, String>> { let mut pinned = Box::pin(fut); let start = std::time::Instant::now(); let limit = std::time::Duration::from_millis(ms.max(0) as u64); std::future::poll_fn(move |cx| { if let std::task::Poll::Ready(v) = pinned.as_mut().poll(cx) { return std::task::Poll::Ready(crate::Result::Ok(v)); } if start.elapsed() >= limit { return std::task::Poll::Ready(crate::Result::Err(\"timeout\".to_string())); } cx.waker().wake_by_ref(); std::task::Poll::Pending }) } __lust_timeout(");
                }
                self.emit_expr(future);
                self.write(", ");
                self.emit_expr(timeout_ms);
                self.write(") }");
            }
            TypedExprKind::Prop { op, args } => self.emit_prop(*op, args),
            TypedExprKind::DynamicWind {
                before,
                thunk,
                after,
            } => {
                self.wind_guard_helper_used = true;
                self.write("{ (");
                self.emit_expr(before);
                self.write(")(); let __lust_wind = crate::__LustWindGuard(Some(");
                self.emit_expr(after);
                self.write(")); let __lust_wind_val = (");
                self.emit_expr(thunk);
                self.write(")(); drop(__lust_wind); __lust_wind_val }");
            }
            TypedExprKind::UnwindProtect { body, cleanup } => {
                self.wind_guard_helper_used = true;
                self.write("{ let __lust_wind = crate::__LustWindGuard(Some(|| { ");
                self.emit_expr(cleanup);
                if matches!(body.ty, crate::types::Type::Never) {
                    self.write(" })); ");
                    self.emit_expr(body);
                    self.write(" }");
                } else {
                    self.write(" })); let __lust_wind_val = ");
                    self.emit_expr(body);
                    self.write("; drop(__lust_wind); __lust_wind_val }");
                }
            }
            TypedExprKind::FnValue {
                function,
                type_args,
            } => {
                self.write(&rust_value_path(function));
                if !type_args.is_empty() {
                    self.write("::<");
                    for (index, ty) in type_args.iter().enumerate() {
                        if index > 0 {
                            self.write(", ");
                        }
                        self.write(&ty.rust_name());
                    }
                    self.write(">");
                }
            }
            TypedExprKind::Do(items) => self.emit_do(items),
            TypedExprKind::Let { bindings, body } => self.emit_let(bindings, body),
            TypedExprKind::Letrec {
                letrec_id,
                bindings,
                body,
            } => self.emit_letrec(*letrec_id, bindings, body),
            TypedExprKind::LetrecCall {
                letrec_id,
                binding_index,
                name,
                name_span,
                args,
            } => self.emit_letrec_call(*letrec_id, *binding_index, name, *name_span, args),
            TypedExprKind::Assign { target, value } => {
                self.emit_expr(target);
                self.write(" = ");
                self.emit_expr(value);
            }
            TypedExprKind::If {
                condition,
                then_branch,
                else_branch,
            } => {
                self.write("if ");
                self.emit_expr(condition);
                self.write(" ");
                self.emit_expression_block(then_branch);
                self.write(" else ");
                self.emit_expression_block(else_branch);
            }
            TypedExprKind::While { condition, body } => {
                self.write("while ");
                self.emit_expr(condition);
                self.write(" ");
                self.emit_expression_block(body);
            }
            TypedExprKind::For {
                binding,
                binding_var_id,
                mutable,
                binding_span,
                iterable,
                body,
                ..
            } => {
                self.write("for ");
                if *mutable {
                    self.write("mut ");
                }
                let binding_ident = self.alloc_binding_ident(*binding_var_id, binding);
                self.write_spanned(&binding_ident, *binding_span);
                self.write(" in ");
                // Hashmap iteration re-packs Rust's (K, V) tuples into
                // prelude Pair values — the language-level iteration item.
                // Keys are always shared borrows in Rust's iter/iter_mut,
                // which is exactly why in-place key corruption is impossible.
                // Sets iterate their elements directly and need no adapter.
                enum ForIterKind {
                    Direct,
                    Method(&'static str),
                    HashMap(&'static str),
                }
                let iter_kind = match &iterable.ty {
                    crate::types::Type::HashMap(..) => ForIterKind::HashMap(".into_iter()"),
                    crate::types::Type::PList(_)
                    | crate::types::Type::PVec(_)
                    | crate::types::Type::PSet(_) => ForIterKind::Method(".to_vec()"),
                    crate::types::Type::PMap(..) => ForIterKind::Method(".entries()"),
                    crate::types::Type::Ref { inner, mutable, .. } => match inner.as_ref() {
                        crate::types::Type::HashMap(..) => {
                            ForIterKind::HashMap(if *mutable { ".iter_mut()" } else { ".iter()" })
                        }
                        crate::types::Type::PList(_)
                        | crate::types::Type::PVec(_)
                        | crate::types::Type::PSet(_) => ForIterKind::Method(".to_vec()"),
                        crate::types::Type::PMap(..) => ForIterKind::Method(".entries()"),
                        _ => ForIterKind::Direct,
                    },
                    _ => ForIterKind::Direct,
                };
                match iter_kind {
                    ForIterKind::HashMap(adapter) => {
                        self.write("(");
                        self.emit_expr(iterable);
                        self.write(")");
                        self.write(adapter);
                        self.write(".map(|(__lust_k, __lust_v)| crate::Pair { first: __lust_k, second: __lust_v })");
                    }
                    ForIterKind::Method(method) => {
                        self.write("(");
                        self.emit_expr(iterable);
                        self.write(")");
                        self.write(method);
                    }
                    ForIterKind::Direct => {
                        self.emit_expr(iterable);
                    }
                }
                self.write(" ");
                self.local_renames
                    .push(HashMap::from([(binding.clone(), binding_ident)]));
                self.emit_expression_block(body);
                self.local_renames.pop();
            }
            TypedExprKind::Try {
                operand,
                is_maybe,
                map_err,
            } => {
                // Rust's own inference rebuilds Err/None at the enclosing
                // function's instantiation in return position, so emission
                // needs no type ascription. Qualify every variant: module
                // bodies do not have the crate-root enum in scope.
                self.write("match ");
                self.emit_expr(operand);
                if let Some(done) = self.gen_done_state {
                    if *is_maybe {
                        self.write(&format!(
                            " {{ crate::Maybe::Some(v) => v, crate::Maybe::None => {{ self.__lust_state = {}; return None; }} }}",
                            done
                        ));
                    } else if let Some(mapper) = map_err {
                        self.write(&format!(
                            " {{ crate::Result::Ok(v) => v, crate::Result::Err(e) => {{ self.__lust_state = {}; return Some(crate::Result::Err((",
                            done
                        ));
                        self.emit_expr(mapper);
                        self.write(")(e))); } }");
                    } else {
                        self.write(&format!(
                            " {{ crate::Result::Ok(v) => v, crate::Result::Err(e) => {{ self.__lust_state = {}; return Some(crate::Result::Err(e)); }} }}",
                            done
                        ));
                    }
                } else if *is_maybe {
                    self.write(
                        " { crate::Maybe::Some(v) => v, crate::Maybe::None => return crate::Maybe::None }",
                    );
                } else if let Some(mapper) = map_err {
                    self.write(" { crate::Result::Ok(v) => v, crate::Result::Err(e) => return crate::Result::Err((");
                    self.emit_expr(mapper);
                    self.write(")(e)) }");
                } else {
                    self.write(
                        " { crate::Result::Ok(v) => v, crate::Result::Err(e) => return crate::Result::Err(e) }",
                    );
                }
            }
            TypedExprKind::ResultCombinator {
                combinator,
                is_maybe,
                result,
                operand,
            } => {
                // Emission is a plain Rust match, so rustc performs the
                // inference the frontend deliberately avoids. Binary
                // combinators bind their operand in a block-scoped let first:
                // it must evaluate exactly once and eagerly, mirroring Rust
                // argument semantics — and `let` needs no type ascription
                // because rustc infers it. Bindings use collision-proof
                // names: the operand is user code evaluated outside the arms,
                // but the arm bodies invoke it, and ordinary names would
                // capture user variables the closure references — the
                // unhygienic macro problem in miniature.
                use crate::typed::Combinator::*;
                let Some(operand) = operand else {
                    debug_assert_eq!(*combinator, Ok);
                    self.write("match ");
                    self.emit_expr(result);
                    self.write(
                        " { crate::Result::Ok(__lust_ok) => crate::Maybe::Some(__lust_ok), crate::Result::Err(_) => crate::Maybe::None }",
                    );
                    return;
                };
                self.write("{ let __lust_comb = ");
                self.emit_expr(operand);
                self.write("; match ");
                self.emit_expr(result);
                if *is_maybe {
                    self.write(" { crate::Maybe::Some(__lust_some) => ");
                    match combinator {
                        MapSome => self.write("crate::Maybe::Some((__lust_comb)(__lust_some))"),
                        AndThen => self.write("(__lust_comb)(__lust_some)"),
                        OrElse => self.write("crate::Maybe::Some(__lust_some)"),
                        UnwrapOr | UnwrapOrElse => self.write("__lust_some"),
                        OkOr => self.write("crate::Result::Ok(__lust_some)"),
                        MapOk | MapError | Ok => unreachable!(),
                    }
                    self.write(", crate::Maybe::None => ");
                    match combinator {
                        MapSome | AndThen => self.write("crate::Maybe::None"),
                        OrElse | UnwrapOrElse => self.write("(__lust_comb)()"),
                        UnwrapOr => self.write("__lust_comb"),
                        OkOr => self.write("crate::Result::Err(__lust_comb)"),
                        MapOk | MapError | Ok => unreachable!(),
                    }
                } else {
                    self.write(" { crate::Result::Ok(__lust_ok) => ");
                    match combinator {
                        MapOk => self.write("crate::Result::Ok((__lust_comb)(__lust_ok))"),
                        MapError | OrElse => self.write("crate::Result::Ok(__lust_ok)"),
                        UnwrapOr | UnwrapOrElse => self.write("__lust_ok"),
                        AndThen => self.write("(__lust_comb)(__lust_ok)"),
                        MapSome | Ok | OkOr => unreachable!(),
                    }
                    // unwrap-or never inspects the error payload, so its pattern
                    // binds nothing — a uniform binding would be dead code noise
                    // in every program that uses the most common combinator.
                    if matches!(combinator, UnwrapOr) {
                        self.write(", crate::Result::Err(_) => ");
                    } else {
                        self.write(", crate::Result::Err(__lust_err) => ");
                    }
                    match combinator {
                        MapOk | AndThen => self.write("crate::Result::Err(__lust_err)"),
                        MapError => self.write("crate::Result::Err((__lust_comb)(__lust_err))"),
                        OrElse | UnwrapOrElse => self.write("(__lust_comb)(__lust_err)"),
                        UnwrapOr => self.write("__lust_comb"),
                        MapSome | Ok | OkOr => unreachable!(),
                    }
                }
                self.write(" } }");
            }
            TypedExprKind::Break => self.write("break"),
            TypedExprKind::Continue => self.write("continue"),
            TypedExprKind::Return(value) => {
                self.write("return");
                if let Some(value) = value {
                    self.write(" ");
                    self.emit_expr(value);
                }
            }
            TypedExprKind::Closure {
                move_capture,
                params,
                body,
            } => {
                if *move_capture {
                    self.write("move ");
                }
                self.write("|");
                let mut renames = HashMap::new();
                for (index, param) in params.iter().enumerate() {
                    if index > 0 {
                        self.write(", ");
                    }
                    let param_ident = self.alloc_binding_ident(param.var_id, &param.name);
                    renames.insert(param.name.clone(), param_ident.clone());
                    self.write_spanned(&param_ident, param.name_span);
                    self.write(": ");
                    self.write_spanned(&param.ty.rust_name(), param.type_span);
                }
                self.write("| -> ");
                if let Type::Fn { ret, .. } = &expression.ty {
                    self.write(&ret.rust_name());
                } else {
                    self.write("()");
                }
                self.write(
                    " {
",
                );
                self.indent += 1;
                self.local_renames.push(renames);
                let saved_gen_done = self.gen_done_state.take();
                self.emit_function_body(body);
                self.gen_done_state = saved_gen_done;
                self.local_renames.pop();
                self.indent -= 1;
                self.write_indent();
                self.write("}");
            }
            TypedExprKind::BoxClosure(inner) => {
                if let Some(helper) = self.box_helper_name(&expression.ty) {
                    self.write(&format!("crate::{}(", helper));
                    self.emit_expr(inner);
                    self.write(")");
                } else {
                    // Box::new alone yields Box<concrete closure type>; the
                    // unsizing to Box<dyn Fn> happens only at ascription sites,
                    // so the coercion carries its target type explicitly.
                    self.write("(Box::new(");
                    self.emit_expr(inner);
                    self.write(") as ");
                    self.write(&expression.ty.rust_name());
                    self.write(")");
                }
            }
            TypedExprKind::ClosureCall { callee, args } => {
                self.write("(");
                self.emit_expr(callee);
                self.write(")(");
                for (index, argument) in args.iter().enumerate() {
                    if index > 0 {
                        self.write(", ");
                    }
                    self.emit_expr(argument);
                }
                self.write(")");
            }
            TypedExprKind::Call {
                function,
                args,
                through_trait,
                ..
            } => {
                if let Some(trait_key) = through_trait {
                    self.write(&rust_type_path(trait_key));
                    self.write("::");
                    let simple = function.rsplit('/').next().unwrap_or(function);
                    self.write(&rust_value_ident(simple));
                } else {
                    self.write(&rust_value_path(function));
                }
                self.write("(");
                for (index, argument) in args.iter().enumerate() {
                    if index > 0 {
                        self.write(", ");
                    }
                    self.emit_expr(argument);
                }
                self.write(")");
            }
            TypedExprKind::Binary { op, left, right } => {
                // Comparison operands that are references emit dereferenced:
                // the checker peels reference layers when unifying comparison
                // types because operators borrow rather than consume, and
                // `(*r)` turns the reference back into the corresponding
                // place so both sides are homogeneous for rustc.
                // Arithmetic peels too: numeric operands are copy types, so
                // dereferencing is a copy, and the transparency rule is uniform
                // across every binary operator.
                let comparison = matches!(
                    op,
                    BinaryOp::Eq
                        | BinaryOp::Ne
                        | BinaryOp::Lt
                        | BinaryOp::Le
                        | BinaryOp::Gt
                        | BinaryOp::Ge
                        | BinaryOp::Add
                        | BinaryOp::Sub
                        | BinaryOp::Mul
                        | BinaryOp::Div
                        | BinaryOp::Rem
                );
                let emit_operand = |emitter: &mut Self, operand: &TypedExpr| {
                    if comparison
                        && matches!(operand.ty.strip_lifetimes(), crate::types::Type::Ref { .. })
                    {
                        emitter.write("(*");
                        emitter.emit_expr(operand);
                        emitter.write(")");
                    } else {
                        emitter.emit_expr(operand);
                    }
                };
                self.write("(");
                emit_operand(self, left);
                self.write(match op {
                    BinaryOp::Add => " + ",
                    BinaryOp::Sub => " - ",
                    BinaryOp::Mul => " * ",
                    BinaryOp::Div => " / ",
                    BinaryOp::Rem => " % ",
                    BinaryOp::Eq => " == ",
                    BinaryOp::Ne => " != ",
                    BinaryOp::Lt => " < ",
                    BinaryOp::Le => " <= ",
                    BinaryOp::Gt => " > ",
                    BinaryOp::Ge => " >= ",
                    BinaryOp::And => " && ",
                    BinaryOp::Or => " || ",
                });
                emit_operand(self, right);
                self.write(")");
            }
            TypedExprKind::UnaryMinus(inner) => {
                self.write("(-");
                self.emit_expr(inner);
                self.write(")");
            }
            TypedExprKind::Not(inner) => {
                self.write("(!");
                self.emit_expr(inner);
                self.write(")");
            }
            TypedExprKind::Vector {
                element_type,
                elements,
            } => {
                if elements.is_empty() {
                    self.write(&format!("Vec::<{}>::new()", element_type.rust_name()));
                } else {
                    self.write("vec![");
                    for (index, element) in elements.iter().enumerate() {
                        if index > 0 {
                            self.write(", ");
                        }
                        self.emit_expr(element);
                    }
                    self.write("]");
                }
            }
            TypedExprKind::Index { vector, index } => {
                self.write("(");
                self.emit_expr(vector);
                self.write("[");
                self.emit_expr(index);
                self.write("])");
            }
            TypedExprKind::IndexRef { vector, index } => {
                self.write("(&");
                self.emit_expr(vector);
                self.write("[");
                self.emit_expr(index);
                self.write("])");
            }
            TypedExprKind::IndexMut { vector, index } => {
                self.write("(&mut ");
                self.emit_expr(vector);
                self.write("[");
                self.emit_expr(index);
                self.write("])");
            }
            TypedExprKind::CollOp {
                op,
                elem_type,
                args,
            } => {
                use crate::typed::CollOp::*;
                match op {
                    VecWithCapacity => {
                        let ty = elem_type
                            .as_ref()
                            .map(Type::rust_name)
                            .unwrap_or_else(|| "_".to_owned());
                        self.write(&format!("Vec::<{}>::with_capacity(", ty));
                        self.emit_expr(&args[0]);
                        self.write(")");
                    }
                    VecClear => {
                        self.write("(");
                        self.emit_expr(&args[0]);
                        self.write(").clear()");
                    }
                    VecReverse => {
                        self.write("(");
                        self.emit_expr(&args[0]);
                        self.write(").reverse()");
                    }
                    VecTruncate => {
                        self.write("(");
                        self.emit_expr(&args[0]);
                        self.write(").truncate(");
                        self.emit_expr(&args[1]);
                        self.write(")");
                    }
                    VecRemove => {
                        self.write("(");
                        self.emit_expr(&args[0]);
                        self.write(").remove(");
                        self.emit_expr(&args[1]);
                        self.write(")");
                    }
                    VecInsert => {
                        self.write("(");
                        self.emit_expr(&args[0]);
                        self.write(").insert(");
                        self.emit_expr(&args[1]);
                        self.write(", ");
                        self.emit_expr(&args[2]);
                        self.write(")");
                    }
                    VecExtend => {
                        self.write("(");
                        self.emit_expr(&args[0]);
                        self.write(").extend(");
                        self.emit_expr(&args[1]);
                        self.write(")");
                    }
                    VecContains => {
                        let mut vty = &args[0].ty;
                        while let Type::Ref { inner, .. } = vty {
                            vty = inner;
                        }
                        let mut nty = &args[1].ty;
                        let mut nrefs = 0usize;
                        while let Type::Ref { inner, .. } = nty {
                            nrefs += 1;
                            nty = inner;
                        }
                        let is_str_against_string = matches!(vty, Type::Vec(inner) if matches!(inner.as_ref(), Type::String))
                            && matches!(nty, Type::Str);
                        self.write("(");
                        self.emit_expr(&args[0]);
                        if is_str_against_string {
                            self.write(").iter().any(|__lust_e| __lust_e.as_str() == ");
                            self.write(&"*".repeat(nrefs));
                            self.write("(");
                            self.emit_expr(&args[1]);
                            self.write("))");
                        } else if nrefs == 1 {
                            self.write(").contains(");
                            self.emit_expr(&args[1]);
                            self.write(")");
                        } else {
                            self.write(").contains(&(");
                            self.write(&"*".repeat(nrefs));
                            self.write("(");
                            self.emit_expr(&args[1]);
                            self.write(")))");
                        }
                    }
                    MapKeys => {
                        self.write("(");
                        self.emit_expr(&args[0]);
                        self.write(").keys().cloned().collect::<Vec<_>>()");
                    }
                    MapValues => {
                        self.write("(");
                        self.emit_expr(&args[0]);
                        self.write(").values().cloned().collect::<Vec<_>>()");
                    }
                    StrAsBytes => {
                        self.write("(");
                        self.emit_expr(&args[0]);
                        self.write(").as_bytes().to_vec()");
                    }
                    FromUtf8 => {
                        let owned = matches!(&args[0].ty, Type::Vec(_));
                        if owned {
                            self.write("match String::from_utf8(");
                            self.emit_expr(&args[0]);
                            self.write(") { Ok(__lust_s) => crate::Result::Ok(__lust_s), Err(__lust_e) => crate::Result::Err(format!(\"from-utf8: {}\", __lust_e)) }");
                        } else {
                            self.write("match std::str::from_utf8(");
                            self.emit_expr(&args[0]);
                            self.write(") { Ok(__lust_s) => crate::Result::Ok(__lust_s.to_owned()), Err(__lust_e) => crate::Result::Err(format!(\"from-utf8: {}\", __lust_e)) }");
                        }
                    }
                    BytesSlice => {
                        self.write("(");
                        self.emit_expr(&args[0]);
                        self.write("[");
                        self.emit_expr(&args[1]);
                        self.write("..");
                        if let Some(hi) = args.get(2) {
                            self.emit_expr(hi);
                        }
                        self.write("]).to_vec()");
                    }
                    WithContext => {
                        self.write("match ");
                        self.emit_expr(&args[0]);
                        self.write(" { crate::Result::Ok(__lust_v) => crate::Result::Ok(__lust_v), crate::Result::Err(__lust_e) => crate::Result::Err(format!(\"{}: {}\", ");
                        self.emit_expr(&args[1]);
                        self.write(", __lust_e)) }");
                    }
                }
            }
            TypedExprKind::Len(value) => {
                self.write("(");
                self.emit_expr(value);
                self.write(").len()");
            }
            TypedExprKind::HashMapNew => {
                if let crate::types::Type::HashMap(key, value) = &expression.ty {
                    self.write(&format!(
                        "std::collections::HashMap::<{}, {}>::new()",
                        key.rust_name(),
                        value.rust_name()
                    ));
                } else {
                    self.write("std::collections::HashMap::new()");
                }
            }
            TypedExprKind::HashSetNew => {
                if let crate::types::Type::HashSet(inner) = &expression.ty {
                    self.write(&format!(
                        "std::collections::HashSet::<{}>::new()",
                        inner.rust_name()
                    ));
                } else {
                    self.write("std::collections::HashSet::new()");
                }
            }
            TypedExprKind::MapInsert { map, key, value } => {
                // HashMap::insert returns the evicted value as an Option;
                // statement-level replacement matches Rust's default of ignoring the return.
                self.write("{ let _ = (");
                self.emit_expr(map);
                self.write(").insert(");
                self.emit_expr(key);
                self.write(", ");
                self.emit_expr(value);
                self.write("); }");
            }
            TypedExprKind::MapGet { map, key, mode } => {
                use crate::typed::MapGetMode;
                self.write("match (");
                self.emit_expr(map);
                self.write(")");
                self.write(match mode {
                    MapGetMode::Mut => ".get_mut(",
                    _ => ".get(",
                });
                self.emit_lookup_key(key);
                self.write(")");
                if matches!(mode, MapGetMode::Copy) {
                    self.write(".copied()");
                }
                self.write(
                    " { Some(__lust_v) => crate::Maybe::Some(__lust_v), None => crate::Maybe::None }",
                );
            }
            TypedExprKind::MapRemove { map, key } => {
                self.write("match (");
                self.emit_expr(map);
                self.write(").remove(");
                self.emit_lookup_key(key);
                self.write(
                    ") { Some(__lust_v) => crate::Maybe::Some(__lust_v), None => crate::Maybe::None }",
                );
            }
            TypedExprKind::MapContains { map, key } => {
                // Sets and maps share the node; the container type picks the
                // method — HashSet::contains vs HashMap::contains_key.
                let mut layer = &map.ty;
                let is_set = loop {
                    match layer {
                        crate::types::Type::HashSet(_) => break true,
                        crate::types::Type::HashMap(..) => break false,
                        crate::types::Type::Ref { inner, .. } => layer = inner,
                        _ => break false,
                    }
                };
                self.write("(");
                self.emit_expr(map);
                self.write(if is_set {
                    ").contains("
                } else {
                    ").contains_key("
                });
                self.emit_lookup_key(key);
                self.write(")");
            }
            TypedExprKind::SetInsert { set, element } => {
                // HashSet::insert reports novelty as a bool; discarded here
                // for symmetry with map insertion — test membership first
                // when dedup detection is the point.
                self.write("{ let _ = (");
                self.emit_expr(set);
                self.write(").insert(");
                self.emit_expr(element);
                self.write("); }");
            }
            TypedExprKind::SetRemove { set, element } => {
                self.write("(");
                self.emit_expr(set);
                self.write(").remove(");
                self.emit_lookup_key(element);
                self.write(")");
            }
            TypedExprKind::Push { vector, value } => {
                self.write("(");
                self.emit_expr(vector);
                self.write(").push(");
                self.emit_expr(value);
                self.write(")");
            }
            TypedExprKind::IndexCoerce { expr } => {
                self.write("(");
                self.emit_expr(expr);
                self.write(") as usize");
            }
            TypedExprKind::StringCoerce { expr } => {
                self.write("(");
                self.emit_expr(expr);
                self.write(").to_string()");
            }
            TypedExprKind::StrBorrowCoerce { expr } => {
                if crate::types::reference_to_string(&expr.ty) {
                    self.write("(");
                    self.emit_expr(expr);
                    self.write(").as_str()");
                } else {
                    self.write("(");
                    for _ in 0..crate::types::surface_reference_depth(&expr.ty) {
                        self.write("*");
                    }
                    self.write("(");
                    self.emit_expr(expr);
                    self.write("))");
                }
            }
            TypedExprKind::Pop { vector } => {
                self.write("(");
                self.emit_expr(vector);
                self.write(").pop().expect(\"pop! on empty vector\")");
            }
            TypedExprKind::Builtin { op, args } => self.emit_builtin(*op, args),
            TypedExprKind::Stream {
                op,
                handle,
                operand,
            } => {
                // All stream logic lives in crate-root helpers: the trait
                // imports, newline stripping, and error formats exist in
                // exactly one place rather than inlined at every call site.
                // The handle peels one box layer (&mut *handle) — owned
                // boxes match the helper's dyn parameter directly, and
                // mutref places land one layer up where deref coercion
                // finishes the job.
                use crate::typed::StreamOp;
                self.stream_helpers_used = true;
                let helper = match op {
                    StreamOp::ReadLine => "__lust_read_line",
                    StreamOp::ReadRest => "__lust_read_rest",
                    StreamOp::WriteString => "__lust_write_string",
                    StreamOp::WriteLine => "__lust_write_line",
                    StreamOp::Flush => "__lust_flush",
                };
                self.write("crate::");
                self.write(helper);
                self.write("(&mut *(");
                self.emit_expr(handle);
                self.write(")");
                if let Some(operand) = operand {
                    self.write(", ");
                    self.emit_string_operand(operand);
                }
                self.write(")");
            }
            TypedExprKind::Range { lo, hi } => {
                self.write("(");
                self.emit_expr(lo);
                self.write("..");
                self.emit_expr(hi);
                self.write(")");
            }
            TypedExprKind::Swap {
                vector,
                first,
                second,
            } => {
                self.write("(");
                self.emit_expr(vector);
                self.write(").swap(");
                self.emit_expr(first);
                self.write(", ");
                self.emit_expr(second);
                self.write(")");
            }
            TypedExprKind::Cmp { left, right } => {
                // cmp(&self, other: &Self) borrows both sides. The receiver
                // auto-borrows (peeled references emit dereferenced back to
                // places, exactly like the comparison operators); the
                // argument emits borrowed when owned, directly when it
                // already is a reference — str operands included, since
                // Lust str is already &str in Rust.
                self.write("match ");
                if matches!(left.ty.strip_lifetimes(), crate::types::Type::Ref { .. }) {
                    self.write("(*");
                    self.emit_expr(left);
                    self.write(")");
                } else {
                    self.emit_expr(left);
                }
                // The argument position is exactly the inspect-without-
                // consuming shape lookup keys use: str operands are already
                // references, (ref str) peels one layer, other references
                // pass through, owned operands borrow.
                self.write(".cmp(");
                self.emit_lookup_key(right);
                self.write(") { std::cmp::Ordering::Less => crate::Ordering::Less, std::cmp::Ordering::Equal => crate::Ordering::Equal, std::cmp::Ordering::Greater => crate::Ordering::Greater }");
            }
            TypedExprKind::Sort { vector } => {
                self.write("(");
                self.emit_expr(vector);
                self.write(").sort()");
            }
            TypedExprKind::SortBy { vector, comparator } => {
                // Exactly one comparator call per comparison: the wrapper
                // closure only converts the prelude Ordering into
                // std::cmp::Ordering. Wrapper parameters stay unannotated
                // so rustc infers the borrow lifetimes sort_by requires.
                self.write("(");
                self.emit_expr(vector);
                self.write(").sort_by(|__lust_a, __lust_b| match (");
                self.emit_expr(comparator);
                self.write(")(__lust_a, __lust_b) { crate::Ordering::Less => std::cmp::Ordering::Less, crate::Ordering::Equal => std::cmp::Ordering::Equal, crate::Ordering::Greater => std::cmp::Ordering::Greater })");
            }
            TypedExprKind::Make {
                struct_name,
                type_args,
                fields,
                base,
            } => {
                if matches!(expression.ty, Type::LifetimeApp { .. }) {
                    self.write(&rust_type_path(struct_name));
                } else {
                    self.write(&constructor_path(struct_name, type_args));
                }
                self.write(" { ");
                for (index, (name, value)) in fields.iter().enumerate() {
                    if index > 0 {
                        self.write(", ");
                    }
                    self.write(&rust_value_ident(name));
                    self.write(": ");
                    self.emit_expr(value);
                }
                if let Some(base) = base {
                    if !fields.is_empty() {
                        self.write(", ");
                    }
                    self.write("..");
                    self.emit_expr(base);
                }
                self.write(" }");
            }
            TypedExprKind::TupleLiteral(elements) => {
                self.write("(");
                for (index, elem) in elements.iter().enumerate() {
                    if index > 0 {
                        self.write(", ");
                    }
                    self.emit_expr(elem);
                }
                self.write(")");
            }
            TypedExprKind::TupleGet { tuple, index } => {
                self.write("(");
                self.emit_expr(tuple);
                self.write(&format!(").{}", index));
            }
            TypedExprKind::MakeEnum {
                enum_name,
                type_args,
                variant,
                named_fields,
                args,
            } => {
                let path = match &expression.ty {
                    Type::LifetimeApp { lifetimes, .. } if !type_args.is_empty() => {
                        let mut parts: Vec<String> = lifetimes
                            .iter()
                            .map(|lt| crate::types::rust_lifetime_ident(lt))
                            .collect();
                        parts.extend(type_args.iter().map(Type::rust_name));
                        format!("{}::<{}>", rust_type_path(enum_name), parts.join(", "))
                    }
                    Type::LifetimeApp { .. } => rust_type_path(enum_name),
                    _ => constructor_path(enum_name, type_args),
                };
                self.write(&format!("{}::{}", path, rust_type_ident(variant)));
                if !named_fields.is_empty() {
                    self.write(" { ");
                    for (index, (field_name, argument)) in
                        named_fields.iter().zip(args.iter()).enumerate()
                    {
                        if index > 0 {
                            self.write(", ");
                        }
                        self.write(&format!("{}: ", rust_value_ident(field_name)));
                        self.emit_expr(argument);
                    }
                    self.write(" }");
                } else if !args.is_empty() {
                    self.write("(");
                    for (index, argument) in args.iter().enumerate() {
                        if index > 0 {
                            self.write(", ");
                        }
                        self.emit_expr(argument);
                    }
                    self.write(")");
                }
            }
            TypedExprKind::Match { scrutinee, arms } => {
                self.write("match ");
                // Rc does not participate in Rust match ergonomics, and a
                // bare deref would be a value place whose bindings move.
                // Borrowing the contents instead reproduces exactly the
                // shared-reference scrutinee shape the checker types
                // bindings against.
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
                self.write(
                    " {
",
                );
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
                    self.write(" => ");
                    self.emit_expression_block(&arm.body);
                    self.local_renames.pop();
                    self.write(
                        ",
",
                    );
                }
                self.indent -= 1;
                self.write_indent();
                self.write("}");
            }
            TypedExprKind::Field { base, field } => {
                self.write("(");
                self.emit_expr(base);
                self.write(").");
                self.write(&rust_value_ident(field));
            }
            TypedExprKind::Ref { mutable, base } => {
                self.write(if *mutable { "&mut " } else { "&" });
                self.write("(");
                self.emit_expr(base);
                self.write(")");
            }
            TypedExprKind::Deref(base) => {
                self.write("(*(");
                self.emit_expr(base);
                self.write("))");
            }
            TypedExprKind::Cast { base, target } => {
                self.write("(");
                self.emit_expr(base);
                self.write(" as ");
                self.write(&target.rust_name());
                self.write(")");
            }
            TypedExprKind::RcNew(inner) => {
                self.write("std::rc::Rc::new(");
                self.emit_expr(inner);
                self.write(")");
            }
            TypedExprKind::RcMutNew(inner) => {
                self.write("std::rc::Rc::new(std::cell::RefCell::new(");
                self.emit_expr(inner);
                self.write("))");
            }
            TypedExprKind::RcMutSet { cell, value } => {
                // Evaluate the replacement value before taking borrow_mut so
                // `(rc-set! c (+ (with-ref c ...) 1))` does not trip RefCell.
                self.write("{ let __lust_val = ");
                self.emit_expr(value);
                self.write("; *(");
                self.emit_expr(cell);
                self.write(").borrow_mut() = __lust_val; }");
            }
            TypedExprKind::RcMutWith {
                cell,
                callback,
                mutable,
            } => {
                if *mutable {
                    self.write("{ let mut __lust_guard = (");
                    self.emit_expr(cell);
                    self.write(").borrow_mut(); ");
                    self.apply_helper_used = true;
                    self.write("crate::__lust_apply1(");
                    self.emit_expr(callback);
                    self.write(", &mut *__lust_guard) }");
                } else {
                    self.write("{ let __lust_guard = (");
                    self.emit_expr(cell);
                    self.write(").borrow(); ");
                    self.apply_helper_used = true;
                    self.write("crate::__lust_apply1(");
                    self.emit_expr(callback);
                    self.write(", &*__lust_guard) }");
                }
            }
            TypedExprKind::ArcNew(inner) => {
                self.write("std::sync::Arc::new(");
                self.emit_expr(inner);
                self.write(")");
            }
            TypedExprKind::ArcMutNew(inner) => {
                self.write("std::sync::Arc::new(std::sync::Mutex::new(");
                self.emit_expr(inner);
                self.write("))");
            }
            TypedExprKind::ArcMutSet { cell, value } => {
                // Evaluate the replacement value before locking so the
                // self-referential replace shape cannot deadlock.
                self.write("{ let __lust_val = ");
                self.emit_expr(value);
                self.write("; *(");
                self.emit_expr(cell);
                self.write(").lock().expect(\"arc-set!: mutex poisoned\") = __lust_val; }");
            }
            TypedExprKind::ArcMutWith { cell, callback } => {
                // The guard lives in the block scope for the whole callback
                // duration; poisoning propagates as a panic here rather
                // than reading potentially inconsistent state silently.
                self.write("{ let mut __lust_guard = (");
                self.emit_expr(cell);
                self.write(").lock().expect(\"with-lock: mutex poisoned\"); ");
                self.apply_helper_used = true;
                self.write("crate::__lust_apply1(");
                self.emit_expr(callback);
                self.write(", &mut *__lust_guard) }");
            }
            TypedExprKind::ThreadSpawn(closure) => {
                // The return type is annotated explicitly because rustc
                // pins an unannotated closure's return type before spawn's
                // own inference can unify it — a body ending in panic would
                // otherwise emit JoinHandle<!> and mismatch the resolved
                // payload type. The annotation is also what makes the
                // never-to-payload coercion a real coercion site.
                let payload = match &expression.ty {
                    crate::types::Type::Thread(inner) => inner.rust_name(),
                    _ => "()".to_owned(),
                };
                self.write("std::thread::spawn({ let __lust_f = ");
                self.emit_expr(closure);
                self.write("; move || -> ");
                self.write(&payload);
                self.write(" { (__lust_f)() } })");
            }
            TypedExprKind::ThreadScope(thunks) => {
                let elem = match &expression.ty {
                    crate::types::Type::Vec(inner) => inner.rust_name(),
                    _ => "()".to_owned(),
                };
                self.write("std::thread::scope(|__lust_scope| { ");
                for (i, thunk) in thunks.iter().enumerate() {
                    self.write(&format!("let __lust_h{} = __lust_scope.spawn(", i));
                    if let TypedExprKind::Closure { body, .. } = &thunk.kind {
                        self.write(&format!("|| -> {} {{ ", elem));
                        self.emit_expr(body);
                        self.write(" }");
                    } else {
                        self.write("{ let __lust_f = ");
                        self.emit_expr(thunk);
                        self.write(&format!("; move || -> {} {{ (__lust_f)() }} }}", elem));
                    }
                    self.write("); ");
                }
                self.write("vec![");
                for i in 0..thunks.len() {
                    if i > 0 {
                        self.write(", ");
                    }
                    self.write(&format!(
                        "__lust_h{}.join().expect(\"thread-scope: worker panicked\")",
                        i
                    ));
                }
                self.write("] })");
            }
            TypedExprKind::ThreadFinished(handle) => {
                self.write("(");
                self.emit_expr(handle);
                self.write(").is_finished()");
            }
            TypedExprKind::ThreadJoin(handle) => {
                // join consumes the handle — emission passes the operand
                // directly, so rustc's move enforcement is the ownership
                // authority. Panic payloads extract string messages when
                // the panic carried one.
                self.write("match (");
                self.emit_expr(handle);
                self.write(").join() { Ok(__lust_v) => crate::Result::Ok(__lust_v), Err(__lust_e) => crate::Result::Err(if let Some(__lust_s) = __lust_e.downcast_ref::<&str>() { __lust_s.to_string() } else if let Some(__lust_s) = __lust_e.downcast_ref::<String>() { __lust_s.clone() } else { \"thread panicked\".to_string() }) }");
            }
            TypedExprKind::Clone(base) => {
                if matches!(base.ty, Type::Ref { .. }) {
                    self.write("((*");
                    self.emit_expr(base);
                    self.write(").clone())");
                } else {
                    self.write("(");
                    self.emit_expr(base);
                    self.write(").clone()");
                }
            }
            TypedExprKind::ToString(base) => {
                self.write("(");
                self.emit_expr(base);
                self.write(").to_string()");
            }
            TypedExprKind::Format { template, args } => {
                self.write("format!(");
                self.write(&escape_string(template));
                for argument in args {
                    self.write(", ");
                    self.emit_expr(argument);
                }
                self.write(")");
            }
            TypedExprKind::Print {
                newline,
                stderr,
                expr,
            } => {
                let placeholder = if expr.ty.is_display() { "{}" } else { "{:?}" };
                if self.browser_abi.is_browser() {
                    // Browser builds route through the JS host import; the
                    // format! borrow matches println!'s non-consuming operand.
                    self.web_host_used = true;
                    self.write("crate::__lust_web::log(&format!(\"");
                    self.write(placeholder);
                    self.write("\", ");
                    self.emit_expr(expr);
                    self.write("), ");
                    self.write(if *stderr { "true" } else { "false" });
                    self.write(", ");
                    self.write(if *newline { "true" } else { "false" });
                    self.write(")");
                } else {
                    self.write(match (*newline, *stderr) {
                        (true, true) => "eprintln!",
                        (false, true) => "eprint!",
                        (true, false) => "println!",
                        (false, false) => "print!",
                    });
                    self.write("(\"");
                    self.write(placeholder);
                    self.write("\", ");
                    self.emit_expr(expr);
                    self.write(")");
                }
            }
            TypedExprKind::Assert(condition) => {
                self.write("assert!(");
                self.emit_expr(condition);
                self.write(")");
            }
            TypedExprKind::Panic(value) => {
                let placeholder = if value.ty.is_display() { "{}" } else { "{:?}" };
                self.write("panic!(\"");
                self.write(placeholder);
                self.write("\", ");
                self.emit_expr(value);
                self.write(")");
            }
            TypedExprKind::Sqrt(value) => {
                self.write("(");
                self.emit_expr(value);
                self.write(").sqrt()");
            }
            TypedExprKind::IncludeStr(path) => {
                self.write(&format!("include_str!({})", escape_string(path)));
            }
            TypedExprKind::IncludeBytes(path) => {
                self.write(&format!("include_bytes!({}).to_vec()", escape_string(path)));
            }
            TypedExprKind::ArrayLiteral { elements, .. } => {
                self.write("[");
                for (i, elem) in elements.iter().enumerate() {
                    if i > 0 {
                        self.write(", ");
                    }
                    self.emit_expr(elem);
                }
                self.write("]");
            }
            TypedExprKind::ArrayRepeat { value, len, .. } => {
                self.write("[");
                self.emit_expr(value);
                self.write(&format!("; {}]", len));
            }
            TypedExprKind::ArrayLen(arr) => {
                self.write("(");
                self.emit_expr(arr);
                self.write(").len()");
            }
            TypedExprKind::ArrayGet { array, index } => {
                self.write("(");
                self.emit_expr(array);
                self.write(")[");
                self.emit_expr(index);
                self.write("]");
            }
            TypedExprKind::ArraySet {
                array,
                index,
                value,
            } => {
                self.write("{ ");
                self.emit_expr(array);
                self.write("[");
                self.emit_expr(index);
                self.write("] = ");
                self.emit_expr(value);
                self.write("; }");
            }
            TypedExprKind::ArrayToVec(arr) => {
                self.write("(");
                self.emit_expr(arr);
                self.write(").to_vec()");
            }
            TypedExprKind::SizeOf(ty) => {
                self.write(&format!("std::mem::size_of::<{}>()", ty.rust_name()));
            }
            TypedExprKind::AlignOf(ty) => {
                self.write(&format!("std::mem::align_of::<{}>()", ty.rust_name()));
            }
            TypedExprKind::ToLeBytes(val) => {
                self.write("(");
                self.emit_expr(val);
                self.write(").to_le_bytes().to_vec()");
            }
            TypedExprKind::Math { op, args } => {
                use crate::typed::MathOp::*;
                let is_f32 = expression.ty == Type::F32;
                match op {
                    Pi => self.write(if is_f32 {
                        "std::f32::consts::PI"
                    } else {
                        "std::f64::consts::PI"
                    }),
                    Tau => self.write(if is_f32 {
                        "std::f32::consts::TAU"
                    } else {
                        "std::f64::consts::TAU"
                    }),
                    Inf => self.write(if is_f32 {
                        "f32::INFINITY"
                    } else {
                        "f64::INFINITY"
                    }),
                    NegInf => self.write(if is_f32 {
                        "f32::NEG_INFINITY"
                    } else {
                        "f64::NEG_INFINITY"
                    }),
                    BitNot => {
                        self.write("!(");
                        self.emit_expr(&args[0]);
                        self.write(")");
                    }
                    BitAnd | BitOr | BitXor | Shl | Shr => {
                        let sym = match op {
                            BitAnd => "&",
                            BitOr => "|",
                            BitXor => "^",
                            Shl => "<<",
                            Shr => ">>",
                            _ => unreachable!(),
                        };
                        self.write("((");
                        self.emit_expr(&args[0]);
                        self.write(&format!(") {} (", sym));
                        self.emit_expr(&args[1]);
                        self.write("))");
                    }
                    IsNan | IsFinite | IsInfinite | Popcount | LeadingZeros | TrailingZeros => {
                        let method = match op {
                            IsNan => "is_nan",
                            IsFinite => "is_finite",
                            IsInfinite => "is_infinite",
                            Popcount => "count_ones",
                            LeadingZeros => "leading_zeros",
                            TrailingZeros => "trailing_zeros",
                            _ => unreachable!(),
                        };
                        self.write("(");
                        self.emit_expr(&args[0]);
                        self.write(&format!(").{}()", method));
                    }
                    DivEuclid | RemEuclid | WrappingAdd | WrappingSub | WrappingMul
                    | SaturatingAdd | SaturatingSub | SaturatingMul => {
                        let method = match op {
                            DivEuclid => "div_euclid",
                            RemEuclid => "rem_euclid",
                            WrappingAdd => "wrapping_add",
                            WrappingSub => "wrapping_sub",
                            WrappingMul => "wrapping_mul",
                            SaturatingAdd => "saturating_add",
                            SaturatingSub => "saturating_sub",
                            SaturatingMul => "saturating_mul",
                            _ => unreachable!(),
                        };
                        self.write("(");
                        self.emit_expr(&args[0]);
                        self.write(&format!(").{}(", method));
                        self.emit_expr(&args[1]);
                        self.write(")");
                    }
                    CheckedAdd | CheckedSub | CheckedMul => {
                        let method = match op {
                            CheckedAdd => "checked_add",
                            CheckedSub => "checked_sub",
                            CheckedMul => "checked_mul",
                            _ => unreachable!(),
                        };
                        self.write("match (");
                        self.emit_expr(&args[0]);
                        self.write(&format!(").{}(", method));
                        self.emit_expr(&args[1]);
                        self.write(") { Some(__lust_v) => crate::Maybe::Some(__lust_v), None => crate::Maybe::None }");
                    }
                    Sin | Cos | Tan | Asin | Acos | Atan | Exp | Log | Floor | Ceil | Round
                    | Abs | ToRadians | ToDegrees => {
                        let method = match op {
                            Sin => "sin",
                            Cos => "cos",
                            Tan => "tan",
                            Asin => "asin",
                            Acos => "acos",
                            Atan => "atan",
                            Exp => "exp",
                            Log => "ln",
                            Floor => "floor",
                            Ceil => "ceil",
                            Round => "round",
                            Abs => "abs",
                            ToRadians => "to_radians",
                            ToDegrees => "to_degrees",
                            _ => unreachable!(),
                        };
                        self.write("(");
                        self.emit_expr(&args[0]);
                        self.write(&format!(").{}()", method));
                    }
                    Atan2 | Pow | Min | Max => {
                        let method = match op {
                            Atan2 => "atan2",
                            Pow => "powf",
                            Min => "min",
                            Max => "max",
                            _ => unreachable!(),
                        };
                        self.write("(");
                        self.emit_expr(&args[0]);
                        self.write(&format!(").{}(", method));
                        self.emit_expr(&args[1]);
                        self.write(")");
                    }
                    Clamp => {
                        self.write("(");
                        self.emit_expr(&args[0]);
                        self.write(").clamp(");
                        self.emit_expr(&args[1]);
                        self.write(", ");
                        self.emit_expr(&args[2]);
                        self.write(")");
                    }
                    Lerp => {
                        self.write("{ let __lust_a = ");
                        self.emit_expr(&args[0]);
                        self.write("; let __lust_b = ");
                        self.emit_expr(&args[1]);
                        self.write("; let __lust_t = ");
                        self.emit_expr(&args[2]);
                        self.write("; __lust_a + (__lust_b - __lust_a) * __lust_t }");
                    }
                }
            }
        }
        self.record(start, expression.span);
    }
}
