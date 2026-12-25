fn concat_count(n: i64) -> i64 {
    let mut acc: String = String::new();
    let mut i: i64 = 0;
    while i < n {
        acc = format!("{}x{}", acc, i);
        i += 1;
    }
    acc.len() as i64
}

fn main() {
    println!("len = {}", concat_count(3_000));
}
