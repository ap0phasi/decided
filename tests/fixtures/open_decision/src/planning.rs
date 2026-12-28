fn planning() -> f64 {
    let flow = decided!("peak_flow", LitresPerSec(100.0));
    let time = open!("contact_time", assume: Minutes(30.0));
    let baffle = decided!("baffle_factor", 0.5);
    let tank = derive!("tank_volume", |flow, time, baffle|
        contact_volume(flow, time, baffle));
    tank.value
}
