use super::*;
use crate::parser::parse_source;
use crate::source::SourceFile;

fn check(source: &str) -> CheckOutput {
    let source = SourceFile::new("test.lust", source);
    let parsed = parse_source(&source);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    check_program(&parsed.expressions)
}

#[test]
fn checks_typed_function() {
    let output = check("(defn add ((x i64) (y i64)) i64 (+ x y))");
    assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
    assert_eq!(output.program.functions.len(), 1);
}

#[test]
fn reports_type_mismatch() {
    let output = check("(defn bad () i64 true)");
    assert!(
        output
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "LST3004")
    );
}

#[test]
fn reports_immutable_assignment() {
    let output = check("(defn main () unit (let ((x i64 1)) (set! x 2)))");
    assert!(
        output
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "LST3005")
    );
}

#[test]
fn checks_struct_and_field() {
    let output = check(
        "(defstruct Point (x f64) (y f64))
         (defn x-of ((p (ref Point))) f64 (field p x))",
    );
    assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
}
#[test]
fn checks_enum_construction_and_match() {
    let output = check(
        "(defenum (Opt T) (None) (Some T))
         (defn unwrap-or ((value (Opt i64)) (default i64)) i64
           (match value ((Some x) x) ((None) default)))",
    );
    assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
}
#[test]
fn checks_nested_mutable_places() {
    let output = check(
        "(defstruct Counter (count i64) (values (vec i64)))
         (defn main () unit
           (let ((mut counter Counter (make Counter (count 0) (values (vector i64 1)))))
             (set! (field counter count) 1)
             (set! (at (field counter values) 0) 2)
             (push! (field counter values) 3)))",
    );
    assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
}

#[test]
fn rejects_immutable_nested_place_assignment() {
    let output = check(
        "(defstruct Counter (count i64))
         (defn main () unit
           (let ((counter Counter (make Counter (count 0))))
             (set! (field counter count) 1)))",
    );
    assert!(
        output
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "LST3005"),
        "{:?}",
        output.diagnostics
    );
}

#[test]
fn checks_owned_borrowed_and_mutable_vector_iteration() {
    let output = check(
        "(defn main () unit
           (let ((mut xs (vec i64) (vector i64 1 2)))
             (for ((x (mutref i64)) (mutref xs))
               (set! (deref x) (+ (deref x) 1)))
             (for ((x (ref i64)) (ref xs))
               (println (deref x)))
             (for ((x i64) (vector i64 3 4))
               (println x))))",
    );
    assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
}

#[test]
fn rejects_wrong_for_binding_type() {
    let output = check(
        "(defn main () unit
           (for ((x f64) (vector i64 1))
             (println x)))",
    );
    assert!(
        output
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "LST3004"),
        "{:?}",
        output.diagnostics
    );
}
#[test]
fn rejects_reference_storage_in_named_types() {
    let output = check(
        "(defstruct Holder (value (mutref i64)))
         (defenum Wrap (Borrowed (ref i64)))
         (defn main () unit pass)",
    );
    let count = output
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.code == "LST2017")
        .count();
    assert_eq!(count, 2, "{:?}", output.diagnostics);
}
#[test]
fn checks_match_through_shared_and_mutable_references() {
    let output = check(
        "(defenum (Opt T) (None) (Some T))
         (defn read-or ((value (ref (Opt i64)))) i64
           (match value ((Some x) (deref x)) ((None) 0)))
         (defn increment ((value (mutref (Opt i64)))) unit
           (match value ((Some x) (set! (deref x) (+ (deref x) 1))) ((None) pass)))",
    );
    assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
}

#[test]
fn allows_nested_reference_matching() {
    let output = check(
        "(defenum (Opt T) (None) (Some T))
         (defn main () unit
           (let ((value (Opt i64) (make (Opt i64) (Some 1))))
             (match (ref (ref value))
               ((Some x) (println (deref x)))
               ((None) pass))))",
    );
    assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
}
#[test]
fn checks_nested_patterns_with_complementary_coverage() {
    let output = check(
        "(defenum (Opt T) (None) (Some T))
         (defenum Response (Empty) (Single (Opt i64)) (Pair (Opt i64) (Opt i64)))
         (defn score ((response Response)) i64
           (match response
             ((Empty) -1)
             ((Single (Some x)) x)
             ((Single (None)) 0)
             ((Pair (Some x) (Some y)) (+ x y))
             ((Pair _ _) 9)))",
    );
    assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
}

#[test]
fn reports_incomplete_nested_pattern_coverage() {
    let output = check(
        "(defenum (Opt T) (None) (Some T))
         (defenum Response (Empty) (Single (Opt i64)))
         (defn score ((response Response)) i64
           (match response
             ((Empty) -1)
             ((Single (Some x)) x)))",
    );
    assert!(
        output.diagnostics.iter().any(|diagnostic| {
            diagnostic.code == "LST3029"
                && diagnostic.message.contains("nested patterns")
                && diagnostic.message.contains("(Single (None))")
        }),
        "{:?}",
        output.diagnostics
    );
}

#[test]
fn nested_reference_match_bindings_are_references() {
    let output = check(
        "(defenum (Opt T) (None) (Some T))
         (defenum Response (Empty) (Single (Opt i64)))
         (defn increment ((response (mutref Response))) unit
           (match response
             ((Single (Some x)) (set! (deref x) (+ (deref x) 1)))
             ((Single (None)) pass)
             ((Empty) pass)))",
    );
    assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
}

#[test]
fn rejects_duplicate_nested_match_binding() {
    let output = check(
        "(defenum (Opt T) (None) (Some T))
         (defenum Response (Pair (Opt i64) (Opt i64)))
         (defn f ((response Response)) i64
           (match response
             ((Pair (Some x) (Some x)) x)
             ((Pair _ _) 0)))",
    );
    assert!(
        output
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "LST2010"),
        "{:?}",
        output.diagnostics
    );
}
#[test]
fn rejects_infinite_size_type_recursion_without_overflowing() {
    let output = check(
        "(defenum E (Node E) (Leaf))
         (defn f ((value E)) i64
           (match value
             ((Leaf) 0)
             ((Node (Leaf)) 1)))",
    );
    assert!(
        output
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "LST2018"),
        "{:?}",
        output.diagnostics
    );
}

#[test]
fn permits_recursive_data_behind_vector_indirection() {
    let output = check(
        "(defstruct Node (value i64) (children (vec Node)))
         (defn main () unit
           (let ((leaf Node (make Node (value 1) (children (vector Node)))))
             (println (field leaf value))))",
    );
    assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
}
#[test]
fn permits_static_str_in_named_types() {
    let output = check(
        "(defstruct Label (text str))
         (defenum Note (Empty) (Text str))
         (defn main () unit
           (let ((label Label (make Label (text \"hello\"))))
             (println (field label text))))",
    );
    assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
}
#[test]
fn borrowed_str_coercion_is_directional() {
    let accepted = check(
        "(defn use-text ((s str)) usize (len s))
         (defn main () unit
           (let ((owned string (string \"abc\")))
             (println (use-text (ref owned)))))",
    );
    assert!(
        accepted.diagnostics.is_empty(),
        "{:?}",
        accepted.diagnostics
    );

    let rejected = check(
        "(defn use-text ((s str)) usize (len s))
         (defn main () unit
           (let ((owned string (string \"abc\")))
             (println (use-text owned))))",
    );
    assert!(
        rejected
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "LST3004"),
        "{:?}",
        rejected.diagnostics
    );
}

#[test]
fn checks_generic_types_functions_and_nested_patterns() {
    let output = check(
        "(defstruct (Pair2 A B) (first A) (second B))
         (defenum (Opt T) (None) (Some T))
         (defenum (Wrapper T) (Wrapped (Opt T)) (Missing))
         (defn second-of (A B) ((pair (Pair2 A B))) B (field pair second))
         (defn unwrap-or (T) ((value (Opt T)) (default T)) T
           (match value ((Some x) x) ((None) default)))
         (defn read-wrapped ((wrapper (Wrapper i64)) (default i64)) i64
           (match wrapper
             ((Wrapped (Some x)) x)
             ((Wrapped (None)) default)
             ((Missing) default)))
         (defn main () unit
           (println (second-of (make (Pair2 i64 str) (first 1) (second \"x\"))))
           (println (unwrap-or (make (Opt i64) (Some 2)) 0)))",
    );
    assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
}

#[test]
fn infers_generic_type_arguments_from_values_and_expected_context() {
    let output = check(
        "(defn identity (T) ((x T)) T x)
         (defn return-only (T) ((x i64)) T (panic \"unreachable\"))
         (defn main () unit
           (let ((small u8 (identity 1)))
             (println small))
           (let ((value i64 (return-only 2)))
             (println value)))",
    );
    assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
}

#[test]
fn rejects_conflicting_generic_inference() {
    let output = check(
        "(defn same (T) ((x T) (y T)) T x)
         (defn main () unit (println (same 1 true)))",
    );
    assert!(
        output
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "LST3033"),
        "{:?}",
        output.diagnostics
    );
}

#[test]
fn rejects_return_only_type_parameter_without_expected_context() {
    let output = check(
        "(defn return-only (T) ((x i64)) T (panic \"unreachable\"))
         (defn main () unit (return-only 2) pass)",
    );
    assert!(
        output
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "LST3032"),
        "{:?}",
        output.diagnostics
    );
}

#[test]
fn validates_generic_type_arity_and_usage() {
    let output = check(
        "(defstruct (Box T) (value T))
         (defn missing ((x Box)) unit pass)
         (defn extra ((x (Box i64 i64))) unit pass)",
    );
    assert!(
        output
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "LST2022"),
        "{:?}",
        output.diagnostics
    );
    assert!(
        output
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "LST2021"),
        "{:?}",
        output.diagnostics
    );
}

#[test]
fn rejects_unused_type_parameters_on_named_types() {
    let output = check(
        "(defstruct (Box T) (value i64))
         (defenum (Opt T) (None) (Some i64))
         (defn main () unit pass)",
    );
    let count = output
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.code == "LST2023")
        .count();
    assert_eq!(count, 2, "{:?}", output.diagnostics);
}

#[test]
fn rejects_trait_dependent_operations_on_unbounded_type_parameters() {
    let output = check(
        "(defn same (T) ((x T) (y T)) bool (= x y))
         (defn copy (T) ((x T)) T (clone x))",
    );
    let count = output
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.code == "LST3034")
        .count();
    assert_eq!(count, 2, "{:?}", output.diagnostics);
}

#[test]
fn bounded_type_parameters_permit_trait_operations() {
    let output = check(
        "(defn same ((T PartialEq)) ((x T) (y T)) bool (= x y))
         (defn copy ((T Clone)) ((x T)) T (clone x))
         (defn ordered ((T PartialOrd)) ((x T) (y T)) bool (<= x y))
         (defn show ((T Debug)) ((x T)) unit (println x))",
    );
    assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
}

#[test]
fn supertrait_bounds_imply_weaker_capabilities() {
    let output = check(
        "(defn compare ((T Ord)) ((x T) (y T)) bool (and (<= x y) (= x y)))
         (defn duplicate ((T Copy)) ((x T)) T (clone x))",
    );
    assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
}

#[test]
fn capability_propagates_through_composite_types() {
    let output = check(
        "(defenum (Opt T)
           (None)
           (Some T))
         (defn copy-vec ((T Clone)) ((xs (vec T))) (vec T) (clone xs))
         (defn same-maybe ((T PartialEq Clone)) ((a (Opt T)) (b (Opt T))) bool
           (= (clone a) b))",
    );
    assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
}

#[test]
fn unbounded_composite_types_still_refuse_trait_operations() {
    let output = check("(defn copy-vec (T) ((xs (vec T))) (vec T) (clone xs))");
    assert!(
        output
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "LST3034"),
        "{:?}",
        output.diagnostics
    );
}

#[test]
fn instantiation_validates_callee_bounds_against_caller_capabilities() {
    let negative = check(
        "(defn same ((T PartialEq)) ((x T) (y T)) bool (= x y))
         (defn outer (T) ((x T) (y T)) bool (same x y))",
    );
    assert!(
        negative
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "LST3034"),
        "{:?}",
        negative.diagnostics
    );
    let positive = check(
        "(defn same ((T PartialEq)) ((x T) (y T)) bool (= x y))
         (defn outer ((T PartialEq)) ((x T) (y T)) bool (same x y))
         (defn outer-ord ((T Ord)) ((x T) (y T)) bool (same x y))",
    );
    assert!(
        positive.diagnostics.is_empty(),
        "{:?}",
        positive.diagnostics
    );
}

#[test]
fn copy_bound_permits_implicit_element_copies() {
    let output = check(
        "(defn first-or ((T Copy)) ((xs (vec T)) (fallback T)) T
           (if (> (len xs) 0) (at xs 0) fallback))",
    );
    assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
    let negative = check(
        "(defn first-or ((T Clone)) ((xs (vec T)) (fallback T)) T
           (at xs 0))",
    );
    assert!(
        negative
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "LST3019"),
        "{:?}",
        negative.diagnostics
    );
}

#[test]
fn rejects_unknown_duplicate_and_malformed_trait_bounds() {
    let unknown = check("(defn f ((T Hashable)) ((x T)) T x)");
    assert!(
        unknown
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "LST2027"),
        "{:?}",
        unknown.diagnostics
    );
    let duplicate = check("(defn f ((T Clone Clone)) ((x T)) T x)");
    assert!(
        duplicate
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.message.contains("duplicate trait bound")),
        "{:?}",
        duplicate.diagnostics
    );
}

#[test]
fn data_type_param_bounds_are_validated() {
    // Malformed, duplicate, and invalidly-named bounds reject exactly as on
    // function type parameters.
    let duplicate = check("(defstruct (Box (T Clone Clone)) (value T))");
    assert!(
        duplicate
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.message.contains("duplicate trait bound")),
        "{:?}",
        duplicate.diagnostics
    );
    let invalid = check("(defstruct (Box (T lowercase)) (value T))");
    assert!(
        invalid
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "LST2027"),
        "{:?}",
        invalid.diagnostics
    );
}

#[test]
fn string_conversion_permitted_with_display_bound() {
    let output = check("(defn text ((T Display)) ((x T)) string (string x))");
    assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
}

#[test]
fn checks_closure_literals_and_calls() {
    let output = check(
        "(defn apply ((f (fn (i64) i64)) (x i64)) i64 (f x))
         (defn main () unit
           (println (apply (fn ((n i64)) (+ n 1)) 5)))",
    );
    assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
}

#[test]
fn closure_bodies_capture_lexically() {
    let output = check(
        "(defn main () unit
           (let ((offset i64 100))
             (println ((fn ((n i64)) (+ n offset)) 5))))",
    );
    assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
}

#[test]
fn function_typed_variables_are_callable_in_callee_position() {
    let output = check(
        "(defn main () unit
           (let ((double (fn (i64) i64) (fn ((n i64)) (* n 2))))
             (println (double 21))))",
    );
    assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
}

#[test]
fn generalized_callee_positions_accept_function_expressions() {
    let output = check("(defn main () unit (println ((fn ((x i64)) x) 5)))");
    assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
}

#[test]
fn calling_non_function_variables_reports_the_type() {
    let output = check("(defn main () unit (let ((x i64 5)) (x 1)))");
    assert!(
        output
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "LST3010"
                && diagnostic
                    .message
                    .contains("cannot call variable 'x' of type i64")),
        "{:?}",
        output.diagnostics
    );
}

#[test]
fn closure_argument_types_unify_structurally() {
    let output = check(
        "(defn apply ((f (fn (i64) i64)) (x i64)) i64 (f x))
         (defn main () unit
           (println (apply (fn ((s str)) 0) 5)))",
    );
    assert!(
        output
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "LST3004"),
        "{:?}",
        output.diagnostics
    );
}

#[test]
fn closures_infer_type_arguments_in_generic_calls() {
    let output = check(
        "(defn map (T U) ((f (fn (T) U)) (xs (vec T))) (vec U)
           (let ((mut out (vec U) (vector U)))
             (for ((x T) xs)
               (push! out (f x)))
             out))
         (defn main () unit
           (println (map (fn ((n i64)) (* n n)) (vector i64 1 2 3))))",
    );
    assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
}

#[test]
fn return_inside_closures_is_refused() {
    let output = check("(defn main () unit ((fn ((x i64)) (return x)) 1))");
    assert!(
        output
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "LST3012"),
        "{:?}",
        output.diagnostics
    );
}

#[test]
fn closure_types_are_accepted_in_storage_positions() {
    let output = check(
        "(defstruct Handler (callback (fn (i64) i64)))
         (defenum Action (Noop) (Transform (fn (i64) i64)))
         (defn main () unit
           (let ((h Handler (make Handler (callback (fn ((x i64)) x)))))
             pass)
           (let ((ops (vec (fn (i64) i64)) (vector (fn (i64) i64) (fn ((x i64)) x))))
             pass))",
    );
    assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
}

#[test]
fn closures_can_take_and_return_closures() {
    let output = check(
        "(defn main () unit
           (println ((fn ((f (fn (i64) i64)) (x i64)) (f x))
             (fn ((n i64)) (+ n 1))
             5)))",
    );
    assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
    let curried = check(
        "(defn main () unit
           (println (((fn ((x i64)) (fn move ((y i64)) (+ x y))) 1) 2)))",
    );
    assert!(curried.diagnostics.is_empty(), "{:?}", curried.diagnostics);
}

#[test]
fn closure_parameters_can_enter_storage_with_static_bound() {
    let output = check(
        "(defstruct Handler (callback (fn (i64) i64)))
         (defn wrap ((f (fn (i64) i64))) Handler
           (make Handler (callback f)))
         (defn forward ((g (fn (i64) i64))) Handler
           (wrap g))",
    );
    assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
    let wrap = output
        .program
        .functions
        .iter()
        .find(|f| f.name == "wrap")
        .unwrap();
    assert!(wrap.params[0].static_fn);
    let forward = output
        .program
        .functions
        .iter()
        .find(|f| f.name == "forward")
        .unwrap();
    assert!(forward.params[0].static_fn);
}

#[test]
fn defn_return_types_accept_closures() {
    let output = check(
        "(defn make-adder ((k i64)) (fn (i64) i64)
           (fn move ((n i64)) (+ n k)))
         (defn main () unit
           (println ((make-adder 5) 10)))",
    );
    assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
}

#[test]
fn branch_representation_unifies_through_boxing() {
    let output = check(
        "(defstruct Handler (callback (fn (i64) i64)))\n             (defn main () unit\n               (let ((h Handler (make Handler (callback (fn move ((x i64)) x)))))\n                 (let ((chosen (fn (i64) i64) (if true (field h callback) (fn move ((x i64)) (* x 2))))) pass)))",
    );
    assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
}

#[test]
fn let_provenance_tracks_boxed_values_through_rebinding() {
    let output = check(
        "(defstruct Handler (callback (fn (i64) i64)))
         (defn main () unit
           (let ((h1 Handler (make Handler (callback (fn ((x i64)) x)))))
             (let ((cb (fn (i64) i64) (field h1 callback)))
               (let ((h2 Handler (make Handler (callback cb))))
                 pass))))",
    );
    assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
}

#[test]
fn call_results_enter_storage_directly() {
    let output = check(
        "(defstruct Handler (callback (fn (i64) i64)))
         (defn make-adder ((k i64)) (fn (i64) i64)
           (fn move ((n i64)) (+ n k)))
         (defn main () unit
           (let ((h Handler (make Handler (callback (make-adder 5)))))
             pass))",
    );
    assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
}

#[test]
fn literal_patterns_type_check_against_scrutinee() {
    let output = check(
        "(defn f ((x i64)) str
           (match x
             (0 \"zero\")
             ((or 1 2 3) \"small\")
             (_ \"other\")))",
    );
    assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
    let mismatched = check(
        "(defn f ((x i64)) str
           (match x
             (\"zero\" \"z\")
             (_ \"other\")))",
    );
    assert!(
        mismatched
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "LST3004"),
        "{:?}",
        mismatched.diagnostics
    );
}

#[test]
fn bool_literals_are_exhaustive_as_a_pair() {
    let output = check(
        "(defn f ((flag bool)) str
           (match flag
             (true \"yes\")
             (false \"no\")))",
    );
    assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
    let incomplete = check(
        "(defn f ((flag bool)) str
           (match flag
             (true \"yes\")))",
    );
    assert!(
        incomplete
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "LST3029"),
        "{:?}",
        incomplete.diagnostics
    );
}

#[test]
fn or_patterns_require_consistent_bindings() {
    let inconsistent = check(
        "(defn f ((x i64)) str
           (match x
             ((or 0 n) \"hit\")
             (_ \"miss\")))",
    );
    assert!(
        inconsistent
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "LST3033"),
        "{:?}",
        inconsistent.diagnostics
    );
}

#[test]
fn guards_do_not_count_toward_exhaustiveness() {
    let output = check(
        "(defn f ((x i64)) str
           (match x
             (n when (< n 0) \"negative\")
             (_ \"other\")))",
    );
    assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
    // but a match relying on a guarded catch-all alone is non-exhaustive
    let incomplete = check(
        "(defn f ((x i64)) str
           (match x
             (0 \"zero\")
             (n when (< n 0) \"negative\")))",
    );
    assert!(
        incomplete
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "LST3029"),
        "{:?}",
        incomplete.diagnostics
    );
}

#[test]
fn guarded_catchalls_do_not_end_reachability() {
    let output = check(
        "(defn f ((x i64)) str
           (match x
             (n when (< n 0) \"negative\")
             (0 \"zero\")
             (_ \"other\")))",
    );
    assert!(
        !output
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "LST3028"),
        "{:?}",
        output.diagnostics
    );
}

#[test]
fn float_literal_patterns_are_refused() {
    let output = check(
        "(defn f ((x f64)) str
           (match x
             (0.5 \"half\")
             (_ \"other\")))",
    );
    assert!(
        output
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "LST3032"),
        "{:?}",
        output.diagnostics
    );
}

#[test]
fn closure_types_display_in_surface_syntax() {
    let output = check("(defn apply ((f (fn (i64) i64)) (x i64)) i64 (f x))");
    assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
    let ty = Type::Fn {
        params: vec![Type::I64],
        ret: Box::new(Type::I64),
    };
    assert_eq!(ty.to_string(), "(fn (i64) i64)");
}

#[test]
fn substitutes_generic_types_in_mutable_field_places() {
    let output = check(
        "(defstruct (Box T) (value T))
         (defn bump ((box (mutref (Box i64)))) unit
           (set! (field box value) 9))",
    );
    assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
}
#[test]
fn rejects_function_type_parameters_absent_from_signature() {
    let output = check("(defn bad (T) ((x i64)) i64 x)");
    assert!(
        output
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "LST2026"),
        "{:?}",
        output.diagnostics
    );
}
#[test]
fn permits_references_as_concrete_generic_type_arguments() {
    let output = check(
        "(defstruct (Box T) (value T))
         (defn read-box ((box (Box (ref i64)))) i64
           (deref (field box value)))",
    );
    assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
}
#[test]
fn rejects_type_parameters_used_as_type_constructors() {
    let output = check("(defn bad (T) ((x (T i64))) unit pass)");
    assert!(
        output
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "LST2025"),
        "{:?}",
        output.diagnostics
    );
}
#[test]
fn rejects_infinite_size_generic_type_recursion() {
    let output = check("(defenum (Tree T) (Node (Tree T)) (Leaf))");
    assert!(
        output
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "LST2018"),
        "{:?}",
        output.diagnostics
    );
}

#[test]
fn user_trait_basic_dispatch_checks_cleanly() {
    let output = check(
        "(deftrait Show (show ((value (ref Self))) str))\
         (defstruct Point (x i64))\
         (impl Show for Point (show ((value (ref Point))) str \"pt\"))\
         (defn main () unit (println (show (ref (make Point (x 1))))))",
    );
    assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
}

#[test]
fn missing_impl_is_a_frontend_error() {
    let output = check(
        "(deftrait Show (show ((value (ref Self))) str))\
         (defstruct Point (x i64))\
         (defn main () unit (println (show (ref (make Point (x 1))))))",
    );
    assert!(
        output
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "LST2042"),
        "{:?}",
        output.diagnostics
    );
}

#[test]
fn generic_dispatch_requires_the_bound() {
    let output = check(
        "(deftrait Show (show ((value (ref Self))) str))\
         (defn print-all (T) ((xs (vec T))) unit (for ((x T) xs) (println (show (ref x)))))\
         (defn main () unit (println 1))",
    );
    assert!(
        output
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "LST2043"),
        "{:?}",
        output.diagnostics
    );
}

#[test]
fn generic_dispatch_with_bound_passes() {
    let output = check(
        "(deftrait Show (show ((value (ref Self))) str))\
         (defn print-all ((T Show)) ((xs (vec T))) unit (for ((x T) xs) (println (show (ref x)))))\
         (defn main () unit (println 1))",
    );
    assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
}

#[test]
fn impl_signature_mismatch_is_rejected() {
    let output = check(
        "(deftrait Show (show ((value (ref Self))) str))\
         (defstruct Point (x i64))\
         (impl Show for Point (show ((value (ref Point))) i64 42))\
         (defn main () unit (println 1))",
    );
    assert!(
        output
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "LST2041"),
        "{:?}",
        output.diagnostics
    );
}

#[test]
fn missing_impl_method_is_rejected() {
    let output = check(
        "(deftrait M (a ((value (ref Self))) i64) (b ((value (ref Self))) i64))\
         (defstruct Point (x i64))\
         (impl M for Point (a ((value (ref Point))) i64 1))\
         (defn main () unit (println 1))",
    );
    assert!(
        output
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "LST2039"),
        "{:?}",
        output.diagnostics
    );
}

#[test]
fn duplicate_impl_is_rejected() {
    let output = check(
        "(deftrait Show (show ((value (ref Self))) str))\
         (defstruct Point (x i64))\
         (impl Show for Point (show ((value (ref Point))) str \"a\"))\
         (impl Show for Point (show ((value (ref Point))) str \"b\"))\
         (defn main () unit (println 1))",
    );
    assert!(
        output
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "LST2038"),
        "{:?}",
        output.diagnostics
    );
}

#[test]
fn trait_method_requires_self_receiver() {
    let output = check(
        "(deftrait Bad (method ((x i64)) i64))\
         (defn main () unit (println 1))",
    );
    assert!(
        output
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "LST2034"),
        "{:?}",
        output.diagnostics
    );
}

#[test]
fn undeclared_impl_method_is_rejected() {
    let output = check(
        "(deftrait Show (show ((value (ref Self))) str))\
         (defstruct Point (x i64))\
         (impl Show for Point (extra ((value (ref Point))) str \"x\"))\
         (defn main () unit (println 1))",
    );
    assert!(
        output
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "LST2040"),
        "{:?}",
        output.diagnostics
    );
}

#[test]
fn duplicate_literal_match_arm_warns() {
    let output = check(
        "(defn f ((x i64)) str
           (match x
             (1 \"one\")
             (2 \"two\")
             (1 \"uno\")))",
    );
    let duplicates: Vec<_> = output
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.code == "LST3503")
        .collect();
    assert_eq!(duplicates.len(), 1, "{:?}", output.diagnostics);
    assert!(
        !duplicates[0].fixes.is_empty(),
        "duplicate arm carries a machine fix: {:?}",
        duplicates[0]
    );
}

#[test]
fn distinct_literal_match_arms_do_not_warn() {
    let output = check(
        "(defn f ((x i64)) str
           (match x
             (1 \"one\")
             (2 \"two\")
             (_ \"other\")))",
    );
    assert!(
        !output
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "LST3503"),
        "{:?}",
        output.diagnostics
    );
}

#[test]
fn guarded_first_literal_does_not_shadow() {
    // (1 when g) may not fire, so a later (1 ...) arm is reachable.
    let output = check(
        "(defn f ((x i64)) str
           (match x
             (1 when (> x 0) \"pos-one\")
             (1 \"one\")
             (_ \"other\")))",
    );
    assert!(
        !output
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "LST3503"),
        "{:?}",
        output.diagnostics
    );
}

#[test]
fn unguarded_literal_shadows_later_guarded_duplicate() {
    // (1 ...) always fires first, so the later guarded (1 when ...) is dead.
    let output = check(
        "(defn f ((x i64)) str
           (match x
             (1 \"one\")
             (1 when (> x 0) \"pos-one\")
             (_ \"other\")))",
    );
    assert!(
        output
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "LST3503"),
        "{:?}",
        output.diagnostics
    );
}

#[test]
fn duplicate_string_literal_match_arm_warns() {
    let output = check(
        "(defn f ((x str)) str
           (match x
             (\"a\" \"alpha\")
             (\"a\" \"again\")))",
    );
    assert!(
        output
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "LST3503"),
        "{:?}",
        output.diagnostics
    );
}

#[test]
fn or_pattern_covering_later_literal_warns() {
    // (or 1 2) claims both literals, so a later (1 ...) arm is fully dead.
    let output = check(
        "(defn f ((x i64)) str
           (match x
             ((or 1 2) \"small\")
             (1 \"one\")
             (_ \"other\")))",
    );
    assert!(
        output
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "LST3503"),
        "{:?}",
        output.diagnostics
    );
}

#[test]
fn partial_or_overlap_does_not_warn() {
    // (or 1 2) then (or 2 3): the second arm still fires for 3 — alive.
    let output = check(
        "(defn f ((x i64)) str
           (match x
             ((or 1 2) \"small\")
             ((or 2 3) \"medium\")
             (_ \"other\")))",
    );
    assert!(
        !output
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "LST3503"),
        "{:?}",
        output.diagnostics
    );
}

#[test]
fn fully_covered_or_arm_warns() {
    // (1 ...) and (2 ...) together claim both members, so a later
    // (or 1 2) arm is fully dead even though neither arm shadows it alone.
    let output = check(
        "(defn f ((x i64)) str
           (match x
             (1 \"one\")
             (2 \"two\")
             ((or 1 2) \"small\")
             (_ \"other\")))",
    );
    assert!(
        output
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "LST3503"),
        "{:?}",
        output.diagnostics
    );
}

#[test]
fn duplicate_string_case_clause_warns() {
    let output = check(
        "(defn f ((x string)) str
           (case x
             ((\"json\") \"structured\")
             ((\"csv\") \"tabular\")
             ((\"json\") \"duplicate\")
             (else \"plain\")))",
    );
    assert!(
        output
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "LST3503"),
        "{:?}",
        output.diagnostics
    );
}

#[test]
fn distinct_string_case_clauses_do_not_warn() {
    let output = check(
        "(defn f ((x string)) str
           (case x
             ((\"json\" \"js\") \"structured\")
             ((\"csv\") \"tabular\")
             (else \"plain\")))",
    );
    assert!(
        !output
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "LST3503"),
        "{:?}",
        output.diagnostics
    );
}

#[test]
fn fully_covered_multi_datum_case_clause_warns() {
    // ("json" "js") then ("csv") then ("js" "json") — every datum claimed.
    let output = check(
        "(defn f ((x string)) str
           (case x
             ((\"json\" \"js\") \"structured\")
             ((\"csv\") \"tabular\")
             ((\"js\" \"json\") \"duplicate\")
             (else \"plain\")))",
    );
    assert!(
        output
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "LST3503"),
        "{:?}",
        output.diagnostics
    );
}

#[test]
fn data_type_params_accept_trait_bounds() {
    let output = check(
        "(defstruct (SortedVec (T Ord))
           (items (vec T)))
         (defn make-sorted ((v (vec i64))) (SortedVec i64)
           (make (SortedVec i64) (items v)))",
    );
    assert!(
        !output
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "LST2028"),
        "bounds accepted on data types: {:?}",
        output.diagnostics
    );
}

#[test]
fn parametric_data_instantiation_requires_satisfied_bounds() {
    // T unbounded flowing into (SortedVec T) violates the type's Ord bound.
    let output = check(
        "(defstruct (SortedVec (T Ord))
           (items (vec T)))
         (defn touch (T) ((v (SortedVec T))) unit
           pass)",
    );
    assert!(
        output
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "LST3045"),
        "unbounded param instantiation rejected: {:?}",
        output.diagnostics
    );
}

#[test]
fn declared_bounds_satisfy_parametric_data_instantiation() {
    let output = check(
        "(defstruct (SortedVec (T Ord))
           (items (vec T)))
         (defn touch ((T Ord)) ((v (SortedVec T))) unit
           pass)",
    );
    assert!(
        !output
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.severity == crate::diagnostic::Severity::Error),
        "declared bound satisfies: {:?}",
        output.diagnostics
    );
}

#[test]
fn concrete_data_instantiation_stays_with_rustc() {
    // House philosophy: concrete instantiation checking is rustc's domain —
    // no frontend LST3045 for (SortedVec i64).
    let output = check(
        "(defstruct (SortedVec (T Ord))
           (items (vec T)))
         (defn main () unit
           (let ((v (SortedVec i64) (make (SortedVec i64) (items (vector i64 1)))))
             pass))",
    );
    assert!(
        !output
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "LST3045"),
        "concrete args skip the frontend gate: {:?}",
        output.diagnostics
    );
}

#[test]
fn composite_parametric_args_validate_recursively() {
    // (vec T) is Ord exactly when T is — the composite propagates.
    let output = check(
        "(defstruct (SortedVec (T Ord))
           (items (vec T)))
         (defn touch (T) ((v (SortedVec (vec T)))) unit
           pass)",
    );
    assert!(
        output
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "LST3045"),
        "composite unbounded param rejected: {:?}",
        output.diagnostics
    );
}

#[test]
fn impl_target_parametric_instantiation_validates() {
    // (impl (T) Counted for (SortedVec T)) — the impl's T lacks the Ord the
    // target requires; the same gate fires in impl position.
    let output = check(
        "(defstruct (SortedVec (T Ord))
           (items (vec T)))
         (deftrait Counted
           (count ((value (ref Self))) i64))
         (impl (T) Counted for (SortedVec T)
           (count ((value (ref (SortedVec T)))) i64
             0))",
    );
    assert!(
        output
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "LST3045"),
        "unbounded impl target rejected: {:?}",
        output.diagnostics
    );
}

#[test]
fn struct_field_instantiation_uses_declared_bounds_context() {
    // The struct's own T carries Ord, satisfying the field's instantiation.
    let output = check(
        "(defstruct (SortedVec (T Ord))
           (items (vec T)))
         (defstruct (Holder (T Ord))
           (inner (SortedVec T)))",
    );
    assert!(
        !output
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "LST3045"),
        "declared struct bounds satisfy field instantiation: {:?}",
        output.diagnostics
    );
}

#[test]
fn struct_field_instantiation_without_bounds_rejected() {
    let output = check(
        "(defstruct (SortedVec (T Ord))
           (items (vec T)))
         (defstruct (Holder T)
           (inner (SortedVec T)))",
    );
    assert!(
        output
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "LST3045"),
        "unbounded struct field instantiation rejected: {:?}",
        output.diagnostics
    );
}

#[test]
fn weaker_bound_does_not_satisfy_stronger_requirement() {
    // PartialOrd is weaker than Ord — implication is directional.
    let output = check(
        "(defstruct (SortedVec (T Ord))
           (items (vec T)))
         (defn touch ((T PartialOrd)) ((v (SortedVec T))) unit
           pass)",
    );
    assert!(
        output
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "LST3045"),
        "PartialOrd must not satisfy Ord: {:?}",
        output.diagnostics
    );
}

#[test]
fn stronger_bound_satisfies_weaker_requirement() {
    // Ord implies PartialOrd — a stronger declared bound satisfies.
    let output = check(
        "(defstruct (Sortable (T PartialOrd))
           (items (vec T)))
         (defn touch ((T Ord)) ((v (Sortable T))) unit
           pass)",
    );
    assert!(
        !output
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "LST3045"),
        "Ord satisfies a PartialOrd requirement: {:?}",
        output.diagnostics
    );
}

#[test]
fn user_trait_bounds_validate_parametrically() {
    let output = check(
        "(deftrait Measurable
           (area ((value (ref Self))) f64))
         (defstruct (Measured (T Measurable))
           (inner T))
         (defn touch (T) ((v (Measured T))) unit
           pass)",
    );
    assert!(
        output
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "LST3045"),
        "user trait bound violation rejected: {:?}",
        output.diagnostics
    );
    let declared = check(
        "(deftrait Measurable
           (area ((value (ref Self))) f64))
         (defstruct (Measured (T Measurable))
           (inner T))
         (defn touch ((T Measurable)) ((v (Measured T))) unit
           pass)",
    );
    assert!(
        !declared
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "LST3045"),
        "declared user trait satisfies: {:?}",
        declared.diagnostics
    );
}
