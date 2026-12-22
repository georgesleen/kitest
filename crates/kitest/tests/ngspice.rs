use kitest::{
    Ac, AcSupply, Backend, DcSupply, Ngspice, Pulse, Sweep, Tolerance, Tran,
    TranSource,
};

const DIVIDER: &str = include_str!("../../../examples/spice/divider.cir");
const RC: &str = include_str!("../../../examples/spice/rc.cir");

#[test]
fn op_solves_voltage_divider() {
    let result = Ngspice::default()
        .run_op(DIVIDER, &[DcSupply::new("vin", 5.0)])
        .unwrap();
    let vout = result.node("vout").expect("v(vout) present");
    assert!(
        vout.near(2.5, Tolerance::abs(1e-6)),
        "v(out) = {}",
        vout.volts()
    );
}

#[test]
fn op_reports_the_current_each_supply_delivers() {
    let result = Ngspice::default()
        .run_op(DIVIDER, &[DcSupply::new("vin", 5.0)])
        .unwrap();
    let supplied = result.supply("vin").expect("vin is supplied");
    assert!(
        supplied.near(2.5e-4, Tolerance::abs(1e-9)),
        "vin supplies {supplied}"
    );
    assert!(result.supply("vout").is_none());
}

#[test]
fn tran_charges_rc() {
    let r = Ngspice::default()
        .run_tran(
            RC,
            &[TranSource::pulse("vin", Pulse::step(0.0, 1.0))],
            Tran::new(1e-5, 5e-3),
        )
        .unwrap();
    let vout = r.node("vout").expect("vout present");
    assert!(
        vout.settles_to(0.993, Tolerance::abs(0.02), 1e-3),
        "did not settle"
    );
    assert!(vout.overshoot(1.0) < 0.01, "unexpected overshoot");
}

#[test]
fn tran_start_discards_the_early_output() {
    let start = 2e-3;
    let r = Ngspice::default()
        .run_tran(
            RC,
            &[TranSource::pulse("vin", Pulse::step(0.0, 1.0))],
            Tran::new(1e-5, 5e-3).start(start),
        )
        .unwrap();
    let vout = r.node("vout").expect("vout present");
    let first = vout.time()[0];
    assert!(first >= start, "output begins at {first}");
    // The charge still happened, so the tail sits where it would have.
    assert!(
        vout.settles_to(0.993, Tolerance::abs(0.02), 1e-3),
        "did not settle"
    );
}

#[test]
fn ac_rc_lowpass_cutoff() {
    let r = Ngspice::default()
        .run_ac(
            RC,
            &[AcSupply::new("vin").magnitude(1.0).bias(0.0)],
            Ac {
                sweep: Sweep::Dec,
                points: 100,
                fstart: 1.0,
                fstop: 1e6,
            },
        )
        .unwrap();
    let resp = r.node("vout").expect("vout present");
    let fc = 1.0 / (2.0 * std::f64::consts::PI * 1e3 * 1e-6);
    assert!(
        (resp.gain_db_at(fc).unwrap() + 3.01).abs() < 0.2,
        "gain at cutoff = {}",
        resp.gain_db_at(fc).unwrap()
    );
    assert!(
        (resp.phase_deg_at(fc).unwrap() + 45.0).abs() < 2.0,
        "phase at cutoff = {}",
        resp.phase_deg_at(fc).unwrap()
    );
}

#[test]
fn a_node_with_no_dc_path_to_ground_is_an_error_naming_it() {
    let island = "* island\nR1 vin 0 1k\nR2 a b 1k\n";
    let error = Ngspice::default()
        .run_op(island, &[DcSupply::new("vin", 1.0)])
        .unwrap_err();
    assert!(
        matches!(&error, kitest::NgspiceError::Floating { nodes } if !nodes.is_empty()),
        "{error}"
    );
}
