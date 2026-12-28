use decided::{decided, derive, open, Decided};

#[derive(Clone, Copy, Debug, PartialEq)]
struct Hertz(f64);

#[derive(Clone, Copy, Debug, PartialEq)]
enum Overload {
    DropOldest,
}

fn imu_pipeline(cutoff: Decided<Hertz>, overload: Decided<Overload>) -> (f64, Overload) {
    (cutoff.value.0, overload.value)
}

fn main() {
    let cutoff: Decided<Hertz> = decided!("imu_cutoff", Hertz(40.0));
    let overload: Decided<Overload> =
        decided!("overload_drop_oldest", Overload::DropOldest);
    assert_eq!(imu_pipeline(cutoff, overload), (40.0, Overload::DropOldest));

    let time = open!("contact_time", assume: 30.0_f64);
    let baffle: Decided<f64> = decided!("baffle_factor", 0.5);
    let tank = derive!("tank_volume", |time, baffle| time * baffle);
    assert_eq!(tank.value, 15.0);
}
