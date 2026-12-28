use decided::{Decided, Open};

#[derive(Clone, Copy, Debug, PartialEq)]
struct Hertz(f64);

#[derive(Clone, Copy, Debug, PartialEq)]
enum Overload {
    DropOldest,
}

#[derive(Debug, PartialEq)]
struct Pipeline {
    cutoff: f64,
    overload: Overload,
}

fn imu_pipeline(cutoff: Decided<Hertz>, overload: Decided<Overload>) -> Pipeline {
    Pipeline {
        cutoff: cutoff.value.0,
        overload: overload.value,
    }
}

#[test]
fn decided_values_work_in_ordinary_pipelines() {
    let cutoff = Decided::new(Hertz(40.0));
    let overload = Decided::from_value(Overload::DropOldest);
    let pipeline = imu_pipeline(cutoff, overload);
    assert_eq!(
        pipeline,
        Pipeline {
            cutoff: 40.0,
            overload: Overload::DropOldest,
        }
    );
}

#[test]
fn decided_value_helpers_and_conversions() {
    let mut value = Decided::from(7_u32);
    assert_eq!(*value.as_value(), 7);
    assert_eq!(value.as_ref(), &7);
    *value.as_mut_value() = 9;
    assert_eq!(*value.as_mut(), 9);
    assert_eq!(value.into_value(), 9);

    let value = Decided::new(String::from("chosen"));
    assert_eq!(value.into_value(), "chosen");
    let value: Decided<String> = Decided::from(String::from("back"));
    assert_eq!(value.into_inner(), "back");
}

#[test]
fn open_values_carry_assumptions_and_close_cleanly() {
    let mut assumed = Open::assume(30_u64);
    assert_eq!(*assumed.as_value(), 30);
    *assumed.as_mut_value() = 31;
    assert_eq!(*assumed.as_mut(), 31);
    assert_eq!(assumed.into_value(), 31);

    let open = Open::new(12_u8);
    let decided = open.decide();
    assert_eq!(decided.value, 12);

    let open = Open::from(5_u8);
    let decided: Decided<u8> = open.into();
    assert_eq!(decided.value, 5);

    let open = Open::new(3_u8);
    assert_eq!(open.into_value(), 3);

    let open = Open::new(4_u8);
    assert_eq!(open.into_inner(), 4);
}

#[test]
fn value_carriers_serialize_transparently() {
    let decided = Decided::new(40.0_f64);
    let json = serde_json::to_string(&decided).unwrap();
    assert_eq!(json, "40.0");
    let restored: Decided<f64> = serde_json::from_str(&json).unwrap();
    assert_eq!(restored, decided);

    let open = Open::new("assumed".to_string());
    let json = serde_json::to_string(&open).unwrap();
    assert_eq!(json, "\"assumed\"");
    let restored: Open<String> = serde_json::from_str(&json).unwrap();
    assert_eq!(restored, open);
}
