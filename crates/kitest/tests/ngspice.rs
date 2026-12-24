use kitest::{
    Ac, AcSupply, Backend, DcSupply, LOOP_GAIN, LoopCut, Ngspice, NgspiceError,
    Pulse, Sweep, Tolerance, Tran, TranSource, Transient,
};

const DIVIDER: &str = include_str!("../../../examples/spice/divider.cir");
const RC: &str = include_str!("../../../examples/spice/rc.cir");
const HALF_BRIDGE: &str =
    include_str!("../../../examples/spice/half_bridge.cir");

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
        matches!(&error, NgspiceError::Floating { nodes } if !nodes.is_empty()),
        "{error}"
    );
}

#[test]
fn a_model_that_oscillates_with_itself_is_named_as_the_culprit() {
    let latch = "* latch\n\
        XU3 in 0 latch\n\
        .subckt latch p g\n\
        B_lat x g V = v(p) > 2 ? (v(x) > 1 ? 0 : 3) : 0\n\
        R1 x g 1k\n\
        .ends\n";
    let ramp = Pulse::step(0.0, 5.0).rise(1e-3);
    let error = Ngspice::default()
        .run_tran(
            latch,
            &[TranSource::pulse("in", ramp)],
            Tran::new(1e-6, 2e-3),
        )
        .unwrap_err();
    assert!(
        matches!(&error, NgspiceError::NoConvergence { time: Some(_), .. }),
        "{error}"
    );
    assert!(error.to_string().contains("XU3, at "), "{error}");
}

#[test]
fn an_operating_point_that_does_not_exist_is_an_error() {
    let relaxation = "* relaxation\n\
        XU3 in 0 inverter\n\
        .subckt inverter p g\n\
        B_out x g V = v(y) > 1 ? 0 : v(p)\n\
        R1 x y 1k\n\
        C1 y g 1u\n\
        .ends\n";
    let error = Ngspice::default()
        .run_op(relaxation, &[DcSupply::new("in", 5.0)])
        .unwrap_err();
    assert!(
        matches!(&error, NgspiceError::NoConvergence { time: None, .. }),
        "{error}"
    );
}

/// Two junctions in series, both reverse biased, behind a 50 microohm drain.
const BLOCKING_MOSFET: &str = "* blocking\n\
    D1 drain in schottky\n\
    R1 in drain 2.35\n\
    R2 drain die 0.05m\n\
    M1 die gate 0 fet\n\
    R3 gate 0 10\n\
    .model schottky D(IS=30u N=1.25 RS=0.06)\n\
    .model fet VDMOS(VTO=2.33 KP=355 RD=0.49m RS=0.32m IS=2e-10 N=1.05 RB=2m)\n";

#[test]
fn a_power_mosfet_that_blocks_a_bus_has_an_operating_point() {
    for volts in [12.0, 16.0, 18.0, 20.0, 21.0, 24.0, 30.0] {
        let op = Ngspice::default()
            .run_op(BLOCKING_MOSFET, &[DcSupply::new("in", volts)])
            .unwrap_or_else(|error| panic!("{volts} V: {error}"));
        let drain = op.node("drain").unwrap();
        assert!(drain.near(volts, Tolerance::abs(1e-3)), "{volts} V");
    }
}

/// Two regulators in series, each on once its input is, with no load.
const REGULATOR_CHAIN: &str = "* chain\n\
    X1 in mid regulator set=5\n\
    C1 mid 0 10u\n\
    R1 mid 0 10k\n\
    X2 mid out regulator set=3.3\n\
    C2 out 0 10u\n\
    R2 out 0 10k\n\
    .subckt regulator i o params: set=1\n\
    B1 on 0 V = 0.5 * (1 + tanh((V(i) - 0.7 * set) / 0.001))\n\
    B2 i o I = V(on) * 0.15 * (1 + tanh((set - V(o)) / 1m)) * (V(i) > V(o))\n\
    .ends\n";

#[test]
fn a_power_chain_solves_from_its_start_up() {
    let op = Ngspice::default()
        .run_op(REGULATOR_CHAIN, &[DcSupply::new("in", 12.0)])
        .unwrap();
    let out = op.node("out").unwrap();
    assert!(out.near(3.3, Tolerance::abs(0.01)), "{}", out.volts());
}

#[test]
fn a_transient_starts_from_a_start_up_too() {
    let transient = Ngspice::default()
        .run_tran(
            REGULATOR_CHAIN,
            &[TranSource::dc("in", 12.0)],
            Tran::new(1e-6, 1e-4),
        )
        .unwrap();
    let out = transient.node("out").unwrap();
    assert!((out.values()[0] - 3.3).abs() < 0.01, "{}", out.values()[0]);
    assert_eq!(transient.caution(), None);
}

/// The half-bridge on a `volts` bus at `reltol`, and its peak voltage.
fn switched(volts: f64, reltol: f64) -> (Transient, f64) {
    let netlist =
        format!("{HALF_BRIDGE}\n.options method=gear reltol={reltol}");
    let transient = Ngspice::default()
        .run_tran(
            &netlist,
            &[TranSource::dc("vin", volts)],
            Tran::new(0.5e-9, 300e-9),
        )
        .unwrap_or_else(|error| panic!("{volts} V at {reltol}: {error}"));
    let peak = transient.node("sw").unwrap().extrema(None, None).unwrap().1;
    (transient, peak)
}

#[test]
fn a_transient_that_rounding_stops_is_finished_and_cautions() {
    for volts in [12.0, 16.0, 20.0] {
        let (coarse, expected) = switched(volts, 1e-4);
        assert_eq!(coarse.caution(), None, "{volts} V");
        let (fine, peak) = switched(volts, 1e-6);
        assert!(
            (peak / expected - 1.0).abs() < 0.01,
            "{peak} V, {expected} V"
        );
        let caution = fine.caution().expect("rounding stops the first run");
        assert!(caution.contains("a current tolerance of"), "{caution}");
    }
}

#[test]
fn picoamp_circuits_keep_their_accuracy() {
    let leakage = "* leakage\n\
        R1 in divided 1g\n\
        R2 divided 0 1g\n\
        I1 0 sensed 20p\n\
        R3 sensed 0 10g\n";
    let op = Ngspice::default()
        .run_op(leakage, &[DcSupply::new("in", 5.0)])
        .unwrap();
    let near = Tolerance::Percent(0.1);
    assert!(op.node("divided").unwrap().near(2.5, near));
    assert!(op.node("sensed").unwrap().near(0.2, near));
}

/// An amplifier of gain -50 with a pole at 1 kHz. Its 10k output resistance
/// drives a divider of 30k and 10k, whose middle is the amplifier's input.
fn loop_cut_at(cut: &str) -> (String, LoopCut) {
    let node = |name: &str, side: &str| {
        if name == cut {
            format!("{name}_{side}")
        } else {
            name.to_owned()
        }
    };
    let netlist = format!(
        "loop\n\
         E1 stage 0 0 {sense} 50\n\
         R1 stage pole 1k\n\
         C1 pole 0 159.155n\n\
         E2 drive 0 pole 0 1\n\
         R2 drive {out_up} 10k\n\
         R3 {out_down} {mid} 30k\n\
         R4 {mid} 0 10k",
        sense = node("sense", "in"),
        out_up = node("out", "out"),
        out_down = node("out", "in"),
        mid = node("sense", "out"),
    );
    let cut = LoopCut {
        output: node(cut, "out"),
        input: node(cut, "in"),
    };
    (netlist, cut)
}

#[test]
fn loop_gain_does_not_depend_on_where_the_loop_is_cut() {
    for name in ["sense", "out"] {
        let (netlist, cut) = loop_cut_at(name);
        let spectra = Ngspice::default()
            .run_loop_gain(
                &netlist,
                &[],
                Ac {
                    sweep: Sweep::Dec,
                    points: 20,
                    fstart: 1.0,
                    fstop: 1e6,
                },
                &cut,
            )
            .unwrap();
        let gain = spectra.node(LOOP_GAIN).expect("loop gain");
        // 50 through 10k in 50k is 10, with the pole at 1 kHz.
        assert!(
            (gain.gain_db_at(1.0).unwrap() - 20.0).abs() < 1e-3,
            "{name}"
        );
        assert!(gain.phase_deg_at(1.0).unwrap().abs() < 0.1, "{name}");
        let (crossover, margin) = gain.phase_margin().expect("crosses 0 dB");
        assert!((crossover - 9950.0).abs() < 50.0, "{name}: {crossover} Hz");
        assert!((margin - 95.7).abs() < 0.2, "{name}: {margin} degrees");
    }
}
