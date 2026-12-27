use lust::format::format_program_with_comments;
use lust::lexer::lex;
use lust::ownership::analyze_ownership;
use lust::parser::parse_source;
use lust::pipeline::compile_source;
use lust::source::SourceFile;

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn pick<'a>(&mut self, items: &'a [&'a str]) -> &'a str {
        items[(self.next() as usize) % items.len()]
    }

    fn range(&mut self, max: usize) -> usize {
        (self.next() as usize) % max
    }
}

fn gen_expr(rng: &mut Rng, depth: usize) -> String {
    if depth == 0 {
        return rng
            .pick(&[
                "0", "1", "-7", "3.5", "true", "false", "\"hi\"", "'a'", "x", "pass",
            ])
            .to_owned();
    }
    match rng.range(9) {
        0 => format!(
            "({} {} {})",
            rng.pick(&["+", "-", "*", "<", "<=", "=", "!="]),
            gen_expr(rng, depth - 1),
            gen_expr(rng, depth - 1)
        ),
        1 => format!(
            "(if {} {} {})",
            gen_expr(rng, depth - 1),
            gen_expr(rng, depth - 1),
            gen_expr(rng, depth - 1)
        ),
        2 => format!(
            "(let ((v i64 {})) {})",
            gen_expr(rng, depth - 1),
            gen_expr(rng, depth - 1)
        ),
        3 => format!(
            "(do {} {})",
            gen_expr(rng, depth - 1),
            gen_expr(rng, depth - 1)
        ),
        4 => format!(
            "(match {} ((Some v) {}) ((None) {}))",
            gen_expr(rng, depth - 1),
            gen_expr(rng, depth - 1),
            gen_expr(rng, depth - 1)
        ),
        5 => format!(
            "(tuple {} {})",
            gen_expr(rng, depth - 1),
            gen_expr(rng, depth - 1)
        ),
        6 => format!(
            "(letrec ((r ((n i64)) i64 {})) (r 1))",
            gen_expr(rng, depth - 1)
        ),
        7 => format!("(fn ((a i64)) {})", gen_expr(rng, depth - 1)),
        _ => format!(
            "(vector i64 {} {})",
            gen_expr(rng, depth - 1),
            gen_expr(rng, depth - 1)
        ),
    }
}

fn gen_program(rng: &mut Rng) -> String {
    let mut forms = Vec::new();
    let count = 1 + rng.range(4);
    for i in 0..count {
        match rng.range(6) {
            0 => forms.push(format!("(defstruct S{} (a i64) (b string))", i)),
            1 => forms.push(format!("(defenum E{} (A i64) (B (x i64) (y bool)) (C))", i)),
            2 => forms.push(format!(
                "(defconst c{} i64 {})",
                i,
                rng.pick(&["0", "1", "42"])
            )),
            3 => forms.push(format!("(deftype T{} (Maybe i64))", i)),
            4 => forms.push(format!(
                ";; generated fn {i}\n(defn f{i} ((x i64)) i64 (effects pure)\n  {})",
                gen_expr(rng, 2)
            )),
            _ => forms.push(format!("(defn main () unit\n  {})", gen_expr(rng, 2))),
        }
    }
    forms.join("\n\n")
}

fn mutate_corrupt(rng: &mut Rng, src: &str) -> String {
    let mut chars: Vec<char> = src.chars().collect();
    if chars.is_empty() {
        return src.to_owned();
    }
    let idx = rng.range(chars.len());
    match rng.range(5) {
        0 => {
            chars.remove(idx);
        }
        1 => chars.insert(idx, '('),
        2 => chars.insert(idx, ')'),
        3 => chars.insert(idx, '"'),
        _ => chars.insert(idx, ';'),
    }
    chars.into_iter().collect()
}

#[test]
fn grammar_fuzzer_zero_panics_and_formatter_idempotence() {
    let mut rng = Rng(0x5eed_c0de_f00d_babe);
    for seed in 0..500 {
        let src = gen_program(&mut rng);
        let _ = lex(&src);
        let sf = SourceFile::new(format!("fuzz_{seed}.lust"), src.clone());
        let parsed = parse_source(&sf);
        if !parsed
            .diagnostics
            .iter()
            .any(|d| d.severity == lust::diagnostic::Severity::Error)
        {
            let once = format_program_with_comments(&parsed.expressions, &parsed.comments, &sf);
            let sf2 = SourceFile::new(format!("fuzz_{seed}.lust"), once.clone());
            let parsed2 = parse_source(&sf2);
            let twice = format_program_with_comments(&parsed2.expressions, &parsed2.comments, &sf2);
            assert_eq!(
                once, twice,
                "formatter not idempotent on seed {seed}\nsrc:\n{src}\nonce:\n{once}\ntwice:\n{twice}"
            );
        }
        let _ = compile_source(format!("fuzz_{seed}.lust"), src.clone());

        let mutated = mutate_corrupt(&mut rng, &src);
        let _ = lex(&mutated);
        let msf = SourceFile::new(format!("fuzz_mut_{seed}.lust"), mutated.clone());
        let _ = parse_source(&msf);
        let _ = compile_source(format!("fuzz_mut_{seed}.lust"), mutated);
    }
}

#[test]
fn mutation_tests_exhaustiveness_and_ownership_hints() {
    let base = "(defenum Color (Red) (Green) (Blue))\n(defn code ((c Color)) i64\n  (match c\n    ((Red) 1)\n    ((Green) 2)\n    ((Blue) 3)))\n";
    let ok = compile_source("exhaust.lust", base);
    assert!(!ok.has_errors(), "{:?}", ok.diagnostics);

    for arm in ["((Red) 1)", "((Green) 2)", "((Blue) 3)"] {
        let mutated = base.replace(arm, "");
        let res = compile_source("exhaust_mut.lust", mutated);
        assert!(
            res.diagnostics.iter().any(|d| d.code == "LST3029"),
            "dropping arm {arm} must trigger LST3029: {:?}",
            res.diagnostics
        );
        let with_wild = base.replace(arm, "(_ 0)");
        let healed = compile_source("exhaust_wild.lust", with_wild);
        assert!(
            !healed.diagnostics.iter().any(|d| d.code == "LST3029"),
            "wildcard must heal LST3029: {:?}",
            healed.diagnostics
        );
    }

    let borrow_src = "(defn peek-len ((s string)) usize (len s))\n(defn main () unit (println (peek-len (string \"a\"))))\n";
    let borrow_res = compile_source("borrow.lust", borrow_src);
    let (hints, _) = analyze_ownership(&borrow_res.checked.unwrap().program);
    assert!(
        hints
            .iter()
            .any(|h| h.kind == "borrow-param" && h.target == "s"),
        "expected borrow-param hint: {hints:?}"
    );

    let move_src = "(defn consume ((s string)) string s)\n(defn main () unit (println (consume (string \"a\"))))\n";
    let move_res = compile_source("move.lust", move_src);
    let (move_hints, _) = analyze_ownership(&move_res.checked.unwrap().program);
    assert!(
        !move_hints.iter().any(|h| h.kind == "borrow-param"),
        "moving parameter must not emit borrow-param hint: {move_hints:?}"
    );

    let clone_src = "(defn dup ((x i64)) i64 (+ (clone x) 1))\n";
    let clone_res = compile_source("clone.lust", clone_src);
    let (_, clone_diags) = analyze_ownership(&clone_res.checked.unwrap().program);
    assert!(
        clone_diags.iter().any(|d| d.code == "LST3502"),
        "expected LST3502 on Copy clone: {clone_diags:?}"
    );
}

#[test]
fn patch_rollback_and_trait_thread_scope_fuzz_invariants() {
    let mut rng = Rng(0xcafe_babe_1234_5678);
    let samples = [
        "(deftrait Meas (size ((s (ref Self))) i64))\n(defstruct Boxed (v i64))\n(impl Meas for Boxed (size ((s (ref Boxed))) i64 (field (deref s) v)))\n(defn total ((T Meas)) ((x (ref T))) i64 (size x))\n(defn main () unit (let ((b Boxed (make Boxed (v 3)))) (println (total (ref b)))))",
        "(defn main () unit (let ((xs (vec i64) (vector i64 1 2 3))) (let ((out (vec i64) (thread-scope (fn () (at xs 0)) (fn () (at xs 1))))) (println (len out)))))",
    ];
    for (i, src) in samples.iter().enumerate() {
        let compiled = compile_source(format!("v6_fuzz_{i}.lust"), (*src).to_owned());
        assert!(!compiled.has_errors(), "{:?}", compiled.diagnostics);
        let sf = SourceFile::new(format!("v6_fuzz_{i}.lust"), (*src).to_owned());
        let parsed = parse_source(&sf);
        let once = format_program_with_comments(&parsed.expressions, &parsed.comments, &sf);
        let sf2 = SourceFile::new(format!("v6_fuzz_{i}.lust"), once.clone());
        let parsed2 = parse_source(&sf2);
        let twice = format_program_with_comments(&parsed2.expressions, &parsed2.comments, &sf2);
        assert_eq!(once, twice);
    }

    let original = "(defn f ((x i64)) i64 (+ x 1))\n(defn main () unit (println (f 1)))\n";
    let base_hash = lust::patch::sha256_hex(original);
    let bad_ops = serde_json::json!({
        "schemaVersion": 1,
        "baseSha256": "0".repeat(64),
        "operations": [{ "op": "rename", "id": "function/f", "newName": "g" }]
    });
    let (doc, diags) = lust::patch::parse_patch_document(&bad_ops);
    assert!(diags.is_empty());
    let outcome = lust::patch::patch_source("t.lust", original, &doc.unwrap());
    assert!(
        outcome.diagnostics.iter().any(|d| d.code == "LST8002"),
        "stale baseSha256 must fail with LST8002: {:?}",
        outcome.diagnostics
    );
    assert!(outcome.patched_text.is_none());

    let overlap_ops = serde_json::json!({
        "schemaVersion": 1,
        "baseSha256": base_hash,
        "operations": [
            { "op": "replace", "span": { "startByte": 0, "endByte": 10 }, "text": "x" },
            { "op": "replace", "span": { "startByte": 5, "endByte": 15 }, "text": "y" }
        ]
    });
    let (odoc, odiags) = lust::patch::parse_patch_document(&overlap_ops);
    assert!(odiags.is_empty());
    let oout = lust::patch::patch_source("t.lust", original, &odoc.unwrap());
    assert!(!oout.diagnostics.is_empty());
    assert!(oout.patched_text.is_none());

    for _ in 0..100 {
        let mut s = original.to_owned();
        let pos = rng.range(s.len().max(1));
        if s.is_char_boundary(pos) {
            s.insert(pos, if rng.range(2) == 0 { '(' } else { ')' });
        }
        let _ = compile_source("fuzz_patch.lust", s);
    }
}

#[test]
fn v7_p3_effects_soundness_and_extract_roundtrip_invariants() {
    let mut rng = Rng(0x7000_cafe_1337_beef);
    // Effect soundness: IO inside unwind-protect cleanup must propagate transitively.
    let src = "(defn log-it () unit (println \"x\"))\n(defn wrap () unit (unwind-protect pass (log-it)))\n(defn main () unit (wrap))\n";
    let compiled = compile_source("eff.lust", src);
    assert!(!compiled.has_errors(), "{:?}", compiled.diagnostics);
    let effects = lust::effects::infer_program_effects(&compiled.checked.unwrap().program);
    assert_ne!(
        effects.get("wrap").copied().unwrap_or(0) & lust::effects::EFFECT_IO,
        0
    );

    // Extract-function inferred params + returnType round-trips cleanly.
    let ex_src =
        "(defn f ((a i64) (b i64)) i64 (+ a (* b 3)))\n(defn main () unit (println (f 2 4)))\n";
    let start = ex_src.find("(+ a (* b 3))").unwrap();
    let end = start + "(+ a (* b 3))".len();
    let doc_j = serde_json::json!({
        "schemaVersion": 1,
        "operations": [{
            "op": "extract-function",
            "span": { "startByte": start, "endByte": end },
            "name": "lin"
        }]
    });
    let (doc, diags) = lust::patch::parse_patch_document(&doc_j);
    assert!(diags.is_empty(), "{diags:?}");
    let out = lust::patch::patch_source("ex.lust", ex_src, &doc.unwrap());
    assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);
    let patched = out.patched_text.unwrap();
    assert!(
        patched.contains("(defn lin ((a i64) (b i64)) i64"),
        "{patched}"
    );

    // SourceFile::line_col stays monotonic across 200 random Unicode + ASCII inputs.
    let alphabet = ['a', 'é', '🔥', '\n', '(', ')', ' ', 'λ'];
    for _ in 0..200 {
        let len = rng.range(64) + 1;
        let mut s = String::new();
        for _ in 0..len {
            s.push(alphabet[rng.range(alphabet.len())]);
        }
        let sf = SourceFile::new("u.lust", s);
        let mut prev = (1usize, 1usize);
        for (idx, _) in sf.text.char_indices() {
            let cur = sf.line_col(idx);
            assert!(
                cur >= prev,
                "non-monotonic line_col at {idx}: {prev:?} > {cur:?}"
            );
            prev = cur;
        }
    }
}

#[test]
fn v9_p3_differential_separate_and_lsp_unicode_fuzz() {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::process::{Command, Stdio};
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let cache = root.join("cache");

    // 1. Differential equivalence: --separate vs single-crate build on a multi-file package.
    let proj = root.join("diff_proj");
    std::fs::create_dir_all(&proj).unwrap();
    std::fs::write(
        proj.join("libmod.lust"),
        "(defn pub compute ((x i64)) (Result bigint string)\n  (let ((b bigint (bigint x)))\n    (Ok (big-add (big-mul b b) (bigint 7)))))\n",
    )
    .unwrap();
    std::fs::write(
        proj.join("main.lust"),
        "(mod libmod)\n(defn main () unit\n  (match (libmod/compute 9)\n    ((Ok v) (println (big-to-string v)))\n    ((Err e) (println e))))\n",
    )
    .unwrap();
    let bin_a = root.join("diff_single");
    let bin_b = root.join("diff_sep");
    let b1 = Command::new(env!("CARGO_BIN_EXE_lust"))
        .args([
            "build",
            proj.join("main.lust").to_str().unwrap(),
            "-o",
            bin_a.to_str().unwrap(),
            "--json",
        ])
        .env("LUST_CACHE_DIR", &cache)
        .current_dir(&proj)
        .output()
        .unwrap();
    let b2 = Command::new(env!("CARGO_BIN_EXE_lust"))
        .args([
            "build",
            proj.join("main.lust").to_str().unwrap(),
            "--separate",
            "-o",
            bin_b.to_str().unwrap(),
            "--json",
        ])
        .env("LUST_CACHE_DIR", &cache)
        .current_dir(&proj)
        .output()
        .unwrap();
    assert!(b1.status.success() && b2.status.success());
    let j2: serde_json::Value = serde_json::from_slice(&b2.stdout).unwrap();
    assert_eq!(j2["separate"], true, "{j2}");
    let out_a = Command::new(&bin_a).output().unwrap();
    let out_b = Command::new(&bin_b).output().unwrap();
    assert_eq!(out_a.status.code(), out_b.status.code());
    assert_eq!(out_a.stdout, out_b.stdout);
    assert_eq!(String::from_utf8_lossy(&out_a.stdout), "88\n");

    // 2. Deterministic Unicode incremental didChange fuzzing over live stdio LSP.
    let lsp_file = root.join("uni.lust");
    let init_src = "(defn main () unit\n  (println \"héllo 🔥 λ\"))\n";
    std::fs::write(&lsp_file, init_src).unwrap();
    let uri = format!("file://{}", lsp_file.display());
    let mut child = Command::new(env!("CARGO_BIN_EXE_lust"))
        .arg("lsp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut reader = BufReader::new(child.stdout.take().unwrap());
    let send = |stdin: &mut std::process::ChildStdin, msg: &serde_json::Value| {
        let body = serde_json::to_vec(msg).unwrap();
        write!(stdin, "Content-Length: {}\r\n\r\n", body.len()).unwrap();
        stdin.write_all(&body).unwrap();
        stdin.flush().unwrap();
    };
    let recv_id =
        |reader: &mut BufReader<std::process::ChildStdout>, want_id: i64| -> serde_json::Value {
            loop {
                let mut len = 0usize;
                loop {
                    let mut line = String::new();
                    assert!(reader.read_line(&mut line).unwrap() > 0);
                    let t = line.trim();
                    if t.is_empty() {
                        break;
                    }
                    if let Some(v) = t.strip_prefix("Content-Length:") {
                        len = v.trim().parse().unwrap();
                    }
                }
                let mut buf = vec![0u8; len];
                reader.read_exact(&mut buf).unwrap();
                let v: serde_json::Value = serde_json::from_slice(&buf).unwrap();
                if v.get("id").and_then(serde_json::Value::as_i64) == Some(want_id) {
                    return v;
                }
            }
        };
    send(
        &mut stdin,
        &serde_json::json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}),
    );
    let _ = recv_id(&mut reader, 1);
    send(
        &mut stdin,
        &serde_json::json!({
            "jsonrpc":"2.0","method":"textDocument/didOpen",
            "params":{"textDocument":{"uri":uri,"languageId":"lust","version":1,"text":init_src}}
        }),
    );
    let mut rng = Rng(0x9000_d1ff_cafe_4242);
    let inserts = ["é", "🔥", "λ", " ", "x"];
    for step in 0..40i64 {
        let ins = inserts[rng.range(inserts.len())];
        let line = rng.range(2);
        let ch = rng.range(10);
        send(
            &mut stdin,
            &serde_json::json!({
                "jsonrpc":"2.0","method":"textDocument/didChange",
                "params":{
                    "textDocument":{"uri":uri,"version":step + 2},
                    "contentChanges":[{"range":{"start":{"line":line,"character":ch},"end":{"line":line,"character":ch}},"text":ins}]
                }
            }),
        );
        let id = step + 10;
        send(
            &mut stdin,
            &serde_json::json!({
                "jsonrpc":"2.0","id":id,"method":"textDocument/foldingRange",
                "params":{"textDocument":{"uri":uri}}
            }),
        );
        let resp = recv_id(&mut reader, id);
        assert!(resp["result"].is_array(), "{resp}");
    }
    send(
        &mut stdin,
        &serde_json::json!({"jsonrpc":"2.0","id":999,"method":"shutdown","params":{}}),
    );
    let _ = recv_id(&mut reader, 999);
    send(
        &mut stdin,
        &serde_json::json!({"jsonrpc":"2.0","method":"exit","params":{}}),
    );
    assert!(child.wait().unwrap().success());
}

#[test]
fn v11_p2_differential_for_iterable_emit_and_bench() {
    use lust::codegen::{EmitOptions, emit_rust_with_emit_options};
    use std::collections::HashMap;
    use std::process::Command;

    // 1. EmitOptions structural contract matrix (no string-rewriting drift).
    let emit_src = "(defn pub helper () i64 42)\n(defn main () unit\n  (let ((b bigint (bigint (helper))) (pv (pvec i64) (pvec i64 1 2)))\n    (println (big-to-string (ref b)))\n    (println (pvec-len (ref pv)))))\n";
    let compiled = compile_source("emit_opts.lust", emit_src);
    assert!(!compiled.has_errors(), "{:?}", compiled.diagnostics);
    let prog = &compiled.checked.as_ref().unwrap().program;
    let empty_mods = HashMap::new();
    let full = emit_rust_with_emit_options(prog, emit_src, &empty_mods, EmitOptions::default());
    let lean = emit_rust_with_emit_options(
        prog,
        emit_src,
        &empty_mods,
        EmitOptions {
            export_pub: false,
            module_export_pub: true,
            emit_mod_decls: false,
            emit_prelude: false,
            emit_runtime: false,
        },
    );
    let exported = emit_rust_with_emit_options(
        prog,
        emit_src,
        &empty_mods,
        EmitOptions {
            export_pub: true,
            ..EmitOptions::default()
        },
    );
    assert!(full.code.contains("struct LustBigInt"));
    assert!(
        !lean.code.contains("struct LustBigInt"),
        "emit_runtime: false must omit demand-emitted bigint runtime"
    );
    assert!(lean.code.len() < full.code.len());
    assert!(exported.code.contains("pub fn helper"));
    assert!(!lean.code.contains("pub fn helper"));
    assert!(!full.code.contains("pub fn helper"));

    // 2. Differential for / Iterable / pvec / plist / defgen equivalence across 50 seeds,
    //    plus --separate vs single-crate equivalence on a multi-module Iterable + bigint project.
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let cache = root.join("cache");
    let proj = root.join("iter_diff");
    std::fs::create_dir_all(&proj).unwrap();
    std::fs::write(
        proj.join("bag.lust"),
        r#"(deftrait pub Iterable
  (type Item)
  (iter ((self (ref Self))) (vec (assoc Self Item))))

(defstruct pub Bag
  (items (vec i64)))

(impl Iterable for Bag
  (type Item i64)
  (iter ((self (ref Bag))) (vec i64)
    (clone (field (deref self) items))))

(defgen pub emit-items ((xs (vec i64))) i64
  (let ((mut i usize 0))
    (while (< i (len xs))
      (yield (at xs i))
      (set! i (+ i 1)))))

(defn pub hash-vec ((xs (ref (vec i64)))) i64
  (let ((mut acc i64 17))
    (for ((x (ref i64)) xs)
      (set! acc (+ (* acc 31) (deref x))))
    acc))

(defn pub hash-pvec ((xs (ref (pvec i64)))) i64
  (let ((mut acc i64 17))
    (for ((x i64) xs)
      (set! acc (+ (* acc 31) x)))
    acc))

(defn pub hash-plist ((xs (ref (plist i64)))) i64
  (let ((mut acc i64 17))
    (for ((x i64) xs)
      (set! acc (+ (* acc 31) x)))
    acc))

(defn pub hash-bag ((b (ref Bag))) i64
  (let ((mut acc i64 17))
    (for ((x i64) b)
      (set! acc (+ (* acc 31) x)))
    acc))

(defn pub hash-gen ((xs (vec i64))) i64
  (let ((mut acc i64 17))
    (for ((x i64) (emit-items xs))
      (set! acc (+ (* acc 31) x)))
    acc))
"#,
    )
    .unwrap();
    std::fs::write(
        proj.join("main.lust"),
        r#"(mod bag)

(defn main () unit
  (let ((mut state i64 1234567) (mut total bigint 0) (mut trial i64 0))
    (while (< trial 50)
      (let ((n usize (as (% (abs state) 12) usize))
            (mut v (vec i64) (vector i64))
            (mut pv (pvec i64) (pvec i64))
            (mut pl (plist i64) (plist i64))
            (mut i usize 0))
        (while (< i n)
          (set! state (% (+ (* state 1103515245) 12345) 2147483647))
          (let ((val i64 (- (% state 97) 48)))
            (push! v val)
            (set! pv (pvec-push pv val)))
          (set! i (+ i 1)))
        (let ((mut ri usize (len v)))
          (while (> ri 0)
            (set! ri (- ri 1))
            (set! pl (plist-cons (at v ri) pl))))
        (let ((hv i64 (bag/hash-vec (ref v)))
              (hpv i64 (bag/hash-pvec (ref pv)))
              (hpl i64 (bag/hash-plist (ref pl)))
              (hgen i64 (bag/hash-gen (clone v)))
              (b bag/Bag (make bag/Bag (items v))))
          (let ((hbag i64 (bag/hash-bag (ref b))))
            (assert (= hv hpv))
            (assert (= hv hpl))
            (assert (= hv hbag))
            (assert (= hv hgen))
            (set! total (big-add total (bigint hv))))))
      (set! trial (+ trial 1)))
    (println (big-to-string (ref total)))))
"#,
    )
    .unwrap();
    let bin_single = root.join("iter_single");
    let bin_sep = root.join("iter_sep");
    let b1 = Command::new(env!("CARGO_BIN_EXE_lust"))
        .args([
            "build",
            proj.join("main.lust").to_str().unwrap(),
            "-o",
            bin_single.to_str().unwrap(),
            "--json",
        ])
        .env("LUST_CACHE_DIR", &cache)
        .current_dir(&proj)
        .output()
        .unwrap();
    let b2 = Command::new(env!("CARGO_BIN_EXE_lust"))
        .args([
            "build",
            proj.join("main.lust").to_str().unwrap(),
            "--separate",
            "-o",
            bin_sep.to_str().unwrap(),
            "--json",
        ])
        .env("LUST_CACHE_DIR", &cache)
        .current_dir(&proj)
        .output()
        .unwrap();
    assert!(
        b1.status.success(),
        "single build failed: {}",
        String::from_utf8_lossy(&b1.stdout)
    );
    assert!(
        b2.status.success(),
        "separate build failed: {}",
        String::from_utf8_lossy(&b2.stdout)
    );
    let o1 = Command::new(&bin_single).output().unwrap();
    let o2 = Command::new(&bin_sep).output().unwrap();
    assert_eq!(o1.status.code(), Some(0));
    assert_eq!(o1.status.code(), o2.status.code());
    assert_eq!(o1.stdout, o2.stdout);

    // Also verify emit_mod_decls: false on the multi-module project.
    let mod_compiled = lust::pipeline::compile_project_with_options(
        &proj.join("main.lust"),
        HashMap::new(),
        None,
        false,
    );
    assert!(!mod_compiled.has_errors(), "{:?}", mod_compiled.diagnostics);
    let mod_sources: HashMap<String, String> = mod_compiled
        .files
        .iter()
        .map(|(k, sf)| (k.clone(), sf.text.clone()))
        .collect();
    let with_mods = emit_rust_with_emit_options(
        &mod_compiled.checked.as_ref().unwrap().program,
        &mod_compiled.source.text,
        &mod_sources,
        EmitOptions::default(),
    );
    let without_mods = emit_rust_with_emit_options(
        &mod_compiled.checked.as_ref().unwrap().program,
        &mod_compiled.source.text,
        &mod_sources,
        EmitOptions {
            emit_mod_decls: false,
            module_export_pub: true,
            ..EmitOptions::default()
        },
    );
    assert!(with_mods.code.contains("mod bag;"), "{}", with_mods.code);
    assert!(!without_mods.code.contains("mod bag;"));
    let bag_mod = without_mods
        .modules
        .iter()
        .find(|m| m.file_name == "bag.rs")
        .expect("bag.rs module emitted");
    assert!(bag_mod.code.contains("pub fn hash_bag"), "{}", bag_mod.code);

    // 3. Headless-deterministic `lust test --bench --seed` regression check.
    let bench_file = root.join("det_bench.lust");
    std::fs::write(
        &bench_file,
        r#"(defn fib-iter ((n i64)) i64
  (let ((mut a i64 0) (mut b i64 1) (mut i i64 0))
    (while (< i n)
      (let ((next i64 (+ a b)))
        (set! a b)
        (set! b next))
      (set! i (+ i 1)))
    a))

(deftest fib-and-seeded-prop
  (assert (= (fib-iter 30) 832040))
  (prop-check "add-commutes" 40
    (fn ((seed u64))
      (let ((x i64 (prop-int seed -1000 1000))
            (y i64 (prop-int (+ seed 17) -1000 1000)))
        (= (+ x y) (+ y x))))))
"#,
    )
    .unwrap();
    let run_bench = || -> serde_json::Value {
        let out = Command::new(env!("CARGO_BIN_EXE_lust"))
            .args([
                "test",
                bench_file.to_str().unwrap(),
                "--bench",
                "--bench-iters",
                "3",
                "--seed",
                "202511",
                "--json",
            ])
            .env("LUST_CACHE_DIR", &cache)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "bench failed: {}",
            String::from_utf8_lossy(&out.stdout)
        );
        serde_json::from_slice(&out.stdout).unwrap()
    };
    let r1 = run_bench();
    let r2 = run_bench();
    assert_eq!(r1["ok"], true, "{r1}");
    assert_eq!(r2["ok"], true, "{r2}");
    assert_eq!(r1["passed"], r2["passed"]);
    assert_eq!(r1["failed"], 0);
    assert_eq!(r1["bench"]["iterations"], 3);
    assert_eq!(r1["bench"]["release"], true);
    let ms = r1["tests"][0]["suiteBestMs"].as_f64().unwrap();
    assert!(ms.is_finite() && ms >= 0.0, "unexpected suiteBestMs: {ms}");
}

#[test]
fn v12_p3_cross_protocol_parity_etag_and_cancel_fuzz() {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::process::{Command, Stdio};

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let file = root.join("parity.lust");
    let src =
        "(defn helper ((x i64)) i64 (+ (clone x) 1))\n(defn main () unit (println (helper 41)))\n";
    std::fs::write(&file, src).unwrap();
    let uri = format!("file://{}", file.display());

    // 1. CLI check envelope.
    let cli_out = Command::new(env!("CARGO_BIN_EXE_lust"))
        .args(["check", file.to_str().unwrap(), "--json"])
        .output()
        .unwrap();
    let cli_json: serde_json::Value = serde_json::from_slice(&cli_out.stdout).unwrap();
    let cli_etag = cli_json["etag"].as_str().expect("cli etag").to_owned();
    let cli_codes: Vec<&str> = cli_json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|d| d["code"].as_str())
        .collect();
    assert!(cli_codes.contains(&"LST3502"), "{cli_json}");

    // 2. MCP parity + etag->patch chaining + stale-etag rejection + 20-round cancel fuzz.
    let mut mcp = Command::new(env!("CARGO_BIN_EXE_lust"))
        .arg("mcp")
        .current_dir(root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut min = mcp.stdin.take().unwrap();
    let mut mrd = BufReader::new(mcp.stdout.take().unwrap());
    let msend = |stdin: &mut std::process::ChildStdin, msg: &serde_json::Value| {
        writeln!(stdin, "{}", serde_json::to_string(msg).unwrap()).unwrap();
        stdin.flush().unwrap();
    };
    let mrecv =
        |reader: &mut BufReader<std::process::ChildStdout>, want_id: i64| -> serde_json::Value {
            loop {
                let mut line = String::new();
                assert!(reader.read_line(&mut line).unwrap() > 0);
                let v: serde_json::Value = serde_json::from_str(&line).unwrap();
                if v.get("id").and_then(serde_json::Value::as_i64) == Some(want_id) {
                    return v;
                }
            }
        };
    msend(
        &mut min,
        &serde_json::json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}),
    );
    let minit = mrecv(&mut mrd, 1);
    let msid = minit["result"]["sessionId"]
        .as_str()
        .expect("mcp sessionId")
        .to_owned();
    msend(
        &mut min,
        &serde_json::json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"check","arguments":{"path":file.to_str().unwrap()}}}),
    );
    let mcheck = mrecv(&mut mrd, 2);
    let msc = &mcheck["result"]["structuredContent"];
    assert_eq!(msc["sessionId"], msid);
    assert_eq!(msc["etag"], cli_etag);
    let mcp_codes: Vec<&str> = msc["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|d| d["code"].as_str())
        .collect();
    assert_eq!(mcp_codes, cli_codes);

    // Chain inspect etag -> patch via etag alias -> verify new etag -> reject stale etag.
    msend(
        &mut min,
        &serde_json::json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"patch","arguments":{"path":file.to_str().unwrap(),"etag":cli_etag,"operations":[{"op":"rename","id":"function/helper","newName":"inc"}]}}}),
    );
    let mpatch = mrecv(&mut mrd, 3);
    assert_eq!(
        mpatch["result"]["structuredContent"]["ok"], true,
        "{mpatch}"
    );
    let new_etag = mpatch["result"]["structuredContent"]["patchedSha256"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_ne!(new_etag, cli_etag);

    msend(
        &mut min,
        &serde_json::json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"patch","arguments":{"path":file.to_str().unwrap(),"etag":cli_etag,"operations":[{"op":"rename","id":"function/inc","newName":"inc2"}]}}}),
    );
    let mstale = mrecv(&mut mrd, 4);
    assert_eq!(mstale["result"]["isError"], true, "{mstale}");
    assert!(
        mstale["result"]["structuredContent"]["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "LST8002"),
        "{mstale}"
    );

    // 20-round deterministic MCP cancellation fuzzing.
    for i in 100..120i64 {
        msend(
            &mut min,
            &serde_json::json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":i}}),
        );
        msend(
            &mut min,
            &serde_json::json!({"jsonrpc":"2.0","id":i,"method":"tools/call","params":{"name":"explain","arguments":{"code":"LST3502"}}}),
        );
        let resp = mrecv(&mut mrd, i);
        assert_eq!(resp["error"]["code"], -32800, "{resp}");
    }
    msend(
        &mut min,
        &serde_json::json!({"jsonrpc":"2.0","id":200,"method":"tools/call","params":{"name":"explain","arguments":{"code":"LST3502"}}}),
    );
    let alive = mrecv(&mut mrd, 200);
    assert_eq!(alive["result"]["isError"], false);
    drop(min);
    assert!(mcp.wait().unwrap().success());

    // 3. LSP parity (etag, diagnostic codes, lust://diagnostics href) + 20-round cancel fuzz.
    let updated_src = std::fs::read_to_string(&file).unwrap();
    let mut lsp = Command::new(env!("CARGO_BIN_EXE_lust"))
        .arg("lsp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut lin = lsp.stdin.take().unwrap();
    let mut lrd = BufReader::new(lsp.stdout.take().unwrap());
    let lsend = |stdin: &mut std::process::ChildStdin, msg: &serde_json::Value| {
        let body = serde_json::to_vec(msg).unwrap();
        write!(stdin, "Content-Length: {}\r\n\r\n", body.len()).unwrap();
        stdin.write_all(&body).unwrap();
        stdin.flush().unwrap();
    };
    let lrecv =
        |reader: &mut BufReader<std::process::ChildStdout>, want_id: i64| -> serde_json::Value {
            loop {
                let mut len = 0usize;
                loop {
                    let mut line = String::new();
                    assert!(reader.read_line(&mut line).unwrap() > 0);
                    let t = line.trim();
                    if t.is_empty() {
                        break;
                    }
                    if let Some(v) = t.strip_prefix("Content-Length:") {
                        len = v.trim().parse().unwrap();
                    }
                }
                let mut buf = vec![0u8; len];
                reader.read_exact(&mut buf).unwrap();
                let v: serde_json::Value = serde_json::from_slice(&buf).unwrap();
                if v.get("id").and_then(serde_json::Value::as_i64) == Some(want_id) {
                    return v;
                }
            }
        };
    lsend(
        &mut lin,
        &serde_json::json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}),
    );
    let linit = lrecv(&mut lrd, 1);
    let lsid = linit["result"]["sessionId"]
        .as_str()
        .expect("lsp sessionId")
        .to_owned();
    lsend(
        &mut lin,
        &serde_json::json!({
            "jsonrpc":"2.0","method":"textDocument/didOpen",
            "params":{"textDocument":{"uri":uri,"languageId":"lust","version":1,"text":updated_src}}
        }),
    );
    lsend(
        &mut lin,
        &serde_json::json!({"jsonrpc":"2.0","id":2,"method":"textDocument/diagnostic","params":{"textDocument":{"uri":uri}}}),
    );
    let ldiag = lrecv(&mut lrd, 2);
    assert_eq!(ldiag["result"]["sessionId"], lsid);
    assert_eq!(ldiag["result"]["etag"], new_etag);
    let lsp_codes: Vec<&str> = ldiag["result"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|d| d["code"].as_str())
        .collect();
    assert_eq!(lsp_codes, cli_codes);
    for i in 100..120i64 {
        lsend(
            &mut lin,
            &serde_json::json!({"jsonrpc":"2.0","method":"$/cancelRequest","params":{"id":i}}),
        );
        lsend(
            &mut lin,
            &serde_json::json!({"jsonrpc":"2.0","id":i,"method":"textDocument/hover","params":{"textDocument":{"uri":uri},"position":{"line":0,"character":6}}}),
        );
        let resp = lrecv(&mut lrd, i);
        assert_eq!(resp["error"]["code"], -32800, "{resp}");
    }
    lsend(
        &mut lin,
        &serde_json::json!({"jsonrpc":"2.0","id":999,"method":"shutdown","params":{}}),
    );
    let _ = lrecv(&mut lrd, 999);
    lsend(
        &mut lin,
        &serde_json::json!({"jsonrpc":"2.0","method":"exit","params":{}}),
    );
    assert!(lsp.wait().unwrap().success());
}
