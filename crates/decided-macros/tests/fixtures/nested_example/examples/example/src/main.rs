use decided::decided;

fn main() {
    let nested = decided!("nested_only", 7_u32);
    assert_eq!(nested.value, 7);
}
