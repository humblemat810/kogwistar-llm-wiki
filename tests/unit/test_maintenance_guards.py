"""Tests for maintenance guard stage requirements."""

import pytest
from kogwistar_llm_wiki.maintenance.maintenance_guards import required_stage_for_maintenance


def test_required_stage_for_document_propose_crosslinks():
    """document_propose_crosslinks should require source_map_seeded for maintenance_first mode."""
    assert required_stage_for_maintenance("document_propose_crosslinks") == "source_map_seeded"


def test_required_stage_for_document_seed_graph():
    """document_seed_graph requires source_map_seeded."""
    assert required_stage_for_maintenance("document_seed_graph") == "source_map_seeded"


def test_required_stage_for_document_parse_graph():
    """document_parse_graph requires source_map_seeded."""
    assert required_stage_for_maintenance("document_parse_graph") == "source_map_seeded"


def test_required_stage_for_distill():
    """Other maintenance kinds (like distill) require parsed_graph_persisted."""
    assert required_stage_for_maintenance("distill") == "parsed_graph_persisted"


def test_required_stage_for_unknown_kind():
    """Unknown maintenance kinds fall through to parsed_graph_persisted."""
    assert required_stage_for_maintenance("unknown_kind") == "parsed_graph_persisted"
