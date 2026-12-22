"""Lean 4 formal verification backend with a comment-aware, axiom, and signature audit.

The submitted ``lean_source`` is untrusted code, not data: it is elaborated by the
real Lean toolchain.  The audit therefore (a) rejects execution-capable and
metaprogramming constructs lexically, (b) proves via Lean that the audited theorem
is declared by the submitted source and not merely imported, (c) isolates the
audit epilogue output behind a per-run sentinel, and (d) runs Lean under a
timeout, an output cap and a Win32 Job Object so the whole process tree is
terminated.
"""

from __future__ import annotations

import logging
import os
import re
import signal
import subprocess
import threading
import time
import uuid
from pathlib import Path

from sqlalchemy.orm import Session

from mathmind.core.cancellation import CancellationToken
from mathmind.core.config import get_settings
from mathmind.core.errors import CancelledError
from mathmind.core.reproducibility import (
    build_execution_environment,
    probe_mathlib_available,
    resolve_lake_executable,
    resolve_lean_executable,
    utc_now_iso,
)
from mathmind.core.schemas import LeanVerifyRequest, VerificationArtifactDTO
from mathmind.core.worker_runner import Win32JobObject, _PipeDrainer
from mathmind.knowledge.models import VerificationArtifactModel

ALLOWED_STANDARD_AXIOMS: frozenset[str] = frozenset(
    {"propext", "Classical.choice", "Quot.sound"}
)

ALLOWED_IMPORT_ROOTS: frozenset[str] = frozenset({"Init", "Std", "MathMindLean"})

# Mathlib modules that are pure mathematical data/algebra/logic libraries.  They
# are accepted only when Mathlib is actually available in the Lean workspace;
# Mathlib.Tactic (and everything metaprogramming-related) stays blocked because
# it would let submitted source install tactics, macros and elaborators.
ALLOWED_MATHLIB_MODULE_PREFIXES: tuple[str, ...] = (
    "Mathlib.Data",
    "Mathlib.Algebra",
    "Mathlib.NumberTheory",
    "Mathlib.Logic",
)

_LOGGER = logging.getLogger(__name__)

# Upper bounds applied to each Lean subprocess (output bytes / job memory / poll).
MAX_LEAN_OUTPUT_BYTES: int = 262_144
MAX_LEAN_MEMORY_MB: int = 2048
_LEAN_POLL_INTERVAL_S: float = 0.02
# Cancellation is polled at this cadence while Lean runs (matches the
# CancellationToken persisted-status throttle in core/cancellation.py).
_LEAN_CANCELLATION_POLL_S: float = 0.05

# A Lean process tree terminated through the Win32 Job Object can keep its
# ``.lean`` file handles open for a short, load-dependent interval after the
# tree is killed.  Cleanup therefore retries with bounded exponential backoff
# instead of a fixed handful of attempts.
_TEMP_FILE_CLEANUP_TIMEOUT_S: float = 10.0
_TEMP_FILE_CLEANUP_INITIAL_DELAY_S: float = 0.02
_TEMP_FILE_CLEANUP_MAX_DELAY_S: float = 0.25

# Admission control: at most this many Lean verifications run at once.  The
# cap is configurable through MATHMIND_MAX_CONCURRENT_LEAN (default 4).
_DEFAULT_MAX_CONCURRENT_LEAN: int = 4
_MAX_CONCURRENT_LEAN_ENV: str = "MATHMIND_MAX_CONCURRENT_LEAN"

# Execution-capable, metaprogramming and unsound declaration keywords.  Hash
# commands are additionally matched after the comment/literal mask below.
FORBIDDEN_KEYWORDS: tuple[str, ...] = (
    "#eval",
    "#reduce",
    "#check",
    "#print",
    "#compile",
    "sorry",
    "sorryAx",
    "admit",
    "axiom",
    "constant",
    "unsafe",
    "unsafeCast",
    "lcProof",
    "set_option",
    "debug.skipKernelTC",
    "partial",
    "opaque",
    "native_decide",
    "notation",
    "notation3",
    "infix",
    "infixl",
    "infixr",
    "prefix",
    "postfix",
    "macro",
    "macro_rules",
    "elab",
    "elab_rules",
    "syntax",
    "declare_syntax_cat",
    "local",
    "scoped",
    "run_cmd",
    "run_tac",
    "initialize",
    "builtin_initialize",
    "addDecl",
)

FORBIDDEN_DOTTED_IDENTIFIERS: tuple[str, ...] = (
    "Lean.ofReduceBool",
    "Lean.trustCompiler",
    "Lean.addDecl",
)

# Attribute registrations that can install parsers, pretty-printers or
# elaborators without a `notation`/`syntax`/`elab` command.  A source-declared
# unexpander or delaborator could otherwise spoof the printed signature even
# with `pp.notation` disabled.
FORBIDDEN_ATTRIBUTE_PATTERNS: tuple[tuple[str, re.Pattern[str]], ...] = (
    ("app_unexpander", re.compile(r"\[\s*[^\]]*\bapp_unexpander\b")),
    ("delab", re.compile(r"\[\s*[^\]]*\bdelab\b")),
    ("pp_attribute", re.compile(r"\[\s*[^\]]*\bpp_[A-Za-z0-9_]+\b")),
    (
        "elab_attribute",
        re.compile(r"\[\s*[^\]]*\b(?:command|term|tactic|macro)_elab\b"),
    ),
    ("parser_attribute", re.compile(r"\[\s*[^\]]*\b[A-Za-z0-9_]*parser\b")),
)

_UNICODE_REPLACEMENTS: tuple[tuple[str, str], ...] = (
    ("∀", "forall "),
    ("→", " -> "),
    ("↔", " <-> "),
    ("∧", " /\\ "),
    ("∨", " \\/ "),
    ("¬", "Not "),
    ("≤", " <= "),
    ("≥", " >= "),
    ("≠", " != "),
    ("ℕ", "Nat"),
    ("ℤ", "Int"),
    ("ℝ", "Real"),
    ("×", " * "),
)

# A strict ASCII Lean name: segments separated by dots, no whitespace or
# command characters.  Used to validate ``theorem_name`` before interpolation.
_LEAN_NAME_RE = re.compile(r"^[A-Za-z_][A-Za-z0-9_']*(?:\.[A-Za-z_][A-Za-z0-9_']*)*$")
_TOKEN_RE = re.compile(r"[A-Za-z_][A-Za-z0-9_'.]*")
_DECLARATION_KEYWORDS: frozenset[str] = frozenset(
    {"theorem", "lemma", "def", "abbrev"}
)
_IDENT_CHARS: frozenset[str] = frozenset(
    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_'"
)


def _raw_string_end(source: str, i: int) -> int | None:
    """Return the exclusive end of a raw string starting at ``source[i] == 'r'``.

    Lean raw strings are ``r##...#"..."#...##`` with matching hash counts.  The
    ``r`` must start a token (not continue an identifier).
    """
    if source[i] != "r":
        return None
    if i > 0 and source[i - 1] in _IDENT_CHARS:
        return None
    j = i + 1
    hashes = 0
    while j < len(source) and source[j] == "#":
        hashes += 1
        j += 1
    if j >= len(source) or source[j] != '"':
        return None
    closing = '"' + "#" * hashes
    end = source.find(closing, j + 1)
    if end < 0:
        return len(source)
    return end + len(closing)


def strip_lean_comments(source: str) -> str:
    """Strip nested ``/- ... -/`` block comments and ``-- ...`` line comments.

    Strings (plain and raw), character literals and quoted identifiers
    (``«...»``) are respected: comment markers inside them never open or close a
    comment.
    """
    out: list[str] = []
    n = len(source)
    i = 0
    block_depth = 0
    in_string = False
    in_guillemet = False

    while i < n:
        ch = source[i]
        nxt = source[i + 1] if i + 1 < n else ""

        if block_depth > 0:
            if ch == "/" and nxt == "-":
                block_depth += 1
                i += 2
                continue
            if ch == "-" and nxt == "/":
                block_depth -= 1
                i += 2
                if block_depth == 0:
                    out.append(" ")
                continue
            if ch == "\n":
                out.append("\n")
            i += 1
            continue

        if in_string:
            out.append(ch)
            if ch == "\\" and i + 1 < n:
                out.append(nxt)
                i += 2
                continue
            if ch == '"':
                in_string = False
            i += 1
            continue

        if in_guillemet:
            out.append(ch)
            if ch == "»":
                in_guillemet = False
            i += 1
            continue

        raw_end = _raw_string_end(source, i)
        if raw_end is not None:
            out.append(source[i:raw_end])
            i = raw_end
            continue

        if ch == '"':
            in_string = True
            out.append(ch)
            i += 1
            continue

        if ch == "«":
            in_guillemet = True
            out.append(ch)
            i += 1
            continue

        if ch == "'":
            # Character literal (but not an identifier prime such as ``foo'``).
            if nxt == "\\":
                j = i + 2
                while j < n and source[j] != "'":
                    j += 1
                if j < n:
                    out.append(source[i : j + 1])
                    i = j + 1
                    continue
            elif nxt and i + 2 < n and source[i + 2] == "'":
                out.append(source[i : i + 3])
                i += 3
                continue

        if ch == "/" and nxt == "-":
            block_depth = 1
            i += 2
            continue

        if ch == "-" and nxt == "-":
            while i < n and source[i] != "\n":
                i += 1
            continue

        out.append(ch)
        i += 1

    return "".join(out)


def _mask_lean_literals(source: str) -> str:
    """Blank the contents of strings, raw strings and quoted identifiers.

    Structure (quotes, newlines) is preserved so line-oriented checks still work.
    """
    out: list[str] = []
    n = len(source)
    i = 0
    in_string = False
    in_guillemet = False

    while i < n:
        ch = source[i]
        nxt = source[i + 1] if i + 1 < n else ""

        if in_string:
            if ch == "\\" and i + 1 < n:
                out.append("  ")
                i += 2
                continue
            if ch == '"':
                in_string = False
                out.append(ch)
            else:
                out.append("\n" if ch == "\n" else " ")
            i += 1
            continue

        if in_guillemet:
            if ch == "»":
                in_guillemet = False
                out.append(ch)
            else:
                out.append("\n" if ch == "\n" else " ")
            i += 1
            continue

        raw_end = _raw_string_end(source, i)
        if raw_end is not None:
            span = source[i:raw_end]
            out.append("".join("\n" if c == "\n" else " " for c in span))
            i = raw_end
            continue

        if ch == "'":
            # Character literal (but not an identifier prime such as ``foo'``).
            if nxt == "\\":
                j = i + 2
                while j < n and source[j] != "'":
                    j += 1
                if j < n:
                    out.append(" " * (j + 1 - i))
                    i = j + 1
                    continue
            elif nxt and i + 2 < n and source[i + 2] == "'":
                out.append("   ")
                i += 3
                continue

        if ch == '"':
            in_string = True
            out.append(ch)
        elif ch == "«":
            in_guillemet = True
            out.append(ch)
        else:
            out.append(ch)
        i += 1
    return "".join(out)


def _extract_import_modules(lean_source: str) -> list[str]:
    """Collect every imported module name, across newlines, in source order.

    This deliberately runs on comment-stripped but *unmasked* text so that it
    can only over-approximate the import set, never miss a real import.
    """
    stripped = strip_lean_comments(lean_source)
    flattened = re.sub(r"\s+", " ", stripped)
    modules: list[str] = []
    for m in re.finditer(r"(?<![A-Za-z0-9_'.])import\b", flattened):
        rest = flattened[m.end() :].lstrip()
        module_match = re.match(r"[A-Za-z0-9_']+(?:\.[A-Za-z0-9_']+)*", rest)
        module = module_match.group(0) if module_match else "<unparseable>"
        if module not in modules:
            modules.append(module)
    return modules


def _is_allowed_import(module_name: str) -> bool:
    """Return True when ``module_name`` is an accepted import for submitted source.

    ``Init``/``Std``/``MathMindLean`` are always accepted.  A small allowlist of
    purely mathematical Mathlib modules is accepted only when Mathlib is really
    available in the Lean workspace; ``Mathlib.Tactic`` and other
    metaprogramming modules never match the allowlist and stay rejected.
    """
    root = module_name.split(".", 1)[0]
    if root in ALLOWED_IMPORT_ROOTS:
        return True
    if root != "Mathlib" or not probe_mathlib_available():
        return False
    return any(
        module_name == prefix or module_name.startswith(f"{prefix}.")
        for prefix in ALLOWED_MATHLIB_MODULE_PREFIXES
    )


def scan_forbidden_constructs(lean_source: str) -> tuple[bool, list[str]]:
    """Stage 1: comment/literal-aware scan for forbidden Lean constructs and imports."""
    stripped = _mask_lean_literals(strip_lean_comments(lean_source))
    found: list[str] = []

    for kw in FORBIDDEN_KEYWORDS:
        if re.search(rf"(?<![A-Za-z0-9_]){re.escape(kw)}(?![A-Za-z0-9_'])", stripped):
            if kw not in found:
                found.append(kw)

    # Hash commands tolerate arbitrary whitespace between ``#`` and the name.
    for m in re.finditer(
        r"(?<![A-Za-z0-9_])#\s*(eval|reduce|check|print|compile)(?![A-Za-z0-9_'])",
        stripped,
    ):
        tag = f"#{m.group(1)}"
        if tag not in found:
            found.append(tag)

    for dotted in FORBIDDEN_DOTTED_IDENTIFIERS:
        if dotted in stripped and dotted not in found:
            found.append(dotted)

    for tag, pattern in FORBIDDEN_ATTRIBUTE_PATTERNS:
        if pattern.search(stripped) and tag not in found:
            found.append(tag)

    # Import check: ``import`` may be followed by a newline before the module.
    for module_name in _extract_import_modules(lean_source):
        if not _is_allowed_import(module_name):
            tag = f"unauthorized_import:{module_name}"
            if tag not in found:
                found.append(tag)

    has_sorry = ("sorry" in found) or ("sorryAx" in found) or ("admit" in found)
    return has_sorry, found


def _declared_names(lean_source: str) -> set[str]:
    """Collect fully-qualified theorem/lemma/def/abbrev names declared in ``lean_source``.

    Namespaces are tracked so ``namespace Foo ... theorem t ... end Foo`` yields
    ``Foo.t``.  ``section``/``mutual`` scopes are tracked only to keep ``end``
    balanced; they do not affect names.  This is a fast pre-check; the Lean
    provenance probe in :func:`verify_lean_code` is authoritative.
    """
    text = _mask_lean_literals(strip_lean_comments(lean_source))
    tokens = _TOKEN_RE.findall(text)
    declared: set[str] = set()
    prefix: list[str] = []
    scopes: list[str] = []

    def qualify(name: str) -> str:
        if name.startswith("_root_."):
            return name[len("_root_.") :]
        base = ".".join(prefix)
        return f"{base}.{name}" if base else name

    i = 0
    n = len(tokens)
    while i < n:
        tok = tokens[i]
        if tok == "namespace" and i + 1 < n:
            ns_name = tokens[i + 1]
            if ns_name.startswith("_root_."):
                prefix.clear()
                ns_name = ns_name[len("_root_.") :]
            scopes.append("namespace")
            prefix.append(ns_name)
            i += 2
            continue
        if tok in ("section", "mutual"):
            scopes.append(tok)
            i += 1
            continue
        if tok == "end":
            if scopes:
                if scopes.pop() == "namespace" and prefix:
                    prefix.pop()
            i += 1
            continue
        if tok in _DECLARATION_KEYWORDS and i + 1 < n:
            name_tok = tokens[i + 1]
            if _LEAN_NAME_RE.match(name_tok):
                declared.add(qualify(name_tok))
            i += 1
            continue
        i += 1

    return declared


def _rewrite_binder_header(statement: str) -> str:
    """Rewrite theorem-header style ``(a b : Nat) : P`` as ``forall (a b : Nat), P``."""
    s = statement.strip()
    if not s.startswith(("(", "{", "[")):
        return s
    depth = 0
    for idx, ch in enumerate(s):
        if ch in ("(", "{", "["):
            depth += 1
        elif ch in (")", "}", "]"):
            depth = max(0, depth - 1)
        elif ch == ":" and depth == 0:
            binders = s[:idx].strip()
            body = s[idx + 1 :].strip()
            if binders and body:
                return f"forall {binders}, {body}"
            break
    return s


def normalize_lean_statement(stmt: str) -> str:
    """Normalize a Lean type signature for sound comparison."""
    s = stmt.strip()
    for src, dst in _UNICODE_REPLACEMENTS:
        s = s.replace(src, dst)

    # Convert theorem-header style `(a : Nat) (b : Nat) : P` to `forall (a : Nat) (b : Nat), P`
    s = _rewrite_binder_header(s)

    s = re.sub(r"\s+", " ", s)
    s = re.sub(r"\s*([(),:])\s*", r"\1", s)
    # Restore clean spacing around `:` and `,` and `->` for readability/consistency
    s = s.replace(",", ", ").replace(":", " : ")
    s = re.sub(r"\s*->\s*", " -> ", s)
    s = re.sub(r"\s+", " ", s).strip()
    return s


def _audit_output_tail(stdout: str, marker: str) -> str | None:
    """Return only the output after the audit sentinel, or None when absent."""
    idx = stdout.find(marker)
    if idx < 0:
        return None
    line_end = stdout.find("\n", idx)
    if line_end < 0:
        return ""
    return stdout[line_end + 1 :]


def _axioms_output_segment(
    stdout: str, begin_marker: str, end_marker: str
) -> str | None:
    """Return only the text between the per-run axiom sentinels, or None.

    The sentinels are printed as ``#check`` lines around the single
    ``#print axioms`` command.  Because they contain a per-run UUID the
    submitted source cannot reproduce them, so any ``'t' depends on axioms``
    text printed by ``#check @t`` (or embedded in the theorem type) is outside
    the returned segment and can never be mistaken for the real audit line.
    """
    lines = stdout.splitlines()
    begin: int | None = None
    for index, line in enumerate(lines):
        if begin is None:
            if begin_marker in line:
                begin = index
        elif end_marker in line:
            if index <= begin:
                return None
            return "\n".join(lines[begin + 1 : index])
    return None


def _parse_axioms_output(stdout: str, theorem_name: str) -> tuple[bool, list[str]]:
    """Extract resolved flag and axioms list from ``#print axioms`` output.

    Only the exact fully-qualified name is accepted - no short-name fallback -
    so a same-named declaration elsewhere cannot mask the audited theorem.
    The match is anchored to a whole line and only the first match is used.
    :func:`verify_lean_code` passes just the sentinel-delimited segment, so
    untrusted printed text cannot supply a fake axiom line.
    """
    pattern = re.compile(
        rf"^[ \t]*'{re.escape(theorem_name)}' "
        r"(?:does not depend on any axioms|depends on axioms:\s*\[([^\]]*)\])"
        r"[ \t\r]*$",
        re.MULTILINE,
    )
    match = pattern.search(stdout)
    if match is None:
        return False, []
    if match.group(1) is None:
        return True, []
    raw_items = [item.strip() for item in match.group(1).split(",") if item.strip()]
    # The audit prints with ``pp.universes true``, so universe-polymorphic
    # constants appear as e.g. ``Classical.choice.{u}`` / ``sorryAx.{u}``.
    # Strip the trailing ``.{...}`` annotation so exact-name comparisons
    # against the standard axiom set (and the ``sorryAx`` check) are sound.
    # Declared names cannot contain ``.{`` and ``axiom`` declarations are
    # rejected by the scanner, so this cannot forge an axiom.
    raw_items = [re.sub(r"\.\{[^}]*\}$", "", item) for item in raw_items]
    return True, raw_items


def _parse_check_signatures(stdout: str, theorem_name: str) -> list[str]:
    """Extract every elaborated type from ``#check @<theorem_name>`` output, in order."""
    lines = stdout.splitlines()
    target_prefixes = (f"@{theorem_name} :", f"{theorem_name} :")
    signatures: list[str] = []
    idx = 0
    while idx < len(lines):
        cleaned = re.sub(r"^.*?:\d+:\d+:\s*info:\s*", "", lines[idx]).strip()
        prefix = next((p for p in target_prefixes if cleaned.startswith(p)), None)
        if prefix is None:
            idx += 1
            continue
        sig_parts = [cleaned[len(prefix) :].strip()]
        # Consume indented continuation lines if multiline
        j = idx + 1
        while j < len(lines):
            nxt = lines[j]
            if (
                not nxt.strip()
                or re.match(r"^.*?:\d+:\d+:\s*(?:error|warning|info):", nxt)
                or nxt.startswith("'")
            ):
                break
            if nxt.startswith(" ") or nxt.startswith("\t"):
                sig_parts.append(nxt.strip())
                j += 1
            else:
                break
        signatures.append(" ".join(part for part in sig_parts if part))
        idx = j
    return signatures


def _parse_check_signature(stdout: str, theorem_name: str) -> str | None:
    """Extract the first elaborated type from ``#check @<theorem_name>`` output."""
    signatures = _parse_check_signatures(stdout, theorem_name)
    return signatures[0] if signatures else None


def _parse_printed_term(stdout: str) -> str | None:
    """Parse the first ``#check``-printed term from an output block."""
    parts: list[str] = []
    for line in stdout.splitlines():
        if re.match(r"^.*?:\d+:\d+:\s*(?:error|warning|info):", line):
            if parts:
                break
            continue
        if not line.strip():
            if parts:
                break
            continue
        if not parts or line.startswith((" ", "\t")):
            parts.append(line.strip())
        else:
            break
    return " ".join(parts) if parts else None


def _parse_expected_signature(stdout: str, marker: str) -> str | None:
    """Extract the type printed for the expected statement from the clean check."""
    tail = _audit_output_tail(stdout, marker)
    if tail is None:
        return None
    printed = _parse_printed_term(tail)
    if printed is None:
        return None
    if printed.endswith(": Prop"):
        printed = printed[: -len(": Prop")].rstrip()
    elif re.search(r": (?:Type|Sort(?:\s|$))", printed):
        # A non-proposition expected statement cannot describe a theorem type.
        return None
    return printed or None


def _terminate_lean_process_tree(
    proc: subprocess.Popen[bytes], job: Win32JobObject | None
) -> None:
    """Kill the Lean process tree (Job Object on Windows, process group elsewhere)."""
    if job is not None and job.assigned:
        try:
            job.terminate(1)
        except OSError:
            pass
    if os.name != "nt":
        try:
            os.killpg(os.getpgid(proc.pid), signal.SIGKILL)
        except (OSError, ProcessLookupError):
            try:
                proc.kill()
            except OSError:
                pass
    else:
        try:
            proc.kill()
        except OSError:
            pass
    try:
        proc.wait(timeout=2.0)
    except (subprocess.TimeoutExpired, OSError):
        pass


def _remove_temporary_files(paths: list[Path]) -> None:
    """Delete per-run Lean temp files, retrying past Windows sharing violations.

    After the process tree is terminated the just-killed Lean children can keep
    the ``.lean`` file open for a short while.  ``unlink`` is retried with
    bounded exponential backoff until each file is gone or the deadline
    expires; a file that still cannot be removed is logged rather than silently
    leaked.
    """
    for path in paths:
        deadline = time.monotonic() + _TEMP_FILE_CLEANUP_TIMEOUT_S
        delay = _TEMP_FILE_CLEANUP_INITIAL_DELAY_S
        while True:
            try:
                path.unlink(missing_ok=True)
                break
            except OSError as exc:
                if time.monotonic() >= deadline:
                    _LOGGER.warning(
                        "Could not remove temporary Lean file %s within %.1fs: %s",
                        path,
                        _TEMP_FILE_CLEANUP_TIMEOUT_S,
                        exc,
                    )
                    break
                time.sleep(delay)
                delay = min(delay * 2, _TEMP_FILE_CLEANUP_MAX_DELAY_S)


_LEAN_SEMAPHORE_LOCK = threading.Lock()
_LEAN_SEMAPHORE: threading.BoundedSemaphore | None = None
_LEAN_SEMAPHORE_LIMIT: int | None = None


def max_concurrent_lean_runs() -> int:
    """Configured cap on simultaneous Lean verifications.

    Read from ``MATHMIND_MAX_CONCURRENT_LEAN`` (default 4); invalid or
    non-positive values fall back to the default / 1.
    """
    raw = os.environ.get(_MAX_CONCURRENT_LEAN_ENV, "").strip()
    if not raw:
        return _DEFAULT_MAX_CONCURRENT_LEAN
    try:
        value = int(raw)
    except ValueError:
        return _DEFAULT_MAX_CONCURRENT_LEAN
    return max(1, value)


def _get_lean_semaphore() -> threading.BoundedSemaphore:
    """Return the process-wide admission semaphore for Lean runs."""
    global _LEAN_SEMAPHORE, _LEAN_SEMAPHORE_LIMIT
    limit = max_concurrent_lean_runs()
    with _LEAN_SEMAPHORE_LOCK:
        if _LEAN_SEMAPHORE is None or _LEAN_SEMAPHORE_LIMIT != limit:
            _LEAN_SEMAPHORE = threading.BoundedSemaphore(limit)
            _LEAN_SEMAPHORE_LIMIT = limit
        return _LEAN_SEMAPHORE


def _acquire_lean_slot(
    cancellation_token: CancellationToken | None,
) -> threading.BoundedSemaphore:
    """Acquire a Lean slot, polling for cancellation every 50 ms while waiting."""
    semaphore = _get_lean_semaphore()
    while not semaphore.acquire(timeout=_LEAN_CANCELLATION_POLL_S):
        if cancellation_token is not None:
            cancellation_token.raise_if_cancelled()
    if cancellation_token is not None and cancellation_token.is_cancelled():
        semaphore.release()
        cancellation_token.raise_if_cancelled()
    return semaphore


def _run_lean_process(
    cmd: list[str],
    *,
    cwd: str,
    env: dict[str, str],
    timeout_s: float,
    cancellation_token: CancellationToken | None = None,
) -> tuple[int, str, str]:
    """Run Lean with a timeout, output cap, process-tree kill and cancellation.

    ``cancellation_token`` is polled every 50 ms; when it fires the Lean process
    tree is terminated and :class:`CancelledError` is raised.
    """
    if cancellation_token is not None:
        cancellation_token.raise_if_cancelled()
    job: Win32JobObject | None = None
    proc: subprocess.Popen[bytes] | None = None
    drainer: _PipeDrainer | None = None
    timed_out = False
    output_exceeded = False
    cancelled = False
    try:
        if os.name == "nt":
            try:
                job = Win32JobObject(max_memory_mb=MAX_LEAN_MEMORY_MB)
            except OSError:
                job = None
        proc = subprocess.Popen(
            cmd,
            cwd=cwd,
            env=env,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            start_new_session=(os.name != "nt"),
        )
        if job is not None and not job.assign_pid(proc.pid):
            # Without the Job Object assignment the memory cap and whole-tree
            # termination are silently absent for this run (C2T-10).
            _LOGGER.warning(
                "Failed to assign Lean process %s to the Win32 Job Object; "
                "memory cap and job-wide termination are not enforced for this run.",
                proc.pid,
            )
        drainer = _PipeDrainer(
            proc.stdout,
            proc.stderr,
            max_output_bytes=MAX_LEAN_OUTPUT_BYTES,
        )
        drainer.start()
        started = time.perf_counter()
        last_cancel_check = float("-inf")
        while proc.poll() is None:
            if drainer.exceeded:
                output_exceeded = True
                _terminate_lean_process_tree(proc, job)
                break
            now = time.perf_counter()
            if now - started > timeout_s:
                timed_out = True
                _terminate_lean_process_tree(proc, job)
                break
            if (
                cancellation_token is not None
                and now - last_cancel_check >= _LEAN_CANCELLATION_POLL_S
            ):
                last_cancel_check = now
                if cancellation_token.is_cancelled():
                    cancelled = True
                    _terminate_lean_process_tree(proc, job)
                    break
            drainer.wait(_LEAN_POLL_INTERVAL_S)
        if proc.poll() is None:
            _terminate_lean_process_tree(proc, job)
        try:
            proc.wait(timeout=5.0)
        except subprocess.TimeoutExpired:
            pass
        drainer.join(timeout=2.0)
        if cancelled:
            reason = cancellation_token.reason if cancellation_token is not None else None
            raise CancelledError(reason or "Operation cancelled")
        stdout_bytes, stderr_bytes = drainer.output()
        stdout = stdout_bytes.decode("utf-8", errors="replace")
        stderr = stderr_bytes.decode("utf-8", errors="replace")
        if output_exceeded or len(stdout_bytes) + len(stderr_bytes) > MAX_LEAN_OUTPUT_BYTES:
            return (
                1,
                stdout[:MAX_LEAN_OUTPUT_BYTES],
                stderr[:MAX_LEAN_OUTPUT_BYTES]
                + f"\nLean output exceeded {MAX_LEAN_OUTPUT_BYTES} bytes.",
            )
        if timed_out:
            return 124, stdout, f"Lean 4 verification timed out after {timeout_s}s."
        return int(proc.returncode or 0), stdout, stderr
    except OSError as exc:
        return 127, "", f"Failed to execute Lean 4 verifier: {exc}"
    finally:
        if proc is not None:
            if proc.poll() is None:
                _terminate_lean_process_tree(proc, job)
            else:
                try:
                    proc.wait(timeout=2.0)
                except (OSError, subprocess.TimeoutExpired):
                    pass
        if drainer is not None:
            drainer.join(timeout=1.0)
        if proc is not None:
            for pipe, alive in (
                (proc.stdout, drainer.stdout_alive() if drainer else False),
                (proc.stderr, drainer.stderr_alive() if drainer else False),
            ):
                if pipe is not None and not alive:
                    try:
                        pipe.close()
                    except OSError:
                        pass
        if job is not None:
            job.close()


def _persist_artifact(
    session: Session,
    artifact: VerificationArtifactDTO,
) -> None:
    import json

    row = VerificationArtifactModel(
        id=artifact.id,
        knowledge_item_id=artifact.knowledge_item_id,
        backend=artifact.backend,
        theorem_name=artifact.theorem_name,
        expected_statement=artifact.expected_statement,
        exit_code=artifact.exit_code,
        stdout=artifact.stdout,
        stderr=artifact.stderr,
        has_sorry=1 if artifact.has_sorry else 0,
        forbidden_constructs_json=json.dumps(artifact.forbidden_constructs),
        axioms_used_json=json.dumps(artifact.axioms_used),
        unintended_axioms_json=json.dumps(artifact.unintended_axioms),
        statement_matched=1 if artifact.statement_matched else 0,
        verified=1 if artifact.verified else 0,
        environment_json=json.dumps(artifact.environment),
        created_at=artifact.created_at,
    )
    session.add(row)
    session.commit()


def _artifact(
    request: LeanVerifyRequest,
    artifact_id: str,
    env_snapshot: dict[str, object],
    *,
    theorem_name: str,
    expected_statement: str,
    exit_code: int,
    stdout: str = "",
    stderr: str = "",
    has_sorry: bool = False,
    forbidden_constructs: list[str] | None = None,
    axioms_used: list[str] | None = None,
    unintended_axioms: list[str] | None = None,
    statement_matched: bool = False,
    verified: bool = False,
) -> VerificationArtifactDTO:
    return VerificationArtifactDTO(
        id=artifact_id,
        knowledge_item_id=request.knowledge_item_id,
        backend="lean4",
        theorem_name=theorem_name,
        expected_statement=expected_statement,
        exit_code=exit_code,
        stdout=stdout,
        stderr=stderr,
        has_sorry=has_sorry,
        forbidden_constructs=forbidden_constructs or [],
        axioms_used=axioms_used or [],
        unintended_axioms=unintended_axioms or [],
        statement_matched=statement_matched,
        verified=verified,
        environment=env_snapshot,
        created_at=utc_now_iso(),
    )


def _reject(
    request: LeanVerifyRequest,
    artifact_id: str,
    env_snapshot: dict[str, object],
    session: Session | None,
    *,
    theorem_name: str,
    expected_statement: str,
    stderr: str,
    exit_code: int = 1,
    has_sorry: bool = False,
    forbidden_constructs: list[str] | None = None,
) -> VerificationArtifactDTO:
    artifact = _artifact(
        request,
        artifact_id,
        env_snapshot,
        theorem_name=theorem_name,
        expected_statement=expected_statement,
        exit_code=exit_code,
        stderr=stderr,
        has_sorry=has_sorry,
        forbidden_constructs=forbidden_constructs,
    )
    if session is not None:
        _persist_artifact(session, artifact)
    return artifact


def _expected_term_for_clean_check(expected_statement: str) -> str | None:
    """Return ``expected_statement`` as an embeddable Lean term, or None if unsafe.

    The statement is caller-controlled text interpolated into a generated Lean
    file, so newlines and ``#`` (which can start a new command such as ``#eval``)
    are rejected, as is any construct already rejected in submitted sources.
    """
    term = _rewrite_binder_header(expected_statement)
    if not term or "\n" in term or "\r" in term or "#" in term:
        return None
    _, forbidden = scan_forbidden_constructs(term)
    if forbidden:
        return None
    return term


def _clean_statement_check_source(
    import_modules: list[str], expected_term: str, marker: str
) -> str:
    """Build a Lean file that prints ``expected_term`` in a clean notation context."""
    lines = [f"import {module}" for module in import_modules]
    lines += [
        "section",
        "set_option pp.all false",
        # Explicit/universes/proofs must stay ON: with them off, distinct
        # propositions can print identically (e.g. `(0 : Fin 1) = 1` and
        # `0 = 1` both print as `Eq 0 1`), which makes textual comparison
        # spoofable.  Notation stays OFF so source-declared notation cannot
        # repaint the expected statement.
        "set_option pp.universes true",
        "set_option pp.explicit true",
        "set_option pp.proofs true",
        "set_option pp.beta false",
        "set_option pp.notation false",
        "set_option pp.coercions true",
        "set_option pp.fullNames true",
        f'#check ("{marker}" : _root_.String)',
        f"#check ({expected_term})",
        "end",
    ]
    return "\n".join(lines) + "\n"


def verify_lean_code(
    request: LeanVerifyRequest,
    *,
    session: Session | None = None,
    lean_workspace: Path | None = None,
    elan_bin: Path | None = None,
    cancellation_token: CancellationToken | None = None,
) -> VerificationArtifactDTO:
    """Execute the 4-stage Lean 4 verification audit and return a VerificationArtifactDTO.

    Lean runs are admission-controlled by a process-wide semaphore (see
    :func:`max_concurrent_lean_runs`); ``cancellation_token`` is polled every
    50 ms while they run, and temporary files under ``.tmp_checks`` are always
    removed before returning or raising.
    """
    if cancellation_token is not None:
        cancellation_token.raise_if_cancelled()

    settings = get_settings()
    ws = (lean_workspace or settings.lean_workspace).resolve()
    bin_dir = elan_bin or settings.elan_bin
    env_snapshot = build_execution_environment().model_dump()

    artifact_id = f"va_{uuid.uuid4().hex[:16]}"
    theorem_name = request.theorem_name.strip()
    expected_stmt = request.expected_statement.strip()

    # Enforce mandatory non-empty theorem_name and expected_statement
    if not theorem_name or theorem_name == "example":
        return _reject(
            request,
            artifact_id,
            env_snapshot,
            session,
            theorem_name=theorem_name,
            expected_statement=expected_stmt,
            stderr="Mandatory non-empty theorem_name is required (anonymous 'example' is rejected).",
        )

    if not expected_stmt:
        return _reject(
            request,
            artifact_id,
            env_snapshot,
            session,
            theorem_name=theorem_name,
            expected_statement=expected_stmt,
            stderr="Mandatory non-empty expected_statement is required.",
        )

    # theorem_name must be a strict Lean name: it is interpolated into the audit
    # file, so whitespace, newlines and command characters are rejected outright.
    if theorem_name.startswith("_root_."):
        theorem_name = theorem_name[len("_root_.") :]
    if len(theorem_name) > 512 or not _LEAN_NAME_RE.match(theorem_name):
        return _reject(
            request,
            artifact_id,
            env_snapshot,
            session,
            theorem_name=theorem_name,
            expected_statement=expected_stmt,
            stderr=(
                "Invalid theorem_name: expected a strict Lean identifier "
                "(letters, digits, '_', primes and '.' separators)."
            ),
        )

    # Fast pre-check that the theorem is declared by the submitted source.
    if theorem_name not in _declared_names(request.lean_source):
        return _reject(
            request,
            artifact_id,
            env_snapshot,
            session,
            theorem_name=theorem_name,
            expected_statement=expected_stmt,
            stderr=(
                f"theorem_name '{theorem_name}' is not declared in the submitted "
                "lean_source (imported theorems are not accepted)."
            ),
        )

    # Stage 1: Comment-aware lexical pre-check
    has_sorry, forbidden = scan_forbidden_constructs(request.lean_source)
    if forbidden:
        return _reject(
            request,
            artifact_id,
            env_snapshot,
            session,
            theorem_name=theorem_name,
            expected_statement=expected_stmt,
            stderr=f"Stage 1 audit rejected forbidden constructs: {', '.join(forbidden)}",
            has_sorry=has_sorry,
            forbidden_constructs=forbidden,
        )

    # Locate Lean / Lake executable
    lake_exe = resolve_lake_executable(bin_dir)
    lean_exe = resolve_lean_executable(bin_dir)
    if not lean_exe and not lake_exe:
        return _reject(
            request,
            artifact_id,
            env_snapshot,
            session,
            theorem_name=theorem_name,
            expected_statement=expected_stmt,
            stderr="Lean 4 executable not found on host.",
            exit_code=127,
        )

    # Admission control: bound how many Lean verifications run at once.  The
    # slot is held until this verification (including all its Lean runs) ends.
    semaphore = _acquire_lean_slot(cancellation_token)
    created_files: list[Path] = []
    try:
        tmp_dir = ws / ".tmp_checks"
        tmp_dir.mkdir(parents=True, exist_ok=True)

        proc_env = os.environ.copy()
        exe_bin_dir = str(Path(lake_exe or lean_exe).parent)  # type: ignore[arg-type]
        if exe_bin_dir not in proc_env.get("PATH", ""):
            proc_env["PATH"] = f"{exe_bin_dir}{os.pathsep}{proc_env.get('PATH', '')}"

        def lean_cmd(source_file: Path) -> list[str]:
            if lake_exe and (ws / "lakefile.toml").exists():
                return [lake_exe, "env", "lean", str(source_file)]
            return [lean_exe, str(source_file)]  # type: ignore[list-item]

        # Stage 2a: Lean-authoritative provenance.  The target must not already
        # exist in the environment of the source's imports, i.e. it must be
        # declared by the submitted source itself rather than imported.
        probe_file = tmp_dir / f"{uuid.uuid4().hex}.lean"
        created_files.append(probe_file)
        probe_lines = [
            f"import {module}" for module in _extract_import_modules(request.lean_source)
        ]
        probe_lines.append(f"#check_failure @_root_.{theorem_name}")
        probe_exit, probe_stderr = 127, ""
        try:
            probe_file.write_text("\n".join(probe_lines) + "\n", encoding="utf-8")
            probe_exit, _, probe_stderr = _run_lean_process(
                lean_cmd(probe_file),
                cwd=str(ws),
                env=proc_env,
                timeout_s=request.timeout_s,
                cancellation_token=cancellation_token,
            )
        except OSError as exc:
            probe_stderr = f"Failed to execute Lean 4 provenance probe: {exc}"
        if probe_exit != 0:
            return _reject(
                request,
                artifact_id,
                env_snapshot,
                session,
                theorem_name=theorem_name,
                expected_statement=expected_stmt,
                stderr=(
                    f"theorem_name '{theorem_name}' is not declared in the submitted "
                    "lean_source (it resolves to an imported declaration). "
                    f"{probe_stderr[-500:]}"
                ).strip(),
            )

        # Stage 2b: Isolated temp check file.  The sentinel printed by `#check`
        # separates source output from the audit epilogue; only text after it is
        # parsed.  The target type is printed twice: first with notation
        # disabled (core syntax), then with notation enabled.
        tmp_file = tmp_dir / f"{uuid.uuid4().hex}.lean"
        created_files.append(tmp_file)
        marker = f"__mathmind_audit_{uuid.uuid4().hex}__"
        axioms_begin = f"__mathmind_axioms_begin_{uuid.uuid4().hex}__"
        axioms_end = f"__mathmind_axioms_end_{uuid.uuid4().hex}__"
        audit_source = (
            f"{request.lean_source.rstrip()}\n\n"
            "section\n"
            "set_option pp.all false\n"
            # Explicit/universes/proofs ON so distinct propositions never
            # print identically (C3T-01); notation is disabled per #check.
            "set_option pp.universes true\n"
            "set_option pp.explicit true\n"
            "set_option pp.proofs true\n"
            "set_option pp.beta false\n"
            "set_option pp.coercions true\n"
            "set_option pp.fullNames true\n"
            f'#check ("{marker}" : _root_.String)\n'
            f'#check ("{axioms_begin}" : _root_.String)\n'
            f"#print axioms _root_.{theorem_name}\n"
            f'#check ("{axioms_end}" : _root_.String)\n'
            "set_option pp.notation false in\n"
            f"#check @_root_.{theorem_name}\n"
            "set_option pp.notation true in\n"
            f"#check @_root_.{theorem_name}\n"
            "end\n"
        )

        try:
            # Write UTF-8 without BOM!
            tmp_file.write_text(audit_source, encoding="utf-8")
            exit_code, stdout, stderr = _run_lean_process(
                lean_cmd(tmp_file),
                cwd=str(ws),
                env=proc_env,
                timeout_s=request.timeout_s,
                cancellation_token=cancellation_token,
            )
        except OSError as exc:
            exit_code, stdout, stderr = (
                127,
                "",
                f"Failed to execute Lean 4 verifier: {exc}",
            )

        # Stage 3: Unconditional Axiom Audit (exact fully-qualified name, and
        # only the segment between the per-run axiom sentinels - never text
        # printed by the #checks of the theorem type).
        audit_tail = _audit_output_tail(stdout, marker)
        if audit_tail is None:
            axiom_resolved, axioms_used = False, []
            stderr = f"{stderr}\nAudit sentinel not found in Lean output.".strip()
        else:
            axioms_segment = _axioms_output_segment(audit_tail, axioms_begin, axioms_end)
            if axioms_segment is None:
                axiom_resolved, axioms_used = False, []
                stderr = (
                    f"{stderr}\nAxioms audit sentinels not found in Lean output.".strip()
                )
            else:
                axiom_resolved, axioms_used = _parse_axioms_output(
                    axioms_segment, theorem_name
                )
        unintended_axioms = [ax for ax in axioms_used if ax not in ALLOWED_STANDARD_AXIOMS]
        if "sorryAx" in axioms_used:
            has_sorry = True

        # Stage 4a: elaborate expected_statement in a clean context (the
        # source's imports only, never the source itself).  A source-declared
        # notation or unexpander therefore cannot influence how it is read or
        # printed.  When it elaborates, its core-syntax print must equal the
        # core-syntax print of the audited theorem type.  Skipped when the
        # audit produced no tail (e.g. timeout) to avoid a second full timeout.
        clean_sig: str | None = None
        clean_expected = (
            _expected_term_for_clean_check(expected_stmt) if audit_tail is not None else None
        )
        if clean_expected is not None:
            clean_marker = f"__mathmind_stmt_{uuid.uuid4().hex}__"
            clean_file = tmp_dir / f"{uuid.uuid4().hex}.lean"
            created_files.append(clean_file)
            clean_source = _clean_statement_check_source(
                _extract_import_modules(request.lean_source),
                clean_expected,
                clean_marker,
            )
            clean_exit, clean_stdout = 127, ""
            try:
                clean_file.write_text(clean_source, encoding="utf-8")
                clean_exit, clean_stdout, _clean_stderr = _run_lean_process(
                    lean_cmd(clean_file),
                    cwd=str(ws),
                    env=proc_env,
                    timeout_s=request.timeout_s,
                    cancellation_token=cancellation_token,
                )
            except OSError:
                clean_exit = 127
            if clean_exit == 0:
                clean_sig = _parse_expected_signature(clean_stdout, clean_marker)

        # Stage 4b: Elaborated Signature Verification
        core_sig: str | None = None
        notation_sig: str | None = None
        if audit_tail is not None:
            signatures = _parse_check_signatures(audit_tail, theorem_name)
            if len(signatures) >= 2:
                core_sig, notation_sig = signatures[0], signatures[1]
            elif len(signatures) == 1:
                notation_sig = signatures[0]

        statement_matched = False
        # A theorem of type `True` is only accepted against the literal claim
        # `True` (C4T-02); it still cannot certify any substantive statement.
        expected_is_true = expected_stmt.strip() == "True"
        if "ambiguous" not in (stdout + stderr).lower():
            if core_sig is not None and clean_sig is not None:
                norm_core = normalize_lean_statement(core_sig)
                norm_clean = normalize_lean_statement(clean_sig)
                if norm_core == norm_clean and (
                    norm_core != "True" or expected_is_true
                ):
                    statement_matched = True
            elif notation_sig is not None and clean_sig is not None:
                # Fallback for statements that only elaborate against
                # source-declared names: compare the notation-enabled print.
                # It is only reached when the expected statement elaborated in
                # the clean (imports-only) context (C4T-01): otherwise the name
                # is defined by the submitted source itself and the textual
                # match would certify an ambiguous claim.
                norm_elab = normalize_lean_statement(notation_sig)
                norm_expected = normalize_lean_statement(expected_stmt)
                if norm_elab == norm_expected and (
                    norm_elab != "True" or expected_is_true
                ):
                    statement_matched = True

        verified = (
            exit_code == 0
            and not has_sorry
            and not forbidden
            and axiom_resolved
            and len(unintended_axioms) == 0
            and statement_matched
        )

        artifact = _artifact(
            request,
            artifact_id,
            env_snapshot,
            theorem_name=theorem_name,
            expected_statement=expected_stmt,
            exit_code=exit_code,
            stdout=stdout,
            stderr=stderr,
            has_sorry=has_sorry,
            forbidden_constructs=forbidden,
            axioms_used=axioms_used,
            unintended_axioms=unintended_axioms,
            statement_matched=statement_matched,
            verified=verified,
        )
        if session is not None:
            _persist_artifact(session, artifact)
        return artifact
    finally:
        # Guaranteed cleanup: a just-killed Lean child may briefly keep the
        # file open on Windows, so retry until the handle is released.
        _remove_temporary_files(created_files)
        semaphore.release()
