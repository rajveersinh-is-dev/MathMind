"""Structural fingerprinting, AST tokenization, and hybrid similarity scoring."""

from __future__ import annotations

import hashlib
import math
import re
from collections import Counter
from typing import Iterable

_TOKEN_RE = re.compile(r"[A-Za-z_][A-Za-z0-9_]*|\d+(?:\.\d+)?|\*\*|==|!=|<=|>=|[+\-*/^=<>()\[\],]")

_OPERATOR_KEYS: tuple[str, ...] = (
    "+",
    "-",
    "*",
    "/",
    "^",
    "**",
    "=",
    "sin",
    "cos",
    "tan",
    "exp",
    "log",
    "sqrt",
    "factorial",
    "binomial",
    "gcd",
    "mod",
    "forall",
)


def compute_structural_fingerprint(canonical_form: str, domain: str = "") -> str:
    """Compute deterministic SHA-256 structural fingerprint from canonical form and domain."""
    normalized_canon = re.sub(r"\s+", " ", (canonical_form or "").strip())
    normalized_domain = (domain or "").strip().lower()
    digest_input = f"{normalized_domain}::{normalized_canon}".encode("utf-8")
    return hashlib.sha256(digest_input).hexdigest()


def extract_ast_tokens(text: str) -> list[str]:
    """Extract normalized mathematical/AST tokens from an expression or statement."""
    if not text:
        return []
    raw_tokens = _TOKEN_RE.findall(text)
    normalized: list[str] = []
    for tok in raw_tokens:
        if tok.isdigit():
            normalized.append("NUM_INT")
        elif re.fullmatch(r"\d+\.\d+", tok):
            normalized.append("NUM_FLOAT")
        elif tok == "**":
            normalized.append("^")
        else:
            normalized.append(tok)
    return normalized


def extract_feature_vector(text: str, domain: str = "") -> dict[str, float]:
    """Build a structural feature vector for cosine similarity retrieval."""
    tokens = extract_ast_tokens(text)
    counts = Counter(tokens)
    vec: dict[str, float] = {
        "token_count": float(len(tokens)),
        "unique_token_count": float(len(counts)),
        "paren_depth": float(_estimate_max_depth(text)),
        "num_literals": float(counts.get("NUM_INT", 0) + counts.get("NUM_FLOAT", 0)),
    }
    for op in _OPERATOR_KEYS:
        if op in counts:
            vec[f"op:{op}"] = float(counts[op])

    ident_tokens = [
        tok
        for tok in tokens
        if tok[0].isalpha() and tok not in _OPERATOR_KEYS and tok not in {"NUM_INT", "NUM_FLOAT"}
    ]
    vec["identifier_count"] = float(len(ident_tokens))
    vec["unique_identifier_count"] = float(len(set(ident_tokens)))
    if domain:
        vec[f"domain:{domain.strip().lower()}"] = 1.0
    return vec


def _estimate_max_depth(text: str) -> int:
    depth = 0
    max_d = 0
    for ch in text:
        if ch in ("(", "["):
            depth += 1
            if depth > max_d:
                max_d = depth
        elif ch in (")", "]"):
            depth = max(0, depth - 1)
    return max_d


def cosine_similarity(vec_a: dict[str, float], vec_b: dict[str, float]) -> float:
    """Compute cosine similarity in [0.0, 1.0] between two sparse feature dictionaries."""
    if not vec_a or not vec_b:
        return 0.0
    common = set(vec_a.keys()) & set(vec_b.keys())
    dot = sum(float(vec_a[k]) * float(vec_b[k]) for k in common)
    if dot <= 0.0:
        return 0.0
    norm_a = math.sqrt(sum(float(v) * float(v) for v in vec_a.values()))
    norm_b = math.sqrt(sum(float(v) * float(v) for v in vec_b.values()))
    if norm_a == 0.0 or norm_b == 0.0:
        return 0.0
    return min(1.0, max(0.0, dot / (norm_a * norm_b)))


def jaccard_similarity(tokens_a: Iterable[str], tokens_b: Iterable[str]) -> float:
    """Compute Jaccard similarity in [0.0, 1.0] between two token collections."""
    set_a = set(tokens_a)
    set_b = set(tokens_b)
    if not set_a or not set_b:
        return 0.0
    inter = len(set_a & set_b)
    union = len(set_a | set_b)
    return inter / union if union > 0 else 0.0


def text_similarity(query: str, target_text: str) -> float:
    """Compute normalized token overlap score between query text and target text."""
    q_words = set(re.findall(r"[A-Za-z0-9_]+", (query or "").lower()))
    t_words = set(re.findall(r"[A-Za-z0-9_]+", (target_text or "").lower()))
    if not q_words or not t_words:
        return 0.0
    inter = len(q_words & t_words)
    base = inter / len(q_words)
    if (query or "").strip().lower() in (target_text or "").lower():
        base = min(1.0, base + 0.25)
    return round(min(1.0, base), 6)


def compute_hybrid_score(
    *,
    exact_fingerprint: bool,
    cosine_sim: float,
    jaccard_sim: float,
    text_sim: float,
    has_query_text: bool,
    has_features: bool,
    has_tokens: bool,
) -> float:
    """Combine exact fingerprint, cosine feature similarity, Jaccard AST tokens, and text score."""
    if exact_fingerprint:
        return 1.0
    weighted_sum = 0.0
    weight_total = 0.0
    if has_features:
        weighted_sum += 0.45 * cosine_sim
        weight_total += 0.45
    if has_tokens:
        weighted_sum += 0.35 * jaccard_sim
        weight_total += 0.35
    if has_query_text:
        weighted_sum += 0.20 * text_sim
        weight_total += 0.20
    if weight_total == 0.0:
        return round(0.5 * cosine_sim + 0.5 * jaccard_sim, 6)
    return round(min(0.999999, weighted_sum / weight_total), 6)
