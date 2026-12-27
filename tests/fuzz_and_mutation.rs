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
