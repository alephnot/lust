fn sum_range(n: i64) -> i64 {
    let mut xs: Vec<i64> = Vec::new();
    let mut i: i64 = 0;
    while i < n {
        xs.push(i * 3);
        i += 1;
    }
    let mut total: i64 = 0;
    for x in xs {
        total += x;
    }
    total
}

fn main() {
    println!("sum = {}", sum_range(2_000_000));
}
