import shutil
from pathlib import Path

import pytest

import kitest

EXAMPLES = Path(__file__).resolve().parents[3] / "examples" / "kicad"
DIVIDER_SCH = EXAMPLES / "divider" / "divider.kicad_sch"
HIERARCHY_SCH = EXAMPLES / "hierarchy" / "hierarchy.kicad_sch"
COLPITTS_SCH = EXAMPLES / "colpitts" / "colpitts.kicad_sch"


def test_divider_from_kicad():
    design = kitest.export_design(str(DIVIDER_SCH))
    netlist = design.netlist()
    ng = kitest.Ngspice()
    op = ng.run_op(netlist.text(), [kitest.DcSupply("+5V", 5.0)])
    assert op.node("/out").near(2.5, kitest.Tolerance.percent(1.0))


def test_colpitts_probe_by_name():
    design = kitest.export_design(str(COLPITTS_SCH))
    probe = design.probe("COLPITTS_OUT")
    assert probe.reference() == "PRB1"
    assert probe.net() == "/OUT"
    assert probe.expect() is None


def test_unknown_probe_lists_known_names():
    design = kitest.export_design(str(COLPITTS_SCH))
    with pytest.raises(kitest.ProbeError, match='probes are "COLPITTS_OUT"'):
        design.probe("OSC")


def test_colpitts_oscillates_from_its_project_config():
    design = kitest.export_design(str(COLPITTS_SCH))
    config = kitest.Config.for_project(str(COLPITTS_SCH.parent))
    netlist = design.netlist(config.model_libraries())
    assert netlist.defaulted() == []
    corners = design.power(config.supplies()).corners()
    assert [corner.voltages() for corner in corners] == [[("VCC", 9.0)]]

    tone = (
        kitest.Ngspice()
        .run_tran(
            netlist.text(),
            corners[0].tran_sources(),
            kitest.Tran(step=1e-9, stop=25e-6).start(10e-6),
        )
        .node("/OUT")
        .dominant_tone()
    )
    assert tone.frequency().near(10.115e6, kitest.Tolerance.percent(1.0))
    assert tone.amplitude().volts() > 1.0


def test_colpitts_rails_say_how_each_is_powered():
    design = kitest.export_design(str(COLPITTS_SCH))
    power = design.power({"VCC": [5.0, 9.0]})
    rails = {rail.net(): rail for rail in power.rails()}
    assert rails["GND"].kind() == "ground"
    assert rails["VCC"].kind() == "source"
    assert rails["VCC"].voltages() == [5.0, 9.0]
    assert rails["VCC"].origin() == "declared"


def test_colpitts_without_vcc_says_what_to_add():
    design = kitest.export_design(str(COLPITTS_SCH))
    with pytest.raises(kitest.SupplyError, match='"VCC" = <volts>'):
        design.power()


def test_bad_config_reports_where_toml_broke(tmp_path):
    (tmp_path / "kitest.toml").write_text("[supplies]\nVCC = \n")
    with pytest.raises(kitest.ConfigError) as error:
        kitest.Config.for_project(str(tmp_path))
    message = str(error.value)
    assert "is not a valid kitest config" in message
    assert "line 2" in message


def _colpitts_with_expect(tmp_path, expect):
    project = tmp_path / "colpitts"
    shutil.copytree(COLPITTS_SCH.parent, project)
    sch = project / "colpitts.kicad_sch"
    text = sch.read_text()
    probe = text.index('(property "Reference" "PRB1"')
    blank = '(property "Expect" ""'
    field = text.index(blank, probe)
    sch.write_text(
        text[:field] + f'(property "Expect" "{expect}"' + text[field + len(blank) :]
    )
    return project


def test_check_project_reports_a_failed_probe_with_its_measurement(tmp_path):
    project = _colpitts_with_expect(
        tmp_path, "oscillates(near=12e6, within=percent(2))"
    )
    report = kitest.check_project(str(project))
    assert not report
    [outcome] = report.outcomes()
    assert outcome.probe() == "COLPITTS_OUT"
    assert outcome.corner() == [("VCC", 9.0)]
    check = outcome.check()
    assert not check
    assert "from 12 MHz" in str(check)
    assert any(line.startswith("Q1 (npn) is active") for line in outcome.diagnosis())


def test_check_project_rejects_an_unreadable_expect(tmp_path):
    project = _colpitts_with_expect(tmp_path, "dc(near=3.7)")
    with pytest.raises(kitest.CheckError, match="PRB1 Expect: dc needs within="):
        kitest.check_project(str(project))


def mid_volts(include) -> float:
    design = kitest.export_design(str(HIERARCHY_SCH), include=include)
    netlist = design.netlist().text()
    supplies = [kitest.DcSupply("+5V", 5.0)]
    return kitest.Ngspice().run_op(netlist, supplies).node("/MID").volts()


def test_a_design_holds_only_its_own_sheet_by_default():
    assert mid_volts(None) == pytest.approx(5.0)
    assert mid_volts(["Load"]) == pytest.approx(2.5)


def test_including_all_brings_in_the_part_without_a_model():
    design = kitest.export_design(str(HIERARCHY_SCH), include="all")
    with pytest.raises(kitest.NetlistError, match="U1"):
        design.netlist()


def test_an_unknown_sheet_lists_the_sheets():
    with pytest.raises(kitest.KicadError, match="Load, Unmodelled"):
        kitest.export_design(str(HIERARCHY_SCH), include=["Lod"])


def test_include_takes_sheet_names_as_a_list():
    with pytest.raises(ValueError, match=r'\["Load"\]'):
        kitest.export_design(str(HIERARCHY_SCH), include="Load")


def test_a_floating_node_names_the_parts_on_it():
    netlist = "* t\n* part: R7 | /Sense/ | 1k\nR7 a b 1k\n* end of parts"
    with pytest.raises(
        kitest.SimulationError, match=r"R7 \(1k, sheet Sense\)"
    ):
        kitest.Ngspice().run_op(netlist, [])
