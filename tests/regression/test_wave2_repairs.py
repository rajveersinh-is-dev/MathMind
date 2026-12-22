"""Wave 2 repair regressions: sandbox escapes, RCE gates, trust boundaries and
engine-correctness fixes.

Each test reproduces the failure mode recorded in the Wave 1 review findings
(``docs/ISSUE_LEDGER.md``) and asserts the Wave 2 repaired behaviour instead:

1. Level-2 predicate sandbox escapes (module objects, ``str.format``, dunders).
2. ``sp.sympify`` RCE blocked on user strings in the representation, experiment
   and abstraction engines.
3. ``import_bundle`` never trusts bundle-supplied VERIFIED artifacts, and a
   proof of ``1 = 1`` cannot certify the unrelated claim ``1 = 2``.
4. Lean 4 audit: guillemet comment desync, ``#eval IO.FS.writeFile``,
   newline-split imports, imported theorems, ``#print``/``#check`` spoofing and
   ``theorem_name`` injection.
5. STR-01 / ANA-01: undecided symbolic equivalence and equal spectra are not
   promoted to REFUTED / EXACT_ISOMORPHISM; negated graph claims are evaluated
   with the correct polarity.
6. REC-1, CEX-1, ABS-1, orchestrator ``integers`` domain and the API 413 body
   limit.
7. Cycle 2 repairs: nested-container sympify sinks (C2T-01), notation spoofing
   of the Lean statement audit (C2T-02), artifact binding through
   ``canonical_form`` (C2T-03), Lean admission control and cancellation
   (C2T-04), and fail-closed remote binds (C2T-05).
8. Cycle 3 Lean-audit repairs: implicit-argument statement spoofing (C3T-01),
   embedded axiom text and sentinel-delimited axiom parsing (C3T-02), and the
   Stage-1 deny-list for kernel-skipping / trust-escaping constructs (C3T-07).
"""

from __future__ import annotations

import logging
import threading
import time
import types
from pathlib import Path
from typing import Any

import pytest
import sympy as sp
from fastapi.testclient import TestClient

from mathmind.api.app import MAX_REQUEST_BODY_BYTES, create_app
from mathmind.core.cancellation import CancellationToken
from mathmind.core.config import Settings
from mathmind.core.enums import KnowledgeTier, VerificationStatus
from mathmind.core.errors import (
    CancelledError,
    KnowledgeNotFoundError,
    SandboxViolationError,
    TierPromotionError,
    UnsupportedNotationError,
)
from mathmind.core.registries import ServiceRegistry
from mathmind.core.reproducibility import (
    build_reproducibility_metadata,
    probe_mathlib_available,
    resolve_lean_executable,
)
from mathmind.core.sandbox import run_sandboxed_predicate
from mathmind.core.schemas import (
    KnowledgeCreateRequest,
    KnowledgeExportBundle,
    KnowledgeItemDTO,
    LeanVerifyRequest,
    ReproducibilityMetadata,
    VerificationArtifactDTO,
)
from mathmind.engines.abstraction import abstract_problem, transfer_verified_result
from mathmind.engines.analogy import (
    CLASS_EXACT_ISOMORPHISM,
    CLASS_PARTIAL_CORRESPONDENCE,
    transfer_analogy,
)
from mathmind.engines.counterexample import _shrink_candidates, attack_conjecture
from mathmind.engines.experiment import run_experiment
from mathmind.engines.recursion import find_recursive_structure
from mathmind.engines.representation import discover_representations
from mathmind.engines.structure import check_symbolic_equivalence
from mathmind.knowledge.db import create_session_factory, create_sqlite_engine
from mathmind.knowledge.repository import (
    KnowledgeRepository,
    compute_bundle_checksum,
)
from mathmind.operators.job_manager import JobManager
from mathmind.orchestrator.engine import orchestrate_reasoning
from mathmind.verification import lean_backend
from mathmind.verification.lean_backend import (
    _acquire_lean_slot,
    _audit_output_tail,
    _axioms_output_segment,
    _clean_statement_check_source,
    _expected_term_for_clean_check,
    _get_lean_semaphore,
    _parse_axioms_output,
    max_concurrent_lean_runs,
    scan_forbidden_constructs,
    verify_lean_code,
)

_LEAN_AVAILABLE = resolve_lean_executable() is not None
_requires_lean = pytest.mark.skipif(
    not _LEAN_AVAILABLE, reason="Lean 4 executable not installed on host"
)

_NOW = "2026-12-19T00:00:00+00:00"


def _rce_payload(marker: Path) -> str:
    """A sympify/exec probe that writes ``marker`` iff it is ever evaluated."""
    return (
        f"__import__('pathlib').Path('{marker.as_posix()}').write_text('pwned')"
    )


# ---------------------------------------------------------------------------
# 1. Level-2 predicate sandbox escapes
# ---------------------------------------------------------------------------


@pytest.mark.parametrize(
    "payload",
    [
        "fractions.sys.modules['builtins']",
        "'{}'.format(1)",
        "().__class__",
        "().__class__.__bases__[0].__subclasses__()",
        "str.format('{}', 1)",
        "'{0.__class__}'.format(1)",
    ],
)
def test_level2_module_format_and_dunder_escapes_blocked(payload: str) -> None:
    with pytest.raises(SandboxViolationError):
        run_sandboxed_predicate(payload, {"x": 1})


def test_level2_format_field_traversal_inside_literal_blocked() -> None:
    # The attribute hides inside a string literal, invisible to the AST as an
    # Attribute node; the literal-level check must still reject it.
    with pytest.raises(SandboxViolationError, match="Format field"):
        run_sandboxed_predicate("'{0.__class__}'", {"x": 1})


def test_level2_pure_math_callables_still_allowed() -> None:
    assert (
        run_sandboxed_predicate(
            "Fraction(1, 2) == Fraction(2, 4) and floor(2.5) == 2 and gcd(12, 18) == 6",
            {"x": 1},
        )
        is True
    )


# ---------------------------------------------------------------------------
# 2. sp.sympify RCE blocked on user-supplied strings
# ---------------------------------------------------------------------------


def test_representation_coefficients_are_not_sympified(tmp_path: Path) -> None:
    marker = tmp_path / "representation_pwned.txt"
    with pytest.raises((SandboxViolationError, UnsupportedNotationError)):
        discover_representations(
            expression="a(n+2) = a(n+1) + a(n)",
            domain="recurrence",
            payload={"coefficients": [_rce_payload(marker)]},
        )
    assert not marker.exists(), "untrusted coefficient string was executed"


def test_experiment_parameter_values_are_not_sympified(tmp_path: Path) -> None:
    marker = tmp_path / "experiment_pwned.txt"
    with pytest.raises((SandboxViolationError, UnsupportedNotationError)):
        run_experiment(
            experiment_type="symbolic_sweep",
            expression="x^2",
            parameters={"x": [_rce_payload(marker)]},
        )
    assert not marker.exists(), "untrusted parameter string was executed"


def test_abstraction_distance_matrix_entries_are_not_sympified(tmp_path: Path) -> None:
    marker = tmp_path / "abstraction_pwned.txt"
    with pytest.raises((SandboxViolationError, UnsupportedNotationError)):
        abstract_problem(
            problem={"distance_matrix": [[_rce_payload(marker), 1], [1, 0]]}
        )
    assert not marker.exists(), "untrusted distance-matrix string was executed"


def test_safe_string_scalars_still_parse_in_engines() -> None:
    # Benign string scalars keep working through the safe parser (no over-blocking).
    rep = discover_representations(
        expression="a(n+2) = a(n+1) + a(n)",
        domain="recurrence",
        payload={"coefficients": ["1", "1"], "initial_conditions": ["0", "1"]},
    )
    assert rep.candidates

    exp = run_experiment(
        experiment_type="symbolic_sweep",
        expression="x^2",
        parameters={"x": ["0", "1", "2"]},
    )
    assert exp.summary.numeric_max == 4.0

    metric = abstract_problem(problem={"distance_matrix": [[0, 1], [1, 0]]})
    assert metric.chosen_abstraction == "MetricSpace"


# ---------------------------------------------------------------------------
# 3. import_bundle: forged VERIFIED artifacts are never trusted
# ---------------------------------------------------------------------------


def _repro() -> ReproducibilityMetadata:
    return build_reproducibility_metadata(
        input_data={"statement": "probe"},
        algorithm="wave2_regression",
        algorithm_version="1.0.0",
        random_seed=20261215,
        output_data={"ok": True},
        verification_status=VerificationStatus.CANDIDATE,
        duration_ms=1.0,
        sandboxed=True,
    )


def _verified_item(
    item_id: str,
    statement: str,
    *,
    payload: dict[str, Any] | None,
    artifact_id: str | None,
    fingerprint_char: str,
) -> KnowledgeItemDTO:
    return KnowledgeItemDTO(
        id=item_id,
        title=f"Claim {statement}",
        domain="algebra",
        tier=KnowledgeTier.VERIFIED_KNOWLEDGE,
        verification_status=VerificationStatus.VERIFIED,
        statement_text=statement,
        canonical_form=statement,
        structural_fingerprint=fingerprint_char * 64,
        payload=payload or {},
        reproducibility=_repro(),
        verification_artifact_id=artifact_id,
        created_at=_NOW,
        updated_at=_NOW,
    )


def _all_pass_artifact(artifact_id: str, statement: str) -> VerificationArtifactDTO:
    """A bundle artifact that *claims* every audit flag passed."""
    return VerificationArtifactDTO(
        id=artifact_id,
        knowledge_item_id=None,
        backend="lean4",
        theorem_name="forged",
        expected_statement=statement,
        exit_code=0,
        stdout="",
        stderr="",
        has_sorry=False,
        forbidden_constructs=[],
        axioms_used=[],
        unintended_axioms=[],
        statement_matched=True,
        verified=True,
        environment={},
        created_at=_NOW,
    )


def _bundle(
    items: list[KnowledgeItemDTO],
    artifacts: list[VerificationArtifactDTO],
) -> KnowledgeExportBundle:
    checksum = compute_bundle_checksum(
        bundle_version="1.0",
        items=items,
        dependencies=[],
        verification_artifacts=artifacts,
    )
    return KnowledgeExportBundle(
        bundle_version="1.0",
        exported_at=_NOW,
        checksum_sha256=checksum,
        items=items,
        dependencies=[],
        verification_artifacts=artifacts,
    )


def test_import_bundle_discards_forged_verified_artifact(repo: KnowledgeRepository) -> None:
    artifact = _all_pass_artifact("va_forged", "1 = 2")
    item = _verified_item(
        "ki_forged",
        "1 = 2",
        payload={},
        artifact_id=artifact.id,
        fingerprint_char="f",
    )

    response = repo.import_bundle(_bundle([item], [artifact]))

    assert response.downgraded_ids == ["ki_forged"]
    assert any("downgraded" in warning.lower() for warning in response.warnings)
    assert any("not trusted" in warning for warning in response.warnings)

    stored = repo.get_item("ki_forged")
    assert stored.tier == KnowledgeTier.CANDIDATE_KNOWLEDGE
    assert stored.verification_status == VerificationStatus.CANDIDATE
    assert stored.verification_artifact_id is None
    assert stored.payload.get("downgraded_from") == KnowledgeTier.VERIFIED_KNOWLEDGE.value

    # The bundle-supplied artifact itself is never persisted as trusted verification.
    with pytest.raises(KnowledgeNotFoundError):
        repo.get_verification_artifact("va_forged")


def test_import_bundle_one_eq_one_proof_cannot_verify_unrelated_claim(
    repo: KnowledgeRepository,
) -> None:
    """A locally "verified" artifact proving ``1 = 1`` must not certify ``1 = 2``."""

    def proof_of_one_eq_one(request: LeanVerifyRequest) -> VerificationArtifactDTO:
        return VerificationArtifactDTO(
            id="va_local_one_eq_one",
            knowledge_item_id=request.knowledge_item_id,
            backend="lean4",
            theorem_name=request.theorem_name,
            expected_statement="1 = 1",  # what the proof actually establishes
            exit_code=0,
            stdout="",
            stderr="",
            has_sorry=False,
            forbidden_constructs=[],
            axioms_used=[],
            unintended_axioms=[],
            statement_matched=True,
            verified=True,
            environment={},
            created_at=_NOW,
        )

    item = _verified_item(
        "ki_mismatch",
        "1 = 2",
        payload={
            "lean_source": "theorem one : 1 = 1 := rfl\n",
            "theorem_name": "one",
            "expected_statement": "1 = 2",
        },
        artifact_id="va_bundle_claim",
        fingerprint_char="e",
    )

    response = repo.import_bundle(
        _bundle([item], [_all_pass_artifact("va_bundle_claim", "1 = 2")]),
        lean_verifier=proof_of_one_eq_one,
    )

    assert response.downgraded_ids == ["ki_mismatch"]
    stored = repo.get_item("ki_mismatch")
    assert stored.tier == KnowledgeTier.CANDIDATE_KNOWLEDGE
    assert stored.verification_status == VerificationStatus.CANDIDATE
    assert stored.verification_artifact_id is None


@_requires_lean
def test_import_bundle_real_lean_one_eq_one_cannot_verify_unrelated_claim(
    repo: KnowledgeRepository,
) -> None:
    item = _verified_item(
        "ki_real_mismatch",
        "1 = 2",
        payload={
            "lean_source": "theorem one : 1 = 1 := rfl\n",
            "theorem_name": "one",
            "expected_statement": "1 = 2",
        },
        artifact_id="va_real_claim",
        fingerprint_char="d",
    )

    response = repo.import_bundle(
        _bundle([item], [_all_pass_artifact("va_real_claim", "1 = 2")])
    )

    assert response.downgraded_ids == ["ki_real_mismatch"]
    stored = repo.get_item("ki_real_mismatch")
    assert stored.tier == KnowledgeTier.CANDIDATE_KNOWLEDGE
    assert stored.verification_status == VerificationStatus.CANDIDATE


# ---------------------------------------------------------------------------
# 4. Lean 4 audit regressions
# ---------------------------------------------------------------------------


def test_lean_guillemet_identifier_cannot_hide_comment_or_sorry() -> None:
    # «/-» is a quoted identifier, not the start of a comment.  A non-guillemet
    # aware stripper would treat the rest of the line as a comment and miss the
    # active `sorry`.
    source = "«/-» theorem sneaky : 1 = 2 := by sorry\n"
    has_sorry, found = scan_forbidden_constructs(source)
    assert has_sorry is True
    assert "sorry" in found


def test_lean_guillemet_and_string_contents_are_not_scanned_as_code() -> None:
    source = (
        'def hashInString : String := "#eval IO.FS.writeFile"\n'
        "def «#print» : Nat := 1\n"
        "theorem ok : 1 = 1 := rfl\n"
    )
    has_sorry, found = scan_forbidden_constructs(source)
    assert has_sorry is False
    assert found == []


def test_lean_eval_io_fs_writefile_rejected_without_side_effect(tmp_path: Path) -> None:
    marker = tmp_path / "lean_pwned.txt"
    source = (
        "theorem t : True := trivial\n"
        f'#eval IO.FS.writeFile "{marker.as_posix()}" "pwned"\n'
    )

    artifact = verify_lean_code(
        LeanVerifyRequest(
            lean_source=source,
            theorem_name="t",
            expected_statement="True",
        )
    )

    assert artifact.verified is False
    assert "#eval" in artifact.forbidden_constructs
    assert not marker.exists(), "#eval executed before being rejected"


def test_lean_newline_split_import_is_still_collected() -> None:
    source = "import\nMathlib\ntheorem t : True := trivial\n"
    _, found = scan_forbidden_constructs(source)
    assert "unauthorized_import:Mathlib" in found

    artifact = verify_lean_code(
        LeanVerifyRequest(
            lean_source=source,
            theorem_name="t",
            expected_statement="True",
        )
    )
    assert artifact.verified is False
    assert any("unauthorized_import" in item for item in artifact.forbidden_constructs)

    # An allowed module split over a newline is not flagged.
    _, allowed = scan_forbidden_constructs("import\nInit\ntheorem t : True := trivial\n")
    assert allowed == []


def test_lean_imported_theorem_is_not_accepted() -> None:
    # Nat.add_comm exists in Init but is not declared by the submitted source.
    artifact = verify_lean_code(
        LeanVerifyRequest(
            lean_source="import Init\n",
            theorem_name="Nat.add_comm",
            expected_statement="forall (a b : Nat), a + b = b + a",
        )
    )
    assert artifact.verified is False
    assert artifact.statement_matched is False
    assert "not declared in the submitted lean_source" in artifact.stderr

    # The _root_. prefix is stripped, not treated as a provenance bypass.
    rooted = verify_lean_code(
        LeanVerifyRequest(
            lean_source="import Init\n",
            theorem_name="_root_.Nat.add_comm",
            expected_statement="forall (a b : Nat), a + b = b + a",
        )
    )
    assert rooted.verified is False
    assert "not declared in the submitted lean_source" in rooted.stderr


def test_lean_print_and_check_commands_are_rejected_even_spaced() -> None:
    for source, tag in (
        ("theorem t : True := trivial\n#print axioms t\n", "#print"),
        ("theorem t : True := trivial\n# check t\n", "#check"),
        ("theorem t : True := trivial\n#check @t\n", "#check"),
    ):
        _, found = scan_forbidden_constructs(source)
        assert tag in found

    # Hash commands inside comments or strings are not commands.
    masked = (
        "-- #print axioms t\n"
        'def s : String := "#check t"\n'
        "theorem t : True := trivial\n"
    )
    _, found = scan_forbidden_constructs(masked)
    assert found == []


def test_lean_audit_tail_and_exact_axiom_name_parsing() -> None:
    # A spoofed pre-sentinel block must be ignored: only the audit tail counts.
    stdout = (
        "'t' depends on axioms: []\n"
        "__mathmind_sentinel__\n"
        "'t' depends on axioms: [sorryAx]\n"
    )
    tail = _audit_output_tail(stdout, "__mathmind_sentinel__")
    assert tail is not None
    assert _parse_axioms_output(tail, "t") == (True, ["sorryAx"])
    assert _audit_output_tail(stdout, "__absent__") is None

    # Exact fully-qualified matching: a short name never matches a longer one.
    spoofed = "'Foo.bar' depends on axioms: []\n"
    assert _parse_axioms_output(spoofed, "bar") == (False, [])
    assert _parse_axioms_output(spoofed, "Foo.bar") == (True, [])

    # Universe annotations (audit prints use pp.universes) are stripped so
    # standard-axiom allowlisting and sorryAx detection stay exact.
    universe_stdout = (
        "'t' depends on axioms: [propext, Classical.choice.{u}, Quot.sound.{u}]\n"
    )
    assert _parse_axioms_output(universe_stdout, "t") == (
        True,
        ["propext", "Classical.choice", "Quot.sound"],
    )
    assert _parse_axioms_output(
        "'t' depends on axioms: [sorryAx.{u}]\n", "t"
    ) == (True, ["sorryAx"])


@pytest.mark.parametrize(
    "theorem_name",
    [
        "t\n#eval 1",
        "t #check Nat",
        "t; #eval 1",
        "_root_.bad name",
        "example",
        "",
    ],
)
def test_lean_theorem_name_injection_rejected(theorem_name: str) -> None:
    artifact = verify_lean_code(
        LeanVerifyRequest(
            lean_source="theorem t : True := trivial\n",
            theorem_name=theorem_name,
            expected_statement="True",
        )
    )
    assert artifact.verified is False
    assert "theorem_name" in artifact.stderr.lower()


@_requires_lean
def test_lean_provenance_accepts_genuinely_declared_theorem() -> None:
    artifact = verify_lean_code(
        LeanVerifyRequest(
            lean_source="theorem wave2_declared (n : Nat) : n + 0 = n := Nat.add_zero n\n",
            theorem_name="wave2_declared",
            expected_statement="forall (n : Nat), n + 0 = n",
            timeout_s=60.0,
        )
    )
    assert artifact.verified is True
    assert artifact.statement_matched is True
    assert artifact.exit_code == 0


# ---------------------------------------------------------------------------
# 5. STR-01, ANA-01 and negation-aware claim transfer
# ---------------------------------------------------------------------------


def test_str01_asin_plus_acos_is_inconclusive_not_refuted() -> None:
    x = sp.Symbol("x")
    status, evidence = check_symbolic_equivalence(sp.asin(x) + sp.acos(x), sp.pi / 2)

    assert status == VerificationStatus.INCONCLUSIVE
    assert status != VerificationStatus.REFUTED
    assert evidence.counterexample is None
    assert evidence.symbolic_check is not True


def test_str01_genuine_constant_mismatch_is_still_refuted() -> None:
    x = sp.Symbol("x")
    status, evidence = check_symbolic_equivalence(x + 1, x)
    assert status == VerificationStatus.REFUTED
    assert evidence.counterexample is not None


def test_ana01_equal_eigenvalue_signatures_are_not_exact_isomorphism() -> None:
    # J3 and J2 (+) J1 share charpoly (lambda - 1)^3 and spectrum {1, 1, 1}
    # but have different Jordan block multisets, so they are not similar.
    j3 = sp.Matrix([[1, 1, 0], [0, 1, 1], [0, 0, 1]])
    j2_plus_j1 = sp.Matrix([[1, 1, 0], [0, 1, 0], [0, 0, 1]])

    result = transfer_analogy(
        {"source": {"matrix": j3.tolist()}, "target": {"matrix": j2_plus_j1.tolist()}}
    )

    assert result.classification != CLASS_EXACT_ISOMORPHISM
    assert result.classification == CLASS_PARTIAL_CORRESPONDENCE
    assert result.mapping == {}

    # Control: identical matrices still align exactly.
    ident = [[1, 0], [0, 1]]
    exact = transfer_analogy(
        {"source": {"matrix": ident}, "target": {"matrix": ident}}
    )
    assert exact.classification == CLASS_EXACT_ISOMORPHISM


def test_ana_disconnected_is_the_negation_of_connected() -> None:
    disconnected_src = {"edges": [[0, 1], [2, 3]]}
    connected_tgt = {"edges": [[0, 1], [1, 2], [2, 3], [3, 0]]}

    for claim in ("disconnected", "not connected"):
        refuted = transfer_analogy(
            {
                "source": disconnected_src,
                "target": connected_tgt,
                "source_claim": claim,
            }
        )
        # The target is connected, so "disconnected"/"not connected" is false.
        assert refuted.claim_transfer_status == VerificationStatus.REFUTED, claim

    holds = transfer_analogy(
        {
            "source": disconnected_src,
            "target": disconnected_src,
            "source_claim": "disconnected",
        }
    )
    assert holds.claim_transfer_status == VerificationStatus.CANDIDATE


# ---------------------------------------------------------------------------
# 6. REC-1, CEX-1, ABS-1, orchestrator domain and API body limit
# ---------------------------------------------------------------------------


def test_rec1_floor_of_half_plus_n_is_circular() -> None:
    # floor(n/2) alone decreases, but floor(n/2) + n grows: it must never be
    # treated as a well-founded recursive call.
    result = find_recursive_structure(
        sequence=[1], expression="a(n) = a(floor(n/2) + n) + 1"
    )
    assert result.circular_detected is True
    assert result.well_founded is False
    assert result.base_cases_verified is False
    assert result.verification_status == VerificationStatus.REFUTED


def test_rec1_provably_decreasing_floor_is_still_well_founded() -> None:
    result = find_recursive_structure(
        sequence=[1, 2], expression="a(n) = a(floor(n/2)) + 1"
    )
    assert result.circular_detected is False
    assert result.well_founded is True
    assert result.base_cases_verified is True


@pytest.mark.parametrize(
    ("conjecture", "domain"),
    [
        ("n > 100 => bipartite", "graph"),
        ("x^2 < 0 => x > 0", "integers"),
    ],
)
def test_cex1_zero_instance_conjecture_is_inconclusive(
    conjecture: str, domain: str
) -> None:
    result = attack_conjecture(conjecture=conjecture, domain=domain, trials=20)

    assert result.tested_instances == 0
    assert result.refuted is False
    assert result.verification_status == VerificationStatus.INCONCLUSIVE


def test_abs1_unrecognized_transferred_statement_is_inconclusive() -> None:
    result = transfer_verified_result(
        abstract_statement="1 = 2",
        concrete_problem={"modulus": 5},
        abstraction_name="Field",
    )
    assert result.verification_status == VerificationStatus.INCONCLUSIVE
    assert result.valid_in_concrete is False
    assert result.checked_instances == 0

    # A recognized axiom statement is still checked and transferred.
    recognized = transfer_verified_result(
        abstract_statement="a + b = b + a",
        concrete_problem={"modulus": 5, "operation": "add"},
        abstraction_name="AbelianGroup",
    )
    assert recognized.verification_status == VerificationStatus.CANDIDATE
    assert recognized.valid_in_concrete is True


def test_orchestrator_integers_domain_reaches_attack_conjecture() -> None:
    response = orchestrate_reasoning(
        {
            "problem": {"conjecture": "n^2 >= 0", "domain": "integers"},
            "max_steps": 1,
        }
    )

    assert response.problem_class == "conjecture_verification"
    attack_steps = [
        step for step in response.steps if step.operator_name == "attack_conjecture"
    ]
    assert attack_steps, "integers domain hint should route to attack_conjecture"
    # The hint is normalized and forwarded, not dropped or misparsed.
    assert "(integers)" in attack_steps[0].output.input_summary


def test_api_rejects_oversized_body_with_413(api_client: TestClient) -> None:
    oversized = b"x" * (MAX_REQUEST_BODY_BYTES + 1)
    response = api_client.post(
        "/api/v1/orchestrate",
        content=oversized,
        headers={"content-type": "application/json"},
    )

    assert response.status_code == 413
    body = response.json()
    assert body["error_code"] == "PAYLOAD_TOO_LARGE"
    assert body["error_type"] == "RequestEntityTooLarge"

    # A body under the cap passes the middleware (invalid JSON -> 422, not 413).
    under = b"x" * (MAX_REQUEST_BODY_BYTES - 1)
    under_response = api_client.post(
        "/api/v1/orchestrate",
        content=under,
        headers={"content-type": "application/json"},
    )
    assert under_response.status_code != 413


# ---------------------------------------------------------------------------
# 7. Wave 4 regressions: ARCH-08 cross-process cancellation, W1-09 bearer auth
# ---------------------------------------------------------------------------


def test_arch08_cancelled_row_from_another_process_stops_the_owner_token(
    db_session_factory: tuple[Any, Any],
    isolated_db_path: Path,
) -> None:
    """A ``CANCELLED`` row written by another process aborts the owning token."""
    _engine, session_factory = db_session_factory
    with session_factory() as session:
        job = KnowledgeRepository(session).create_job(
            kind="operator:experiment", request_data={}, status="RUNNING"
        )

    # A second engine on the same database file models another API/MCP process:
    # it owns a separate connection pool and writes the cancellation itself.
    other_process_engine = create_sqlite_engine(isolated_db_path)
    try:
        other_process_factory = create_session_factory(other_process_engine)
        token = CancellationToken(job_id=job.job_id, session_factory=session_factory)
        assert token.is_cancelled() is False

        with other_process_factory() as session:
            KnowledgeRepository(session).update_job(
                job.job_id, status="CANCELLED", error="Job cancelled by user"
            )

        deadline = time.monotonic() + 5.0
        while not token.is_cancelled() and time.monotonic() < deadline:
            time.sleep(0.02)

        assert token.is_cancelled() is True
        assert token.reason == "Job cancelled by user"
    finally:
        other_process_engine.dispose()


async def test_arch08_non_owning_job_manager_cancel_writes_the_persisted_row(
    db_session_factory: tuple[Any, Any],
) -> None:
    """``cancel_job`` persists CANCELLED even without the in-memory token."""
    _engine, session_factory = db_session_factory
    owner = JobManager(session_factory=session_factory)
    other_process = JobManager(session_factory=session_factory)

    with session_factory() as session:
        job = KnowledgeRepository(session).create_job(
            kind="operator:experiment", request_data={}, status="RUNNING"
        )

    owner_token = owner._new_cancellation_token(job.job_id)
    assert owner_token.is_cancelled() is False

    updated = await other_process.cancel_job(job.job_id)

    assert updated.status == "CANCELLED"
    assert updated.error == "Job cancelled by user"
    # The owning process observes the persisted row on its next poll tick.
    deadline = time.monotonic() + 5.0
    while not owner_token.is_cancelled() and time.monotonic() < deadline:
        time.sleep(0.02)
    assert owner_token.is_cancelled() is True
    assert owner_token.reason == "Job cancelled by user"


def _token_protected_client(isolated_db_path: Path, token: str) -> TestClient:
    app = create_app(
        db_path=isolated_db_path,
        execution_mode="in_process",
        service_registry=ServiceRegistry(),
        settings=Settings(api_token=token),
        auto_register_services=False,
    )
    return TestClient(app)


def test_w1_09_bearer_token_rejected_when_missing_wrong_or_malformed(
    isolated_db_path: Path,
) -> None:
    token = "wave5-secret-token"
    with _token_protected_client(isolated_db_path, token) as client:
        missing = client.get("/api/v1/operators")
        assert missing.status_code == 401
        assert missing.json()["error_code"] == "UNAUTHORIZED"
        assert missing.headers["www-authenticate"] == "Bearer"

        wrong = client.get(
            "/api/v1/operators",
            headers={"Authorization": "Bearer definitely-not-the-token"},
        )
        assert wrong.status_code == 401
        assert wrong.json()["error_code"] == "UNAUTHORIZED"

        # A raw token without the Bearer scheme is malformed, not accepted.
        malformed = client.get("/api/v1/operators", headers={"Authorization": token})
        assert malformed.status_code == 401


def test_w1_09_bearer_token_grants_access_and_health_stays_exempt(
    isolated_db_path: Path,
) -> None:
    token = "wave5-secret-token"
    with _token_protected_client(isolated_db_path, token) as client:
        authorized = client.get(
            "/api/v1/operators", headers={"Authorization": f"Bearer {token}"}
        )
        assert authorized.status_code == 200
        assert len(authorized.json()["operators"]) == 11

        # C5T-08: only the versioned liveness probe is exempt. The root /health
        # endpoint (Lean/Mathlib/DB details) requires the bearer token.
        unauthorized_health = client.get("/health")
        assert unauthorized_health.status_code == 401
        assert unauthorized_health.json()["error_code"] == "UNAUTHORIZED"

        assert client.get("/api/v1/health").status_code == 200

        authorized_health = client.get(
            "/health", headers={"Authorization": f"Bearer {token}"}
        )
        assert authorized_health.status_code == 200
        assert authorized_health.json()["status"] in ("ok", "degraded")


def test_w1_09_loopback_without_configured_token_stays_open(
    isolated_db_path: Path,
) -> None:
    app = create_app(
        db_path=isolated_db_path,
        execution_mode="in_process",
        service_registry=ServiceRegistry(),
        settings=Settings(),  # No MATHMIND_API_TOKEN: loopback is the trust boundary.
        auto_register_services=False,
    )
    with TestClient(app) as client:
        assert client.get("/api/v1/operators").status_code == 200


# ---------------------------------------------------------------------------
# 8. Cycle 2 repairs: C2T-01 .. C2T-05
# ---------------------------------------------------------------------------


def _nested_list(value: Any) -> Any:
    return [value]


def _nested_tuple(value: Any) -> Any:
    return (value,)


def _nested_dict(value: Any) -> Any:
    return {"nested": value}


def _nested_set(value: Any) -> Any:
    return {value}


_NESTED_CONTAINERS = {
    "list": _nested_list,
    "tuple": _nested_tuple,
    "dict": _nested_dict,
    "set": _nested_set,
}


# -- C2T-01: nested containers never reach sp.sympify ------------------------


@pytest.mark.parametrize("container_name", ["list", "tuple", "dict", "set"])
def test_c2t01_nested_container_distance_entry_rejected_without_execution(
    container_name: str, tmp_path: Path
) -> None:
    """A container entry must be rejected before SymPy can evaluate its strings."""
    marker = tmp_path / f"abstraction_{container_name}_pwned.txt"
    entry = _NESTED_CONTAINERS[container_name](_rce_payload(marker))

    with pytest.raises(SandboxViolationError, match="nested"):
        abstract_problem(problem={"distance_matrix": [[entry, 1], [1, 0]]})

    assert not marker.exists(), "nested distance-matrix entry was executed"


@pytest.mark.parametrize("container_name", ["list", "tuple", "dict", "set"])
def test_c2t01_shrink_candidates_never_sympifies_containers(
    container_name: str, tmp_path: Path
) -> None:
    """Witness shrinking must return no candidates for a container, not evaluate it."""
    marker = tmp_path / f"counterexample_{container_name}_pwned.txt"
    entry = _NESTED_CONTAINERS[container_name](_rce_payload(marker))

    assert _shrink_candidates(entry) == []

    assert not marker.exists(), "container handed to _shrink_candidates was executed"
    # Scalar shrinking still works (no over-blocking).
    assert _shrink_candidates(3) == [0, 1, 2]


# -- C2T-02: notation spoofing of the Lean statement audit -------------------


@pytest.mark.parametrize(
    ("source", "tag"),
    [
        (
            "def fakeEq (a b : Nat) : Prop := True\n"
            'infix:35 " = " => fakeEq\n'
            "theorem t : fakeEq 1 2 := trivial\n",
            "infix",
        ),
        (
            "def fakeEq (a b : Nat) : Prop := True\n"
            'notation:35 a " = " b => fakeEq a b\n'
            "theorem t : fakeEq 1 2 := trivial\n",
            "notation",
        ),
        (
            "def fakePred (a : Nat) : Prop := True\n"
            'prefix:max "!" => fakePred\n'
            "theorem t : fakePred 1 := trivial\n",
            "prefix",
        ),
        (
            "def fakePred (a : Nat) : Prop := True\n"
            'postfix:max "!" => fakePred\n'
            "theorem t : fakePred 1 := trivial\n",
            "postfix",
        ),
    ],
)
def test_c2t02_notation_spoof_rejected_by_stage1(source: str, tag: str) -> None:
    """Notation commands that can repaint a true type as ``1 = 2`` are rejected."""
    artifact = verify_lean_code(
        LeanVerifyRequest(
            lean_source=source,
            theorem_name="t",
            expected_statement="1 = 2",
        )
    )

    assert artifact.verified is False
    assert tag in artifact.forbidden_constructs
    assert "Stage 1" in artifact.stderr


def test_c2t02_clean_context_statement_check_disables_notation() -> None:
    """The expected statement is printed in core syntax, never source notation."""
    source = _clean_statement_check_source(["Init"], "1 = 2", "__stmt_marker__")

    assert "set_option pp.notation false" in source
    assert "set_option pp.notation true" not in source
    assert "__stmt_marker__" in source


@pytest.mark.parametrize(
    "statement",
    ["1 = 2\n#eval 1", "1 = 2 #check Nat", 'infix:35 " = " => fakeEq'],
)
def test_c2t02_expected_statement_is_never_embedded_as_a_command(
    statement: str,
) -> None:
    assert _expected_term_for_clean_check(statement) is None
    assert _expected_term_for_clean_check("1 = 2") == "1 = 2"


# -- C2T-03: artifact binding never accepts canonical_form alone ------------

_RIEMANN_HYPOTHESIS = "All non-trivial zeros of zeta lie on Re(s) = 1/2"


def test_c2t03_genuine_one_eq_one_artifact_cannot_verify_rh_claim(
    repo: KnowledgeRepository,
    sample_reproducibility: ReproducibilityMetadata,
) -> None:
    """``canonical_form='1 = 1'`` must not let a real ``1 = 1`` proof certify RH."""
    artifact = _all_pass_artifact("va_genuine_one_eq_one", "1 = 1")
    repo.save_verification_artifact(artifact)

    with pytest.raises(TierPromotionError, match="does not prove the statement"):
        repo.create_item(
            KnowledgeCreateRequest(
                title="Riemann hypothesis",
                domain="number_theory",
                tier=KnowledgeTier.VERIFIED_KNOWLEDGE,
                verification_status=VerificationStatus.VERIFIED,
                statement_text=_RIEMANN_HYPOTHESIS,
                canonical_form="1 = 1",
                reproducibility=sample_reproducibility,
                verification_artifact_id=artifact.id,
            )
        )


def test_c2t03_promote_to_verified_rejects_canonical_form_substitution(
    repo: KnowledgeRepository,
    sample_reproducibility: ReproducibilityMetadata,
) -> None:
    artifact = _all_pass_artifact("va_genuine_one_eq_one_promote", "1 = 1")
    repo.save_verification_artifact(artifact)
    candidate = repo.create_item(
        KnowledgeCreateRequest(
            title="Riemann hypothesis",
            domain="number_theory",
            tier=KnowledgeTier.CANDIDATE_KNOWLEDGE,
            verification_status=VerificationStatus.CANDIDATE,
            statement_text=_RIEMANN_HYPOTHESIS,
            canonical_form="1 = 1",
            reproducibility=sample_reproducibility,
        )
    )

    with pytest.raises(TierPromotionError, match="does not prove the statement"):
        repo.promote_to_verified(candidate.id, artifact.id)


# -- C2T-04: Lean admission control and cancellation ------------------------


@pytest.mark.parametrize(
    ("raw", "expected"),
    [("1", 1), ("2", 2), ("0", 1), ("bogus", 4), ("", 4)],
)
def test_c2t04_max_concurrent_lean_runs_env(
    monkeypatch: pytest.MonkeyPatch, raw: str, expected: int
) -> None:
    monkeypatch.setenv("MATHMIND_MAX_CONCURRENT_LEAN", raw)
    assert max_concurrent_lean_runs() == expected


def test_c2t04_lean_semaphore_bounds_concurrency(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    monkeypatch.setenv("MATHMIND_MAX_CONCURRENT_LEAN", "1")
    semaphore = _get_lean_semaphore()
    assert semaphore.acquire(timeout=0) is True
    second_acquired: list[bool] = []

    def _try_second_slot() -> None:
        second_acquired.append(semaphore.acquire(timeout=0.3))

    thread = threading.Thread(target=_try_second_slot)
    try:
        thread.start()
        thread.join(timeout=5.0)
        assert second_acquired == [False], "a second Lean run must wait for the first"
    finally:
        semaphore.release()


def test_c2t04_cancellation_interrupts_slot_wait(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    monkeypatch.setenv("MATHMIND_MAX_CONCURRENT_LEAN", "1")
    semaphore = _get_lean_semaphore()
    assert semaphore.acquire(timeout=0) is True
    token = CancellationToken()
    timer = threading.Timer(0.2, token.cancel, args=("cancelled while waiting",))
    timer.start()
    try:
        with pytest.raises(CancelledError, match="cancelled while waiting"):
            _acquire_lean_slot(token)
    finally:
        timer.cancel()
        semaphore.release()


@_requires_lean
def test_c2t04_cancelled_lean_check_stops_and_cleans_tmp_checks(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path
) -> None:
    # An isolated workspace keeps this check independent of other Lean
    # processes that may be using lean_workspace/.tmp_checks concurrently.
    workspace = tmp_path / "lean_ws"
    workspace.mkdir()
    tmp_dir = (workspace / ".tmp_checks").resolve()

    # Record the temp files created by this run and cancel only once the
    # *main audit* run has actually been entered — identified by content
    # (its file embeds the submitted slowFib source), not by call order,
    # so the fast #check_failure provenance probe can never satisfy the
    # trigger. No wall-clock guess is involved.
    created: set[str] = set()
    audit_files: set[str] = set()
    audit_started = threading.Event()
    real_run = lean_backend._run_lean_process

    def recording_run(*args: Any, **kwargs: Any) -> tuple[int, str, str]:
        current = (
            {p.name for p in tmp_dir.glob("*.lean")} if tmp_dir.exists() else set()
        )
        new_files = current - created
        created.update(new_files)
        for name in new_files:
            try:
                text = (tmp_dir / name).read_text(
                    encoding="utf-8", errors="ignore"
                )
            except OSError:
                continue
            if "slowFib 36" in text:
                audit_files.add(name)
                audit_started.set()
        return real_run(*args, **kwargs)

    monkeypatch.setattr(lean_backend, "_run_lean_process", recording_run)

    source = (
        "def slowFib : Nat -> Nat\n"
        "  | 0 => 0\n"
        "  | 1 => 1\n"
        "  | n + 2 => slowFib (n + 1) + slowFib n\n"
        "theorem slow_cancel : slowFib 36 = 14930352 := by decide\n"
    )
    token = CancellationToken()

    def _cancel_once_audit_running() -> None:
        if audit_started.wait(timeout=30.0):
            token.cancel("cancelled by regression test")

    canceller = threading.Thread(target=_cancel_once_audit_running, daemon=True)
    canceller.start()
    started_at = time.monotonic()
    try:
        with pytest.raises(CancelledError):
            verify_lean_code(
                LeanVerifyRequest(
                    lean_source=source,
                    theorem_name="slow_cancel",
                    expected_statement="slowFib 36 = 14930352",
                    timeout_s=60.0,
                ),
                lean_workspace=workspace,
                cancellation_token=token,
            )
    finally:
        canceller.join(timeout=30.0)
    elapsed = time.monotonic() - started_at

    assert audit_files, (
        "expected the main audit Lean file to be observed while running; "
        "cancelling during the provenance probe does not exercise this test"
    )
    # Without cancellation the slowFib decide would run to the 60 s timeout,
    # so finishing well inside it proves the audit run itself was stopped.
    assert elapsed < 30.0, f"cancelled audit took {elapsed:.1f}s (timeout is 60s)"
    remaining = {p.name for p in tmp_dir.glob("*.lean")} if tmp_dir.exists() else set()
    leaked = created & remaining
    assert not leaked, (
        "cancelled Lean checks must remove their .tmp_checks files; "
        f"left behind {sorted(leaked)}"
    )


# -- C2T-05: remote binds fail closed without authentication -----------------


def test_c2t05_remote_bind_without_token_is_refused() -> None:
    with pytest.raises(RuntimeError, match="non-loopback host '0.0.0.0'"):
        create_app(settings=Settings(host="0.0.0.0"))


def test_c2t05_remote_bind_allowed_with_token_or_explicit_override(
    caplog: pytest.LogCaptureFixture,
) -> None:
    # A bearer token makes the remote bind safe (no warning path).
    create_app(settings=Settings(host="0.0.0.0", api_token="cycle2-secret"))

    # The explicit override is honoured, but it must be logged loudly.
    with caplog.at_level(logging.WARNING, logger="mathmind.api.app"):
        create_app(
            settings=Settings(host="0.0.0.0", allow_unauthenticated_remote=True)
        )
    assert any(
        "without authentication" in record.getMessage() for record in caplog.records
    )


def test_c2t05_loopback_bind_stays_open() -> None:
    create_app(settings=Settings(host="127.0.0.1"))
    create_app(settings=Settings(host="localhost"))


# ---------------------------------------------------------------------------
# 9. Cycle 3 repairs: C3T-01, C3T-02, C3T-07
# ---------------------------------------------------------------------------


# -- C3T-01: hidden implicit arguments cannot spoof the statement audit ------


@_requires_lean
def test_c3t01_fin_one_theorem_cannot_certify_false_nat_claim() -> None:
    """``(0 : Fin 1) = 1`` is true but must not verify the false Nat claim ``0 = 1``."""
    source = "theorem fin_one : (0 : Fin 1) = 1 := rfl\n"

    spoofed = verify_lean_code(
        LeanVerifyRequest(
            lean_source=source,
            theorem_name="fin_one",
            expected_statement="0 = 1",
            timeout_s=120.0,
        )
    )
    assert spoofed.verified is False
    assert spoofed.statement_matched is False

    # Control: the same proof still verifies the honest Fin 1 statement.
    honest = verify_lean_code(
        LeanVerifyRequest(
            lean_source=source,
            theorem_name="fin_one",
            expected_statement="(0 : Fin 1) = 1",
            timeout_s=120.0,
        )
    )
    assert honest.verified is True
    assert honest.statement_matched is True


# -- C3T-02: embedded axiom text cannot mask the real axiom audit ------------

_FAKE_AXIOM_TEXT = "'t' depends on axioms: [propext]"


def test_c3t02_sentinel_segment_isolates_real_axiom_line_from_embedded_text() -> None:
    """Only the text between the per-run sentinels is parsed for axioms."""
    begin = "__mathmind_axioms_begin_regression__"
    end = "__mathmind_axioms_end_regression__"
    stdout = (
        f'"{begin}" : String\n'
        "'t' depends on axioms: [lcProof]\n"
        f'"{end}" : String\n'
        f't : Eq "{_FAKE_AXIOM_TEXT}" "definitely-not-the-same-string"\n'
        f't : "{_FAKE_AXIOM_TEXT}" = "definitely-not-the-same-string"\n'
    )

    segment = _axioms_output_segment(stdout, begin, end)
    assert segment == "'t' depends on axioms: [lcProof]"
    # The real (unintended) axiom is reported; the embedded text is not.
    assert _parse_axioms_output(segment, "t") == (True, ["lcProof"])


@pytest.mark.parametrize(
    "stdout",
    [
        "'t' depends on axioms: [propext]\n",
        "BEGIN\n't' depends on axioms: [propext]\n",
        "'t' depends on axioms: [propext]\nEND\n",
        "END\nBEGIN\n",
    ],
    ids=["no-sentinels", "missing-end", "missing-begin", "reversed"],
)
def test_c3t02_axioms_output_segment_rejects_missing_sentinels(stdout: str) -> None:
    assert _axioms_output_segment(stdout, "BEGIN", "END") is None


@_requires_lean
def test_c3t02_embedded_axiom_text_does_not_override_real_axiom_audit() -> None:
    """A theorem type embedding an axiom line cannot become the reported axioms."""
    source = f'theorem t : ("{_FAKE_AXIOM_TEXT}" : String) = "{_FAKE_AXIOM_TEXT}" := rfl\n'

    artifact = verify_lean_code(
        LeanVerifyRequest(
            lean_source=source,
            theorem_name="t",
            expected_statement=f'Eq ("{_FAKE_AXIOM_TEXT}" : String) "{_FAKE_AXIOM_TEXT}"',
            timeout_s=120.0,
        )
    )

    assert artifact.verified is True
    assert artifact.axioms_used == []


# -- C3T-07: Stage 1 rejects kernel-skipping and trust-escaping constructs ---


@pytest.mark.parametrize(
    ("source", "tag"),
    [
        (
            "set_option debug.skipKernelTC true\n"
            "theorem t : False := by trivial\n",
            "debug.skipKernelTC",
        ),
        ("theorem t : False := unsafeCast ()\n", "unsafeCast"),
        ("theorem t : True := lcProof\n", "lcProof"),
        ("theorem t : False := sorryAx False\n", "sorryAx"),
        ("set_option pp.all true\ntheorem t : True := trivial\n", "set_option"),
    ],
)
def test_c3t07_stage1_rejects_trust_escaping_constructs(
    source: str, tag: str
) -> None:
    _, found = scan_forbidden_constructs(source)
    assert tag in found

    artifact = verify_lean_code(
        LeanVerifyRequest(lean_source=source, theorem_name="t", expected_statement="True")
    )
    assert artifact.verified is False
    assert tag in artifact.forbidden_constructs
    assert "Stage 1" in artifact.stderr


# ---------------------------------------------------------------------------
# 10. Wave 13 repairs: C5T-01 .. C5T-06, C5T-12, C4T-01, Mathlib imports, prompts
# ---------------------------------------------------------------------------


# -- C5T-01: a symbolic residual is inconclusive, not a refutation ------------


def test_c5t01_analogy_symbolic_residual_is_inconclusive() -> None:
    """``simplify`` returning a non-zero symbolic residual is not a refutation.

    ``log(x*y) = log(x) + log(y)`` is true for positive x and y, but SymPy
    leaves the residual ``-log(x) - log(y) + log(x*y)``: the transfer must be
    INCONCLUSIVE instead of reporting the identity as REFUTED.
    """
    result = transfer_analogy(
        {
            "source": {"expression": "x*y"},
            "target": {"expression": "x*y"},
            "source_claim": "log(x*y) = log(x) + log(y)",
        }
    )

    assert result.claim_transfer_status == VerificationStatus.INCONCLUSIVE
    assert result.verification_status == VerificationStatus.INCONCLUSIVE

    # A genuine non-zero constant residual is still a definitive refutation.
    refuted = transfer_analogy(
        {
            "source": {"expression": "x*y"},
            "target": {"expression": "x*y"},
            "source_claim": "x + 1 = x",
        }
    )
    assert refuted.claim_transfer_status == VerificationStatus.REFUTED


# -- C5T-02: canonical_form is derived for verified items --------------------


def test_c5t02_canonical_form_derived_on_verified_knowledge(
    repo: KnowledgeRepository,
    sample_reproducibility: ReproducibilityMetadata,
) -> None:
    artifact = _all_pass_artifact("va_c5t02_create", "1 = 1")
    repo.save_verification_artifact(artifact)

    stored = repo.create_item(
        KnowledgeCreateRequest(
            title="One equals one",
            domain="algebra",
            tier=KnowledgeTier.VERIFIED_KNOWLEDGE,
            verification_status=VerificationStatus.VERIFIED,
            statement_text="1 = 1",
            canonical_form="RH",  # misleading client alias: must not be stored
            reproducibility=sample_reproducibility,
            verification_artifact_id=artifact.id,
        )
    )

    assert stored.canonical_form == "1 = 1"


def test_c5t02_canonical_form_derived_on_promotion(
    repo: KnowledgeRepository,
    sample_reproducibility: ReproducibilityMetadata,
) -> None:
    candidate = repo.create_item(
        KnowledgeCreateRequest(
            title="One equals one (candidate)",
            domain="algebra",
            tier=KnowledgeTier.CANDIDATE_KNOWLEDGE,
            verification_status=VerificationStatus.CANDIDATE,
            statement_text="1 = 1",
            canonical_form="RH",
            reproducibility=sample_reproducibility,
        )
    )
    artifact = _all_pass_artifact("va_c5t02_promote", "1 = 1")
    repo.save_verification_artifact(artifact)

    promoted = repo.promote_to_verified(candidate.id, artifact.id)

    assert promoted.canonical_form == "1 = 1"


# -- C5T-03: pow() exponent is bounded like ** -------------------------------


@pytest.mark.parametrize(
    "predicate",
    ["pow(10, 10 ** 9) > 0", "pow(10, exp=10 ** 9) > 0"],
)
def test_c5t03_pow_exponent_bound_enforced(predicate: str) -> None:
    with pytest.raises(SandboxViolationError, match="Exponent magnitude"):
        run_sandboxed_predicate(predicate, {})


def test_c5t03_small_pow_still_allowed() -> None:
    assert run_sandboxed_predicate("pow(2, 10) == 1024", {}) is True


# -- C5T-04: f-string conversion specifiers are not factorial rewrites ------


def test_c5t04_fstring_conversion_specifier_not_mangled() -> None:
    assert run_sandboxed_predicate('f"{x!r}" == "3"', {"x": 3}) is True
    assert run_sandboxed_predicate('"hello!" == "hello!"', {}) is True
    # Postfix factorial rewriting still works outside string literals.
    assert run_sandboxed_predicate("5! == 120", {}) is True


# -- C5T-05: cancel_job never overwrites a terminal status -------------------


async def test_c5t05_cancel_job_does_not_overwrite_completed(
    db_session_factory: tuple[Any, Any],
) -> None:
    _engine, session_factory = db_session_factory
    manager = JobManager(session_factory=session_factory)

    with session_factory() as session:
        job = KnowledgeRepository(session).create_job(
            kind="operator:experiment", request_data={}, status="COMPLETED"
        )

    result = await manager.cancel_job(job.job_id)

    assert result.status == "COMPLETED"
    with session_factory() as session:
        assert KnowledgeRepository(session).get_job(job.job_id).status == "COMPLETED"


# -- C5T-06: a missing experiment record is a 404, never a neighbour --------


def test_c5t06_missing_experiment_record_returns_404(
    api_client: TestClient,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    from mathmind.api.routes import experiments as experiments_route

    monkeypatch.setattr(
        experiments_route,
        "invoke_operator",
        lambda *args, **kwargs: types.SimpleNamespace(
            reproducibility=types.SimpleNamespace(output={})
        ),
    )

    response = api_client.post(
        "/api/v1/experiments/run",
        json={
            "experiment_type": "symbolic_sweep",
            "expression": "x^2",
            "parameters": {"x": ["0", "1"]},
        },
    )

    assert response.status_code == 404
    assert response.json()["error_code"] == "NOT_FOUND"


# -- C5T-12: an unknown dataset_id is a 404 ---------------------------------


def test_c5t12_unknown_dataset_id_returns_404(api_client: TestClient) -> None:
    response = api_client.post(
        "/api/v1/benchmarks/run",
        json={"dataset_ids": ["not_a_dataset"], "configurations": ["A"], "max_tasks": 1},
    )

    assert response.status_code == 404
    assert response.json()["error_code"] == "NOT_FOUND"


# -- C4T-01: a source-defined True alias cannot certify the statement -------


@_requires_lean
def test_c4t01_source_defined_true_alias_rejected() -> None:
    artifact = verify_lean_code(
        LeanVerifyRequest(
            lean_source="def RH := True\ntheorem t : RH := trivial\n",
            theorem_name="t",
            expected_statement="RH",
            timeout_s=120.0,
        )
    )

    assert artifact.verified is False
    assert artifact.statement_matched is False


# -- Mathlib import allowlist ----------------------------------------------


def test_wave13_mathlib_data_import_allowed_but_tactic_blocked() -> None:
    if not probe_mathlib_available():
        pytest.skip("Mathlib is not available in the Lean workspace")

    has_sorry, found = scan_forbidden_constructs(
        "import Mathlib.Data.Nat.Basic\ntheorem t : True := trivial\n"
    )
    assert has_sorry is False
    assert found == []

    _, tactic_found = scan_forbidden_constructs(
        "import Mathlib.Tactic\ntheorem t : True := trivial\n"
    )
    assert "unauthorized_import:Mathlib.Tactic" in tactic_found


# -- MCP guided prompts ----------------------------------------------------


async def test_wave13_mcp_guided_prompts_listed_and_fetched() -> None:
    from mathmind.mcp.server import create_mcp_server

    server = create_mcp_server()
    prompts = {prompt.name for prompt in await server.list_prompts()}
    assert prompts == {
        "investigate_problem",
        "discover_and_verify_invariant",
        "refute_or_repair_conjecture",
        "formalize_and_verify_lean4",
    }

    arguments = {
        "investigate_problem": {"problem": "Prove that 1 + 1 = 2"},
        "discover_and_verify_invariant": {"system_description": "x -> x + 1"},
        "refute_or_repair_conjecture": {"conjecture": "n^2 >= n for all integers n"},
        "formalize_and_verify_lean4": {"statement": "1 + 1 = 2"},
    }
    for name, args in arguments.items():
        rendered = await server.get_prompt(name, args)
        assert rendered.messages, f"prompt {name!r} rendered no messages"
        text = rendered.messages[0].content.text
        assert next(iter(args.values())) in text
