pub fn double(n: i32) -> i32 {
    n * 2
}

#[test]
fn doubles_negative() {
    assert_eq!(double(-21), -42);
}
