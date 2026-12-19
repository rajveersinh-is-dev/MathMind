"""Benchmark dataset loaders, deterministic generator, and non-leaking overlap verifier."""

from __future__ import annotations

import json
from pathlib import Path
from typing import Any

from mathmind.knowledge.similarity import compute_structural_fingerprint

DATASETS_DIR = Path(__file__).resolve().parent

DATASET_METADATA: dict[str, dict[str, str]] = {
    "public_core": {
        "name": "Public Core Mathematical Reasoning Suite",
        "description": (
            "Curated public mathematical benchmark tasks spanning algebraic identities, "
            "linear recurrences, dynamical/matrix/graph invariants, false conjectures, "
            "cross-domain analogies/abstractions, and Lean-4-verifiable Nat theorems."
        ),
        "filename": "public_core.json",
    },
    "synthetic_heldout": {
        "name": "Synthetic Held-Out Evaluation Suite (seed=20261215)",
        "description": (
            "Deterministically generated held-out benchmark split (seed=20261215) "
            "disjoint by structural_fingerprint from prior_knowledge_seed.json and public_core.json."
        ),
        "filename": "synthetic_heldout.json",
    },
}

DATASET_IDS: tuple[str, ...] = tuple(DATASET_METADATA.keys())


def load_prior_knowledge_seed() -> list[dict[str, Any]]:
    """Load background seed lemmas (non-leaking prior knowledge)."""
    path = DATASETS_DIR / "prior_knowledge_seed.json"
    data = json.loads(path.read_text(encoding="utf-8"))
    items = data.get("items", data) if isinstance(data, dict) else data
    out: list[dict[str, Any]] = []
    for item in items:
        rec = dict(item)
        canon = str(rec.get("canonical_form") or rec.get("statement_text") or "").strip()
        dom = str(rec.get("domain") or "").strip().lower()
        rec["canonical_form"] = canon
        rec["structural_fingerprint"] = compute_structural_fingerprint(canon, dom)
        out.append(rec)
    return out


def load_dataset(dataset_id: str) -> list[dict[str, Any]]:
    """Load benchmark tasks for ``dataset_id`` ('public_core' or 'synthetic_heldout')."""
    if dataset_id not in DATASET_METADATA:
        raise KeyError(
            f"Unknown benchmark dataset {dataset_id!r}; expected one of {list(DATASET_METADATA)}"
        )
    path = DATASETS_DIR / DATASET_METADATA[dataset_id]["filename"]
    data = json.loads(path.read_text(encoding="utf-8"))
    tasks = data.get("tasks", data) if isinstance(data, dict) else data
    out: list[dict[str, Any]] = []
    for task in tasks:
        rec = dict(task)
        canon = str(rec.get("canonical_form") or rec.get("title") or "").strip()
        dom = str(rec.get("domain") or "").strip().lower()
        rec["canonical_form"] = canon
        rec["structural_fingerprint"] = compute_structural_fingerprint(canon, dom)
        out.append(rec)
    return out


def verify_zero_fingerprint_overlap(
    dataset_ids: tuple[str, ...] | list[str] = DATASET_IDS,
) -> dict[str, Any]:
    """Verify strict zero structural_fingerprint overlap between prior seed and evaluation sets."""
    seed_items = load_prior_knowledge_seed()
    seed_fps = {item["structural_fingerprint"] for item in seed_items}
    # Also check raw statement fingerprints across domain pairs
    seed_stmt_fps = {
        compute_structural_fingerprint(str(item.get("statement_text", "")), str(item.get("domain", "")))
        for item in seed_items
    }
    all_seed_fps = seed_fps | seed_stmt_fps

    overlaps: list[dict[str, str]] = []
    counts: dict[str, int] = {"prior_knowledge_seed": len(seed_items)}
    for ds_id in dataset_ids:
        tasks = load_dataset(ds_id)
        counts[ds_id] = len(tasks)
        for task in tasks:
            fp = task["structural_fingerprint"]
            if fp in all_seed_fps:
                overlaps.append(
                    {
                        "dataset": ds_id,
                        "task_id": str(task.get("task_id", "")),
                        "structural_fingerprint": fp,
                    }
                )
    return {
        "disjoint": len(overlaps) == 0,
        "overlap_count": len(overlaps),
        "overlaps": overlaps,
        "counts": counts,
    }


__all__ = [
    "DATASET_IDS",
    "DATASET_METADATA",
    "DATASETS_DIR",
    "load_dataset",
    "load_prior_knowledge_seed",
    "verify_zero_fingerprint_overlap",
]
