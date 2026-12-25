fn map<T, U>(f: impl Fn(T) -> U, xs: Vec<T>) -> Vec<U> {
    let mut out: Vec<U> = Vec::new();
    for x in xs {
        out.push(f(x));
    }
    out
}

fn fold<T, U>(f: impl Fn(U, T) -> U, init: U, xs: Vec<T>) -> U {
    let mut acc = init;
    for x in xs {
        acc = f(acc, x);
    }
    acc
}

fn build(n: i64) -> Vec<i64> {
    let mut xs: Vec<i64> = Vec::new();
    let mut i: i64 = 0;
    while i < n {
        xs.push(i);
        i += 1;
    }
    xs
}

fn main() {
    println!(
        "dispatch = {}",
        fold(|acc: i64, x: i64| acc + x, 0, map(|n: i64| n * n, map(|n: i64| n + 1, build(500_000))))
    );
}
